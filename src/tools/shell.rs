//! Shell command execution with defence in depth.
//!
//! Layers, from outermost to innermost:
//!
//! 1. Approval prompt (unless the session is in `auto` mode)
//! 2. A conservative hard policy for privilege escalation and disk/system
//!    destructive commands (always enforced)
//! 3. A scrubbed environment that never exposes API keys or common secrets
//! 4. On macOS, a Seatbelt (`sandbox-exec`) profile that confines writes to the
//!    workspace and caches and denies reads of credential stores
//! 5. A dedicated process group, bounded output capture, and a hard timeout
//!
//! The Seatbelt sandbox is a strong guard against accidents and prompt-driven
//! exfiltration; it is not a virtual machine. See SECURITY.md for the threat
//! model.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use crate::config::Paths;
use crate::config::{Config, SandboxMode};
use crate::sanitize::sanitize_text;

#[cfg(target_os = "macos")]
const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";
const CAPTURE_LIMIT_BYTES: usize = 1024 * 1024;

/// Availability of the OS-level command sandbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SandboxStatus {
    /// macOS Seatbelt will wrap commands.
    Seatbelt,
    /// Disabled in configuration.
    Off,
    /// Not available on this platform or binary missing.
    Unavailable,
}

impl SandboxStatus {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Seatbelt => "Seatbelt (macOS sandbox-exec)",
            Self::Off => "off (approval-only)",
            Self::Unavailable => "unavailable (approval-only)",
        }
    }

    pub const fn is_active(self) -> bool {
        matches!(self, Self::Seatbelt)
    }
}

/// Whether shell commands are wrapped in Seatbelt right now.
pub fn sandbox_status(config: &Config) -> SandboxStatus {
    if config.sandbox == SandboxMode::Off {
        return SandboxStatus::Off;
    }
    #[cfg(target_os = "macos")]
    {
        if Path::new(SANDBOX_EXEC).exists() {
            SandboxStatus::Seatbelt
        } else {
            SandboxStatus::Unavailable
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        SandboxStatus::Unavailable
    }
}

// ---------------------------------------------------------------------------
// Command policy guard rail
// ---------------------------------------------------------------------------

/// Reject commands that escalate privileges or wipe disks/system settings.
/// This is a guard rail to prevent obvious accidents; approval prompts and the
/// Seatbelt sandbox remain the real boundaries.
pub fn check_command_policy(command: &str) -> Result<(), String> {
    check_policy_inner(command, 0)
}

fn check_policy_inner(command: &str, depth: u8) -> Result<(), String> {
    if depth > 2 {
        return Ok(());
    }
    for segment in split_shell_segments(command) {
        let tokens = tokenize_segment(&segment);
        let mut index = 0usize;
        while index < tokens.len() {
            let token = tokens[index].as_str();
            if is_env_assignment(token)
                || matches!(
                    token,
                    "command"
                        | "builtin"
                        | "nohup"
                        | "time"
                        | "caffeinate"
                        | "nice"
                        | "exec"
                        | "env"
                )
            {
                index += 1;
                continue;
            }
            if tokens[index].starts_with('-') {
                index += 1;
                continue;
            }
            break;
        }
        let Some(program) = tokens.get(index) else {
            continue;
        };
        let base = program
            .rsplit('/')
            .next()
            .unwrap_or(program)
            .to_ascii_lowercase();
        let args = &tokens[index + 1..];
        let lower_args: Vec<String> = args.iter().map(|arg| arg.to_ascii_lowercase()).collect();
        let blocked = |reason: &str| -> Result<(), String> {
            Err(format!(
                "Blocked by command safety policy: {reason}. Run this command manually outside Aster if it is truly needed."
            ))
        };
        match base.as_str() {
            "sudo" | "doas" | "su" => {
                return blocked("privilege escalation (sudo/su/doas) is not allowed");
            }
            "shutdown" | "reboot" | "halt" | "poweroff" => {
                return blocked("powering off or rebooting the machine is not allowed");
            }
            "diskutil" => {
                if lower_args.iter().any(|arg| {
                    [
                        "erase",
                        "partition",
                        "zero",
                        "secureerase",
                        "reformat",
                        "deletevolume",
                        "resizevolume",
                        "apfs",
                        "random",
                        "repairdisk",
                        "unmountdisk",
                    ]
                    .iter()
                    .any(|needle| arg.contains(needle))
                }) {
                    return blocked("modifying disks with diskutil is not allowed");
                }
            }
            "dd" => {
                if lower_args
                    .iter()
                    .any(|arg| arg.starts_with("of=/dev/") && !arg.starts_with("of=/dev/null"))
                {
                    return blocked("writing directly to a block device with dd is not allowed");
                }
            }
            _ if base == "mkfs"
                || base.starts_with("mkfs.")
                || base == "newfs"
                || base.starts_with("newfs_")
                || base == "wipefs" =>
            {
                return blocked("formatting filesystems is not allowed");
            }
            "csrutil" => {
                if lower_args.iter().any(|arg| arg == "disable") {
                    return blocked("disabling System Integrity Protection is not allowed");
                }
            }
            "nvram" | "kextload" | "kextunload" | "bless" => {
                return blocked(
                    "modifying firmware, kernel extensions, or boot settings is not allowed",
                );
            }
            "spctl" => {
                if lower_args
                    .iter()
                    .any(|arg| arg == "--master-disable" || arg == "--global-disable")
                {
                    return blocked("disabling Gatekeeper is not allowed");
                }
            }
            "socketfilterfw" => {
                if lower_args.iter().any(|arg| arg.contains("setglobalstate"))
                    && lower_args.iter().any(|arg| arg == "off")
                {
                    return blocked("disabling the application firewall is not allowed");
                }
            }
            "rm" => {
                if lower_args
                    .iter()
                    .any(|arg| arg == "/" || arg == "/*" || arg == "--no-preserve-root")
                {
                    return blocked("recursively deleting the filesystem root is not allowed");
                }
            }
            "sh" | "bash" | "zsh" | "dash" | "ksh" => {
                if let Some(position) = args
                    .iter()
                    .position(|arg| arg == "-c" || arg == "-lc" || arg == "-ec" || arg == "-cl")
                {
                    if let Some(nested) = args.get(position + 1) {
                        check_policy_inner(nested, depth + 1)?;
                    }
                }
            }
            "eval" => {
                let nested = args.join(" ");
                check_policy_inner(&nested, depth + 1)?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn is_env_assignment(token: &str) -> bool {
    let Some((name, _)) = token.split_once('=') else {
        return false;
    };
    !name.is_empty()
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        && !name.chars().next().is_some_and(|ch| ch.is_ascii_digit())
}

fn split_shell_segments(command: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut chars = command.chars().peekable();
    let mut in_single = false;
    let mut in_double = false;
    while let Some(ch) = chars.next() {
        if in_single {
            current.push(ch);
            if ch == '\'' {
                in_single = false;
            }
            continue;
        }
        match ch {
            '\'' if !in_double => {
                in_single = true;
                current.push(ch);
            }
            '"' => {
                in_double = !in_double;
                current.push(ch);
            }
            '\\' if !in_double => {
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            ';' | '\n' | '|' | '&' | '`' | '(' | ')' if !in_double || ch == '`' => {
                if !current.trim().is_empty() {
                    segments.push(std::mem::take(&mut current));
                } else {
                    current.clear();
                }
            }
            '$' if !in_double && chars.peek() == Some(&'(') => {
                chars.next();
                if !current.trim().is_empty() {
                    segments.push(std::mem::take(&mut current));
                } else {
                    current.clear();
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() {
        segments.push(current);
    }
    segments
}

fn tokenize_segment(segment: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut chars = segment.chars().peekable();
    let mut in_single = false;
    let mut in_double = false;
    let mut has_token = false;
    while let Some(ch) = chars.next() {
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                current.push(ch);
            }
            continue;
        }
        if in_double {
            match ch {
                '"' => in_double = false,
                '\\' => {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                }
                _ => current.push(ch),
            }
            continue;
        }
        match ch {
            '\'' => {
                in_single = true;
                has_token = true;
            }
            '"' => {
                in_double = true;
                has_token = true;
            }
            '\\' => {
                if let Some(next) = chars.next() {
                    current.push(next);
                    has_token = true;
                }
            }
            ch if ch.is_whitespace() => {
                if has_token {
                    tokens.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            _ => {
                current.push(ch);
                has_token = true;
            }
        }
    }
    if has_token {
        tokens.push(current);
    }
    tokens
}

// ---------------------------------------------------------------------------
// Environment scrubbing
// ---------------------------------------------------------------------------

/// Environment variables that must never reach a model-initiated command.
pub fn is_sensitive_env(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    const NEEDLES: &[&str] = &[
        "KEY",
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "CREDENTIAL",
        "AUTH",
        "COOKIE",
        "PRIVATE",
        "SESSION",
        "OPENCODE",
        "DEEPSEEK",
        "ANTHROPIC",
        "OPENAI",
    ];
    NEEDLES.iter().any(|needle| upper.contains(needle))
}

// ---------------------------------------------------------------------------
// Seatbelt profile
// ---------------------------------------------------------------------------

fn sbpl_quote(path: &Path) -> String {
    let text = path.to_string_lossy();
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' | '\r' | '\0' => {}
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn canonical_or_absolute(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(path))
                .unwrap_or_else(|_| path.to_path_buf())
        }
    })
}

/// Build the Seatbelt profile used for shell commands.
pub fn build_seatbelt_profile(workspace: &Path, config: &ConfigPaths) -> String {
    let workspace = canonical_or_absolute(workspace);
    let mut profile =
        String::from("(version 1)\n(allow default)\n(deny file-write*)\n(allow file-write*\n");
    let mut write_allowed: Vec<PathBuf> = vec![
        workspace.clone(),
        PathBuf::from("/private/tmp"),
        PathBuf::from("/dev/null"),
        PathBuf::from("/dev/zero"),
        PathBuf::from("/dev/tty"),
        PathBuf::from("/dev/fd"),
    ];
    if let Ok(tmp) = std::env::var("TMPDIR") {
        if !tmp.trim().is_empty() {
            write_allowed.push(canonical_or_absolute(Path::new(tmp.trim())));
        }
    }
    write_allowed.push(canonical_or_absolute(&std::env::temp_dir()));

    let home = std::env::var_os("HOME").map(PathBuf::from);
    if let Some(home) = &home {
        // Only cache and package-download locations are writable outside the
        // workspace and temp directory. Toolchain configuration and dotfiles
        // (for example ~/.cargo/config.toml or shell startup files) stay
        // read-only so a command cannot establish persistence.
        for relative in [
            "Library/Caches",
            ".cache",
            ".cargo/registry",
            ".cargo/git",
            ".npm",
            "go/pkg/mod",
            ".bun/install/cache",
            ".pnpm-store",
        ] {
            write_allowed.push(home.join(relative));
        }
    }
    for path in &write_allowed {
        let literal = !matches!(
            path.to_string_lossy().as_ref(),
            "/dev/null" | "/dev/zero" | "/dev/tty"
        ) && path.to_string_lossy().starts_with("/dev/");
        if literal {
            profile.push_str(&format!("  (literal {})\n", sbpl_quote(path)));
        } else {
            profile.push_str(&format!("  (subpath {})\n", sbpl_quote(path)));
        }
    }
    profile.push_str(")\n");

    let read_denied = build_read_deny_list(&workspace, home.as_deref(), config.paths);
    if !read_denied.is_empty() {
        profile.push_str("(deny file-read*\n");
        for path in read_denied {
            profile.push_str(&format!("  (subpath {})\n", sbpl_quote(&path)));
        }
        profile.push_str(")\n");
    }
    profile
}

/// Path context needed to build a sandbox profile.
pub struct ConfigPaths<'a> {
    pub paths: &'a Paths,
}

fn build_read_deny_list(workspace: &Path, home: Option<&Path>, paths: &Paths) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = vec![
        canonical_or_absolute(&paths.config_dir),
        canonical_or_absolute(&paths.state_dir),
        canonical_or_absolute(&paths.auth_file),
    ];
    if let Some(home) = home {
        let canonical_home = canonical_or_absolute(home);
        for relative in [
            ".ssh",
            ".aws",
            ".gnupg",
            ".kube",
            ".docker",
            ".password-store",
            ".local/share/keyrings",
            ".config/gcloud",
            ".config/gh",
            ".config/hub",
            ".config/op",
            ".config/fish",
            "Library/Keychains",
            "Library/Cookies",
            "Library/Messages",
            "Library/Mail",
            "Library/Safari",
            "Library/Application Support/Google/Chrome",
            "Library/Application Support/Firefox",
            "Library/Application Support/BraveSoftware",
            "Library/Application Support/Arc",
        ] {
            candidates.push(canonical_home.join(relative));
        }
        for relative in [
            ".netrc",
            ".npmrc",
            ".pypirc",
            ".git-credentials",
            ".zshrc",
            ".bashrc",
            ".zprofile",
            ".bash_profile",
            ".profile",
            ".zsh_history",
            ".bash_history",
            ".viminfo",
            ".wget-hsts",
            ".cargo/credentials",
            ".cargo/credentials.toml",
        ] {
            candidates.push(canonical_home.join(relative));
        }
    }
    let mut denied = Vec::new();
    for candidate in candidates {
        // Never deny a directory that contains the workspace itself.
        if workspace.starts_with(&candidate) {
            continue;
        }
        // A file inside the workspace is only denied if explicitly the auth
        // file or inside config/state directories (covered above).
        if !denied.contains(&candidate) {
            denied.push(candidate);
        }
    }
    denied
}

// ---------------------------------------------------------------------------
// Execution
// ---------------------------------------------------------------------------

/// Raw result of one shell command.
#[derive(Clone, Debug)]
pub struct ShellResult {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub cancelled: bool,
    pub duration_ms: u64,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    pub sandboxed: bool,
}

impl ShellResult {
    pub fn success(&self) -> bool {
        self.exit_code == Some(0) && !self.timed_out && !self.cancelled
    }
}

#[derive(Default)]
struct Capture {
    data: Vec<u8>,
    truncated: bool,
}

fn read_stream<R: Read + Send + 'static>(
    mut reader: R,
    sink: Arc<Mutex<Capture>>,
    done: mpsc::Sender<()>,
) {
    let mut chunk = [0u8; 8192];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => {
                if let Ok(mut capture) = sink.lock() {
                    let remaining = CAPTURE_LIMIT_BYTES.saturating_sub(capture.data.len());
                    let take = remaining.min(count);
                    capture.data.extend_from_slice(&chunk[..take]);
                    if take < count {
                        capture.truncated = true;
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let _ = done.send(());
}

fn kill_process_group(pid: u32) {
    #[cfg(unix)]
    {
        let pgid = -(pid as i32);
        // SAFETY: `kill` is thread-safe; a negative PID targets the process
        // group created with `process_group(0)`. Failure is non-fatal.
        unsafe {
            libc::kill(pgid, libc::SIGKILL);
            libc::kill(pid as i32, libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
    }
}

/// Run a shell command inside the workspace with all guard rails applied.
pub fn run_shell(
    workspace: &Path,
    command: &str,
    timeout: Duration,
    config: &Config,
    paths: &Paths,
    cancel: &AtomicBool,
) -> Result<ShellResult, String> {
    let status = sandbox_status(config);
    let sandboxed = status.is_active();
    let profile = if sandboxed {
        Some(build_seatbelt_profile(workspace, &ConfigPaths { paths }))
    } else {
        None
    };

    let mut process = build_command(command, profile.as_deref());
    process
        .current_dir(workspace)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    // Scrub the inherited environment, keeping only non-sensitive variables.
    process.env_clear();
    for (name, value) in std::env::vars_os() {
        let name_text = name.to_string_lossy();
        if !is_sensitive_env(&name_text) {
            process.env(&name, &value);
        }
    }
    process
        .env("ASTER", "1")
        .env("NO_COLOR", "1")
        .env("PAGER", "cat")
        .env("GIT_PAGER", "cat")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("TERM", "dumb");

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        process.process_group(0);
    }

    let started = Instant::now();
    let mut child = process
        .spawn()
        .map_err(|error| format!("failed to start command: {error}"))?;
    let pid = child.id();

    let stdout_capture = Arc::new(Mutex::new(Capture::default()));
    let stderr_capture = Arc::new(Mutex::new(Capture::default()));
    let (done_tx, done_rx) = mpsc::channel::<()>();
    if let Some(stdout) = child.stdout.take() {
        let sink = Arc::clone(&stdout_capture);
        let tx = done_tx.clone();
        std::thread::spawn(move || read_stream(stdout, sink, tx));
    } else {
        let _ = done_tx.send(());
    }
    if let Some(stderr) = child.stderr.take() {
        let sink = Arc::clone(&stderr_capture);
        let tx = done_tx.clone();
        std::thread::spawn(move || read_stream(stderr, sink, tx));
    } else {
        let _ = done_tx.send(());
    }
    drop(done_tx);

    let exit_status;
    let mut timed_out = false;
    let mut cancelled = false;
    let mut killed = false;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                exit_status = Some(status);
                break;
            }
            Ok(None) => {}
            Err(error) => {
                return Err(format!("failed to wait for command: {error}"));
            }
        }
        if cancel.load(Ordering::Relaxed) && !killed {
            cancelled = true;
            killed = true;
            kill_process_group(pid);
        } else if started.elapsed() >= timeout && !killed {
            timed_out = true;
            killed = true;
            kill_process_group(pid);
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    // Give reader threads a moment to drain, then clean up any background
    // children that inherited the pipes so we never hang on them.
    let mut finished = 0usize;
    while finished < 2 {
        match done_rx.recv_timeout(Duration::from_millis(300)) {
            Ok(()) => finished += 1,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if !killed {
                    kill_process_group(pid);
                }
                let _ = done_rx.recv_timeout(Duration::from_millis(800));
                break;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    let duration_ms = started.elapsed().as_millis() as u64;
    let (stdout_bytes, stdout_truncated) = stdout_capture
        .lock()
        .map(|capture| (capture.data.clone(), capture.truncated))
        .unwrap_or_default();
    let (stderr_bytes, stderr_truncated) = stderr_capture
        .lock()
        .map(|capture| (capture.data.clone(), capture.truncated))
        .unwrap_or_default();
    let stdout = sanitize_text(&String::from_utf8_lossy(&stdout_bytes));
    let stderr = sanitize_text(&String::from_utf8_lossy(&stderr_bytes));
    Ok(ShellResult {
        stdout,
        stderr,
        exit_code: exit_status.and_then(|status| status.code()),
        timed_out,
        cancelled,
        duration_ms,
        stdout_truncated,
        stderr_truncated,
        sandboxed,
    })
}

#[cfg(unix)]
fn build_command(command: &str, profile: Option<&str>) -> Command {
    #[cfg(target_os = "macos")]
    if let Some(profile) = profile {
        let mut process = Command::new(SANDBOX_EXEC);
        process
            .arg("-p")
            .arg(profile)
            .arg("/bin/sh")
            .arg("-c")
            .arg(command);
        return process;
    }
    #[cfg(not(target_os = "macos"))]
    let _ = profile;
    let mut process = Command::new("/bin/sh");
    process.arg("-c").arg(command);
    process
}

#[cfg(not(unix))]
fn build_command(command: &str, profile: Option<&str>) -> Command {
    let _ = profile;
    let mut process = Command::new("cmd");
    process.arg("/C").arg(command);
    process
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_blocks_privilege_escalation_and_disk_destruction() {
        for blocked in [
            "sudo ls",
            "/usr/bin/sudo rm -rf build",
            "echo ok && reboot",
            "sh -c 'sudo cat /etc/shadow'",
            "eval \"doas true\"",
            "diskutil eraseDisk APFS Empty /dev/disk2",
            "dd if=/dev/zero of=/dev/disk0 bs=1m",
            "rm -rf /",
            "rm -rf /*",
            "csrutil disable",
            "nvram boot-args=whatever",
            "spctl --master-disable",
            "SUDO_ASKPASS=/tmp/x sudo ls",
        ] {
            assert!(
                check_command_policy(blocked).is_err(),
                "should block: {blocked}"
            );
        }
    }

    #[test]
    fn policy_allows_ordinary_commands() {
        for allowed in [
            "echo sudo is just a word",
            "cargo test --all-targets",
            "rm -rf ./target",
            "diskutil list",
            "dd if=/dev/zero of=/dev/null bs=1 count=1",
            "git status && git diff",
            "echo 'hello; reboot'",
            "VAR=1 cargo run",
            "env FOO=bar cargo build",
            "nice -n 5 cargo check",
        ] {
            assert!(
                check_command_policy(allowed).is_ok(),
                "should allow: {allowed}"
            );
        }
    }

    #[test]
    fn sensitive_env_detection() {
        for sensitive in [
            "DEEPSEEK_API_KEY",
            "OPENCODE_API_KEY",
            "GITHUB_TOKEN",
            "AWS_SECRET_ACCESS_KEY",
            "SSH_AUTH_SOCK",
            "NPM_CONFIG_//REGISTRY/:_AUTH",
            "DB_PASSWORD",
            "GOOGLE_APPLICATION_CREDENTIALS",
        ] {
            assert!(is_sensitive_env(sensitive), "{sensitive}");
        }
        for safe in [
            "PATH",
            "HOME",
            "TMPDIR",
            "JAVA_HOME",
            "CARGO_HOME",
            "LANG",
            "SHELL",
        ] {
            assert!(!is_sensitive_env(safe), "{safe}");
        }
    }

    #[test]
    fn profile_quotes_paths_and_denies_credentials() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let workspace = home.join("work dir \"quoted\"");
        let config_dir = home.join(".config/aster");
        let state_dir = home.join(".local/state/aster");
        let paths = Paths::at(config_dir.clone(), state_dir.clone());
        std::fs::create_dir_all(&workspace).unwrap();
        let profile = build_seatbelt_profile(&workspace, &ConfigPaths { paths: &paths });
        assert!(profile.contains("(deny file-write*)"));
        assert!(profile.contains("(deny file-read*"));
        assert!(profile.contains("work dir \\\"quoted\\\""));
        assert!(profile.contains(".ssh"));
        assert!(profile.contains("auth.toml"));
    }

    #[test]
    fn run_shell_captures_output_and_exit_code() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::from_root(dir.path().join("home"));
        let workspace = dir.path().join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        let config = Config {
            sandbox: SandboxMode::Off,
            ..Config::default()
        };
        let cancel = AtomicBool::new(false);
        let result = run_shell(
            &workspace,
            "printf 'out'; printf 'err' >&2; exit 3",
            Duration::from_secs(5),
            &config,
            &paths,
            &cancel,
        )
        .unwrap();
        assert_eq!(result.exit_code, Some(3));
        assert_eq!(result.stdout, "out");
        assert_eq!(result.stderr, "err");
        assert!(!result.success());
        assert!(!result.sandboxed);

        let ok = run_shell(
            &workspace,
            "pwd",
            Duration::from_secs(5),
            &config,
            &paths,
            &cancel,
        )
        .unwrap();
        assert_eq!(ok.exit_code, Some(0));
        assert_eq!(
            ok.stdout.trim(),
            workspace.canonicalize().unwrap().to_string_lossy()
        );
    }

    #[test]
    fn run_shell_times_out_and_kills_the_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::from_root(dir.path().join("home"));
        let workspace = dir.path().join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        let config = Config {
            sandbox: SandboxMode::Off,
            ..Config::default()
        };
        let cancel = AtomicBool::new(false);
        let start = Instant::now();
        let result = run_shell(
            &workspace,
            "sleep 30",
            Duration::from_millis(300),
            &config,
            &paths,
            &cancel,
        )
        .unwrap();
        assert!(result.timed_out);
        assert!(!result.success());
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn run_shell_scrubs_secret_environment_variables() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::from_root(dir.path().join("home"));
        let workspace = dir.path().join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        let config = Config {
            sandbox: SandboxMode::Off,
            ..Config::default()
        };
        let cancel = AtomicBool::new(false);
        // `env` output must not include keys even though this test cannot
        // mutate the process environment safely in parallel; the current
        // process environment may legitimately contain secrets in CI.
        let result = run_shell(
            &workspace,
            "env",
            Duration::from_secs(5),
            &config,
            &paths,
            &cancel,
        )
        .unwrap();
        for line in result.stdout.lines() {
            let name = line.split_once('=').map_or(line, |(name, _)| name);
            assert!(!is_sensitive_env(name), "leaked sensitive variable {name}");
        }
        assert!(result.stdout.contains("ASTER=1"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn seatbelt_confines_writes_and_hides_aster_credentials() {
        if !Path::new(SANDBOX_EXEC).exists() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let config_dir = home.join(".config/aster");
        let state_dir = home.join(".local/state/aster");
        std::fs::create_dir_all(&config_dir).unwrap();
        let auth_file = config_dir.join("auth.toml");
        std::fs::write(&auth_file, "deepseek = \"sk-test-secret-1234567890\"\n").unwrap();
        let paths = Paths::at(config_dir, state_dir);
        let workspace = dir.path().join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        let config = Config {
            sandbox: SandboxMode::Auto,
            ..Config::default()
        };
        let cancel = AtomicBool::new(false);

        // Writing inside the workspace works.
        let inside = run_shell(
            &workspace,
            "echo hello > inside.txt && cat inside.txt",
            Duration::from_secs(5),
            &config,
            &paths,
            &cancel,
        )
        .unwrap();
        assert!(inside.sandboxed);
        assert_eq!(inside.exit_code, Some(0), "stderr: {}", inside.stderr);
        assert_eq!(inside.stdout.trim(), "hello");

        // Reading the Aster auth file is denied by the sandbox.
        let read = run_shell(
            &workspace,
            &format!("cat '{}'", auth_file.display()),
            Duration::from_secs(5),
            &config,
            &paths,
            &cancel,
        )
        .unwrap();
        assert_ne!(read.exit_code, Some(0));
        assert!(read.stdout.is_empty(), "secret leaked: {}", read.stdout);
        assert!(!read.stderr.contains("sk-test-secret"));
        assert!(inside.sandboxed);

        // Writing outside the workspace and caches is denied. Use the real
        // home directory, which is outside TMPDIR.
        if let Some(real_home) = std::env::var_os("HOME") {
            let probe = PathBuf::from(real_home).join(format!(
                ".aster-sandbox-probe-{}",
                crate::util::random_hex(6)
            ));
            let write = run_shell(
                &workspace,
                &format!("echo bad > '{}'", probe.display()),
                Duration::from_secs(5),
                &config,
                &paths,
                &cancel,
            )
            .unwrap();
            assert_ne!(write.exit_code, Some(0));
            assert!(
                !probe.exists(),
                "sandbox allowed write to {}",
                probe.display()
            );
        }
    }
}
