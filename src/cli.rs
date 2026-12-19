//! Command-line interface: interactive chat, one-shot runs, sessions,
//! credentials, configuration, model catalogues, and diagnostics.

use std::fs;
use std::io::{self, IsTerminal, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use clap::{Args, Parser, Subcommand};
use serde_json::json;

use crate::agent::{
    spawn_turn, AgentEvent, ApprovalDecision, Approver, NoticeLevel, ToolViewStatus, TurnKind,
    TurnOutcome, TurnRequest,
};
use crate::api::fetch_models;
use crate::app::App;
use crate::auth::{AuthStore, KeySource};
use crate::config::{CliOverrides, Config, Effort, Mode, Paths, ThinkingMode, TokenProfile};
use crate::error::{AsterError, Result};
use crate::models::{
    format_context, DEEPSEEK_MODELS, OPENCODE_FREE_MODELS, OPENCODE_FREE_NON_CHAT,
    OPENCODE_GO_MODELS, OPENCODE_PAYG_MODELS,
};
use crate::provider::{resolve_endpoint, OpenCodePlan, ProviderKind};
use crate::sanitize::{one_line, sanitize_text, short_inline, truncate_chars};
use crate::session::{format_age, Session, SessionStore};
use crate::tools::shell::{sandbox_status, SandboxStatus};
use crate::tools::workspace::Workspace;
use crate::tools::ApprovalRequest;

const LONG_ABOUT: &str = "\
Aster is a calm, secure terminal coding agent for DeepSeek's official API and the \
OpenCode Console gateway (Go and pay-as-you-go).\n\n\
It edits files, searches code, runs sandboxed shell commands, tracks a visible plan, \
and saves resumable sessions — all in a single native binary with no Node.js, Bun, \
or Python runtime. Run `aster` with no subcommand for the interactive UI.";

const EXAMPLES: &str = "\
Examples:\n  \
aster                         Open the interactive agent\n  \
aster chat --resume latest    Continue the most recent session\n  \
aster run \"fix the failing tests\"          One-shot run (asks before edits/commands)\n  \
aster run --auto \"add unit tests\"          Unattended run (Seatbelt-sandboxed on macOS)\n  \
aster run --read-only \"explain this repo\"  Read-only planning, safe for scripts\n  \
aster auth set deepseek       Save an API key privately (mode 0600)\n  \
aster models --refresh        Show the live catalogue for the active provider\n  \
aster doctor --online         Check configuration, credentials, and connectivity";

#[derive(Parser, Debug)]
#[command(
    name = "aster",
    version,
    about = "A calm, secure terminal coding agent for OpenCode and DeepSeek",
    long_about = LONG_ABOUT,
    after_help = EXAMPLES,
    propagate_version = true
)]
pub struct Cli {
    /// Run as if Aster was started in DIR
    #[arg(long, global = true, value_name = "DIR")]
    pub cwd: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Open the interactive terminal UI (default when no subcommand is given)
    Chat(ChatArgs),
    /// Run one prompt non-interactively and print the answer
    Run(RunArgs),
    /// List bundled models, or fetch the live catalogue with --refresh
    Models(ModelsArgs),
    /// List, show, or remove saved sessions
    Sessions(SessionsArgs),
    /// Manage API keys stored in auth.toml (mode 0600)
    Auth(AuthArgs),
    /// Inspect or update configuration
    Config(ConfigArgs),
    /// Diagnose configuration, credentials, sandbox, and connectivity
    Doctor(DoctorArgs),
}

#[derive(Args, Clone, Debug, Default)]
pub struct ModelArgs {
    /// Provider: deepseek or opencode
    #[arg(long, value_name = "PROVIDER")]
    pub provider: Option<String>,
    /// Model id (for example deepseek-flash, glm-5.3, kimi-k3)
    #[arg(long, value_name = "MODEL")]
    pub model: Option<String>,
    /// OpenCode plan: go or payg
    #[arg(long, value_name = "PLAN")]
    pub opencode_plan: Option<String>,
    /// Override the provider API base URL for this run
    #[arg(long, value_name = "URL")]
    pub base_url: Option<String>,
    /// Thinking mode: auto, on, or off (DeepSeek)
    #[arg(long, value_name = "MODE")]
    pub thinking: Option<String>,
    /// Reasoning effort: auto, minimal, low, medium, high, xhigh, max
    #[arg(long, value_name = "EFFORT")]
    pub effort: Option<String>,
    /// Token profile: normal (default), economy (save tokens), quality (more tokens)
    #[arg(long, value_name = "PROFILE")]
    pub profile: Option<String>,
}

#[derive(Args, Clone, Debug, Default)]
pub struct ModeArgs {
    /// Build mode: auto-approve tools inside the sandbox (default unless config overrides)
    #[arg(long, alias = "build", conflicts_with_all = ["read_only", "ask"])]
    pub auto: bool,
    /// Plan mode: read-only; only read/search tools are available
    #[arg(long, alias = "plan", conflicts_with_all = ["auto", "ask"])]
    pub read_only: bool,
    /// Ask mode: request approval before edits and commands
    #[arg(long, conflicts_with_all = ["auto", "read_only"])]
    pub ask: bool,
}

impl ModelArgs {
    fn to_overrides(&self, mode: &ModeArgs) -> Result<CliOverrides> {
        let provider = self
            .provider
            .as_deref()
            .map(ProviderKind::parse)
            .transpose()?;
        let opencode_plan = self
            .opencode_plan
            .as_deref()
            .map(OpenCodePlan::parse)
            .transpose()?;
        let thinking = self
            .thinking
            .as_deref()
            .map(ThinkingMode::parse)
            .transpose()?;
        let effort = self.effort.as_deref().map(Effort::parse).transpose()?;
        let profile = self
            .profile
            .as_deref()
            .map(TokenProfile::parse)
            .transpose()?;
        let mode_override = if mode.auto {
            Some(Mode::Build)
        } else if mode.read_only {
            Some(Mode::Plan)
        } else if mode.ask {
            Some(Mode::Ask)
        } else {
            None
        };
        Ok(CliOverrides {
            provider,
            model: self.model.clone(),
            opencode_plan,
            base_url: self.base_url.clone(),
            thinking,
            effort,
            profile,
            mode: mode_override,
        })
    }
}

#[derive(Args, Debug)]
pub struct ChatArgs {
    /// Resume a saved session by id, or `latest`
    #[arg(short = 'r', long, value_name = "ID|latest")]
    pub resume: Option<String>,
    #[command(flatten)]
    pub model: ModelArgs,
    #[command(flatten)]
    pub mode: ModeArgs,
}

#[derive(Args, Debug)]
pub struct RunArgs {
    /// Resume a saved session by id, or `latest`
    #[arg(short = 'r', long, value_name = "ID|latest")]
    pub resume: Option<String>,
    /// Emit one JSON result object on stdout (progress goes to stderr)
    #[arg(long)]
    pub json: bool,
    /// Suppress progress notes and tool activity on stderr
    #[arg(long)]
    pub quiet: bool,
    /// Show model reasoning on stderr as it streams
    #[arg(long)]
    pub show_reasoning: bool,
    #[command(flatten)]
    pub model: ModelArgs,
    #[command(flatten)]
    pub mode: ModeArgs,
    /// The prompt. If omitted, Aster reads it from piped stdin.
    #[arg(value_name = "PROMPT")]
    pub prompt: Vec<String>,
}

#[derive(Args, Debug)]
pub struct ModelsArgs {
    /// Fetch the live model catalogue for the active provider
    #[arg(long)]
    pub refresh: bool,
}

#[derive(Args, Debug)]
pub struct SessionsArgs {
    #[command(subcommand)]
    pub action: Option<SessionsCommand>,
}

#[derive(Subcommand, Debug)]
pub enum SessionsCommand {
    /// List saved sessions (default)
    List,
    /// Print a saved session as plain text
    Show {
        /// Session id, or `latest`
        id: String,
    },
    /// Delete a saved session
    #[command(alias = "rm")]
    Remove {
        /// Session id
        id: String,
    },
    /// Branch a saved session into a new session with a fresh id
    Fork {
        /// Session id, or `latest`
        id: String,
        /// Optional title for the new session
        #[arg(long)]
        title: Option<String>,
    },
}

#[derive(Args, Debug)]
pub struct AuthArgs {
    #[command(subcommand)]
    pub action: AuthCommand,
}

#[derive(Subcommand, Debug)]
pub enum AuthCommand {
    /// Store an API key (prompted, or read from piped stdin)
    Set {
        /// Provider: deepseek or opencode
        provider: String,
    },
    /// Show where each provider's key comes from (never prints key values)
    Status,
    /// Remove a stored API key
    Clear {
        /// Provider: deepseek or opencode
        provider: String,
    },
}

#[derive(Args, Debug)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub action: ConfigCommand,
}

#[derive(Subcommand, Debug)]
pub enum ConfigCommand {
    /// Show the config, auth, and sessions paths
    Path,
    /// Print the effective configuration
    Show,
    /// Write a default configuration file
    Init {
        /// Overwrite an existing file
        #[arg(long)]
        force: bool,
    },
    /// Update one setting (provider, model, opencode_plan, mode, ...)
    Set { key: String, value: String },
}

#[derive(Args, Debug)]
pub struct DoctorArgs {
    /// Also test the network by fetching the provider's model list
    #[arg(long)]
    online: bool,
}

/// Run a parsed CLI command.
pub fn run(cli: Cli) -> Result<ExitCode> {
    if let Some(cwd) = &cli.cwd {
        let target = fs::canonicalize(cwd).map_err(|error| {
            AsterError::msg(format!("cannot enter '{}': {error}", cwd.display()))
        })?;
        if !target.is_dir() {
            return Err(AsterError::msg(format!(
                "'{}' is not a directory",
                target.display()
            )));
        }
        std::env::set_current_dir(&target)?;
    }
    let paths = Paths::discover();
    match cli.command {
        None => cmd_chat(
            ChatArgs {
                resume: None,
                model: ModelArgs::default(),
                mode: ModeArgs::default(),
            },
            &paths,
        ),
        Some(Command::Chat(args)) => cmd_chat(args, &paths),
        Some(Command::Run(args)) => cmd_run(args, &paths),
        Some(Command::Models(args)) => cmd_models(args, &paths),
        Some(Command::Sessions(args)) => cmd_sessions(args, &paths),
        Some(Command::Auth(args)) => cmd_auth(args, &paths),
        Some(Command::Config(args)) => cmd_config(args, &paths),
        Some(Command::Doctor(args)) => Ok(cmd_doctor(args, &paths)),
    }
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

fn current_workspace() -> Result<PathBuf> {
    let cwd = std::env::current_dir()?;
    let ws = Workspace::new(&cwd).map_err(AsterError::msg)?;
    Ok(ws.root().to_path_buf())
}

fn emit_warnings(warnings: &[String]) {
    for warning in warnings {
        eprintln!(
            "aster: warning: {}",
            truncate_chars(&one_line(warning), 400)
        );
    }
}

fn prepare_config(
    loaded: Config,
    paths: &Paths,
    overrides: &CliOverrides,
    resume: Option<&Session>,
) -> Result<(Config, Vec<String>)> {
    let mut config = loaded;
    if let Some(session) = resume {
        // Resuming adopts the session's provider/model/plan unless explicitly
        // overridden on the command line.
        if overrides.provider.is_none() {
            config.provider = session.provider;
        }
        if overrides.opencode_plan.is_none() {
            config.opencode_plan = session.opencode_plan;
        }
        let effective_provider = overrides.provider.unwrap_or(session.provider);
        if overrides.model.is_none() && effective_provider == session.provider {
            config.model = session.model.clone();
        }
    }
    config.apply_overrides(overrides)?;
    let warnings = config.normalize();
    let _ = paths;
    Ok((config, warnings))
}

fn load_session_for_resume(paths: &Paths, spec: &str) -> Result<Session> {
    SessionStore::new(&paths.sessions_dir).resolve(spec)
}

// ---------------------------------------------------------------------------
// chat
// ---------------------------------------------------------------------------

fn cmd_chat(args: ChatArgs, paths: &Paths) -> Result<ExitCode> {
    let loaded = Config::load(paths);
    let overrides = args.model.to_overrides(&args.mode)?;
    let resume = args
        .resume
        .as_deref()
        .map(|spec| load_session_for_resume(paths, spec))
        .transpose()?;
    let (config, extra_warnings) =
        prepare_config(loaded.config, paths, &overrides, resume.as_ref())?;
    let workspace = current_workspace()?;
    let mut warnings = loaded.warnings;
    warnings.extend(extra_warnings);
    // Print warnings before the alternate screen opens.
    emit_warnings(&warnings);
    let app = App::new(config, paths.clone(), workspace, resume);
    crate::tui::run_tui(app)?;
    Ok(ExitCode::SUCCESS)
}

// ---------------------------------------------------------------------------
// run (one-shot)
// ---------------------------------------------------------------------------

fn read_prompt(args: &RunArgs) -> Result<String> {
    if !args.prompt.is_empty() {
        return Ok(args.prompt.join(" "));
    }
    if io::stdin().is_terminal() {
        return Err(AsterError::msg(
            "no prompt provided. Usage: aster run \"your request\" (or pipe a prompt on stdin)",
        ));
    }
    let mut buffer = String::new();
    io::stdin()
        .take(1024 * 1024 + 1)
        .read_to_string(&mut buffer)
        .map_err(|error| AsterError::msg(format!("cannot read prompt from stdin: {error}")))?;
    if buffer.len() > 1024 * 1024 {
        return Err(AsterError::msg("stdin prompt is larger than 1 MiB"));
    }
    let prompt = buffer.trim().to_owned();
    if prompt.is_empty() {
        return Err(AsterError::msg("stdin prompt is empty"));
    }
    Ok(prompt)
}

fn terminal_approver(quiet: bool, cancel: Arc<AtomicBool>) -> Approver {
    let interactive = io::stdin().is_terminal() && io::stderr().is_terminal();
    let denial_noted = AtomicBool::new(false);
    Arc::new(move |request: ApprovalRequest| {
        if !interactive {
            if !denial_noted.swap(true, Ordering::Relaxed) && !quiet {
                eprintln!(
                    "aster: mutating tools need approval, but stdin is not a terminal; the call was denied. Re-run with --auto to allow edits and commands."
                );
            }
            return ApprovalDecision::Deny;
        }
        match prompt_for_approval(&request, &cancel) {
            Ok(decision) => decision,
            Err(_) => ApprovalDecision::Deny,
        }
    })
}

fn prompt_for_approval(
    request: &ApprovalRequest,
    cancel: &AtomicBool,
) -> io::Result<ApprovalDecision> {
    let mut stderr = io::stderr();
    writeln!(stderr)?;
    writeln!(
        stderr,
        "── approval needed · {} ──────────────────────────────",
        request.tool.name()
    )?;
    writeln!(stderr, "{}", sanitize_text(&request.summary))?;
    if let Some(warning) = &request.warning {
        writeln!(stderr, "⚠ {}", sanitize_text(warning))?;
    }
    let detail = sanitize_text(&request.detail);
    let lines: Vec<&str> = detail.lines().collect();
    let shown = lines.len().min(40);
    writeln!(stderr)?;
    for line in &lines[..shown] {
        writeln!(stderr, "  {line}")?;
    }
    if lines.len() > shown {
        writeln!(
            stderr,
            "  … {} more line(s) (use the interactive UI to scroll the full preview)",
            lines.len() - shown
        )?;
    }
    writeln!(stderr)?;
    write!(
        stderr,
        "Allow? [y] once  [a] this tool for this turn  [n] deny: "
    )?;
    stderr.flush()?;
    // Read stdin on a helper thread so SIGINT can cancel while we wait for an
    // answer; otherwise a restarted read(2) would block shutdown.
    let (line_tx, line_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut answer = String::new();
        let _ = io::stdin().read_line(&mut answer);
        let _ = line_tx.send(answer);
    });
    let answer = loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(ApprovalDecision::Deny);
        }
        match line_rx.recv_timeout(Duration::from_millis(100)) {
            Ok(answer) => break answer,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(ApprovalDecision::Deny),
        }
    };
    let decision = match answer.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => ApprovalDecision::AllowOnce,
        "a" | "always" => ApprovalDecision::AllowSession,
        _ => ApprovalDecision::Deny,
    };
    Ok(decision)
}

fn cmd_run(args: RunArgs, paths: &Paths) -> Result<ExitCode> {
    let loaded = Config::load(paths);
    let overrides = args.model.to_overrides(&args.mode)?;
    let resume = args
        .resume
        .as_deref()
        .map(|spec| load_session_for_resume(paths, spec))
        .transpose()?;
    let (config, extra_warnings) =
        prepare_config(loaded.config, paths, &overrides, resume.as_ref())?;
    let workspace = current_workspace()?;
    let prompt = read_prompt(&args)?;
    let mut warnings = loaded.warnings;
    warnings.extend(extra_warnings);
    if !args.quiet {
        emit_warnings(&warnings);
    }
    let session = resume.unwrap_or_else(|| {
        Session::new(
            &workspace,
            config.provider,
            config.opencode_plan,
            &config.model,
        )
    });
    let mode = config.mode;
    let cancel = Arc::new(AtomicBool::new(false));
    // Ctrl+C / SIGTERM cancel the worker gracefully so sandboxed child
    // processes are killed instead of being orphaned.
    let mut signal_ids = Vec::new();
    for signal in [
        signal_hook::consts::SIGINT,
        signal_hook::consts::SIGTERM,
        signal_hook::consts::SIGHUP,
    ] {
        if let Ok(id) = signal_hook::flag::register(signal, Arc::clone(&cancel)) {
            signal_ids.push(id);
        }
    }
    let (tx, rx) = mpsc::channel();
    let approver: Approver = if mode == Mode::Ask {
        terminal_approver(args.quiet, Arc::clone(&cancel))
    } else {
        crate::agent::auto_approver()
    };
    let request = TurnRequest {
        config: config.clone(),
        paths: paths.clone(),
        workspace: workspace.clone(),
        session,
        kind: TurnKind::Chat,
        input: Some(prompt),
    };
    let mut worker = Some(spawn_turn(request, tx, Arc::clone(&cancel), approver));

    let mut all_text = String::new();
    let mut last_assistant_text = String::new();
    let mut printed_any = false;
    let mut reasoning_header = false;
    let mut final_session: Option<Session> = None;
    let mut final_outcome: Option<TurnOutcome> = None;
    let mut final_error: Option<String> = None;
    let mut got_finished = false;
    let mut stdout = io::stdout();

    let mut cancel_deadline: Option<Instant> = None;
    loop {
        if cancel.load(Ordering::Relaxed) && cancel_deadline.is_none() {
            cancel_deadline = Some(Instant::now() + Duration::from_millis(2500));
        }
        let event = match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(event) => event,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if cancel_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    final_outcome = Some(TurnOutcome::Cancelled);
                    break;
                }
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if cancel.load(Ordering::Relaxed) {
                    final_outcome = Some(TurnOutcome::Cancelled);
                }
                break;
            }
        };
        match event {
            AgentEvent::ReasoningDelta(text) => {
                if args.show_reasoning && !args.json && !args.quiet {
                    let mut stderr = io::stderr();
                    if !reasoning_header {
                        let _ = writeln!(stderr, "\n[reasoning]");
                        reasoning_header = true;
                    }
                    let _ = write!(stderr, "{}", sanitize_text(&text));
                    let _ = stderr.flush();
                }
            }
            AgentEvent::TextDelta(text) => {
                all_text.push_str(&text);
                if !args.json {
                    let clean = sanitize_text(&text);
                    if !clean.is_empty() {
                        stdout.write_all(clean.as_bytes())?;
                        stdout.flush()?;
                        printed_any = true;
                    }
                }
            }
            AgentEvent::AssistantDone { content, .. } => {
                if !content.trim().is_empty() {
                    last_assistant_text = content;
                }
                if reasoning_header && !args.json && !args.quiet {
                    let _ = writeln!(io::stderr());
                    reasoning_header = false;
                }
            }
            AgentEvent::ToolStarted { name, summary, .. } => {
                if !args.quiet && !args.json {
                    eprintln!(
                        "  ⚙ {} {}",
                        sanitize_text(&name),
                        short_inline(&summary, 90)
                    );
                }
            }
            AgentEvent::ToolFinished {
                name,
                status,
                summary,
                duration_ms,
                ..
            } => {
                if !args.quiet && !args.json {
                    let icon = match status {
                        ToolViewStatus::Ok => "✓",
                        ToolViewStatus::Error => "✗",
                        ToolViewStatus::Denied => "⊘",
                        ToolViewStatus::Cancelled => "■",
                    };
                    eprintln!(
                        "  {} {} · {} ({:.1}s)",
                        icon,
                        sanitize_text(&name),
                        short_inline(&summary, 90),
                        duration_ms as f64 / 1000.0
                    );
                }
            }
            AgentEvent::Notice { level, text } => {
                if !args.quiet {
                    let prefix = match level {
                        NoticeLevel::Info => "aster",
                        NoticeLevel::Warn => "aster: note",
                    };
                    eprintln!("{prefix}: {}", truncate_chars(&one_line(&text), 400));
                }
            }
            AgentEvent::Finished {
                session,
                outcome,
                error,
            } => {
                final_session = session.map(|boxed| *boxed);
                final_outcome = Some(outcome);
                final_error = error;
                got_finished = true;
                break;
            }
            AgentEvent::StepStarted { .. }
            | AgentEvent::UsageUpdated(_)
            | AgentEvent::PlanUpdated(_)
            | AgentEvent::ApprovalRequest { .. } => {}
        }
    }
    for id in signal_ids {
        signal_hook::low_level::unregister(id);
    }
    if got_finished {
        if let Some(handle) = worker.take() {
            let _ = handle.join();
        }
    } else {
        // Cancelled while the worker was blocked (for example on network
        // input). Detach it; the process is about to exit.
        drop(worker.take());
    }

    let outcome = final_outcome.unwrap_or(TurnOutcome::Error);
    let error = final_error.or_else(|| {
        if final_session.is_none() {
            Some("the agent worker stopped unexpectedly".to_owned())
        } else {
            None
        }
    });

    if !args.json && printed_any && !all_text.ends_with('\n') {
        stdout.write_all(b"\n")?;
        stdout.flush()?;
    }

    if args.json {
        let session = final_session.as_ref();
        let final_text = session
            .and_then(Session::final_assistant_text)
            .filter(|text| !text.is_empty())
            .unwrap_or(last_assistant_text);
        let status = match outcome {
            TurnOutcome::Completed => "completed",
            TurnOutcome::Cancelled => "cancelled",
            TurnOutcome::MaxSteps => "max_steps",
            TurnOutcome::Error => "error",
        };
        let payload = json!({
            "version": crate::VERSION,
            "session_id": session.map(|s| s.id.clone()),
            "provider": session.map(|s| s.provider),
            "opencode_plan": session.map(|s| s.opencode_plan),
            "model": session.map(|s| s.model.clone()),
            "status": status,
            "text": final_text,
            "error": error,
            "plan": session.map(|s| s.plan.clone()).unwrap_or_default(),
            "changes": session.map(|s| s.changes.clone()).unwrap_or_default(),
            "usage": session.map(|s| s.usage.clone()),
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_owned())
        );
        return Ok(match outcome {
            TurnOutcome::Completed => ExitCode::SUCCESS,
            TurnOutcome::Cancelled => ExitCode::from(130),
            _ => ExitCode::from(1),
        });
    }

    match outcome {
        TurnOutcome::Completed | TurnOutcome::MaxSteps => Ok(ExitCode::SUCCESS),
        TurnOutcome::Cancelled => {
            eprintln!("aster: cancelled");
            Ok(ExitCode::from(130))
        }
        TurnOutcome::Error => Err(AsterError::msg(
            error.unwrap_or_else(|| "the request failed".to_owned()),
        )),
    }
}

// ---------------------------------------------------------------------------
// models
// ---------------------------------------------------------------------------

fn print_presets(title: &str, presets: &[crate::models::Preset]) {
    println!("{title}");
    for preset in presets {
        println!(
            "  {:<28} {:<28} {:<6} think: {:<34} {}",
            preset.id,
            preset.name,
            format_context(u64::from(preset.context)),
            preset.reasoning.think_summary(),
            preset.note
        );
    }
    println!();
}

fn cmd_models(args: ModelsArgs, paths: &Paths) -> Result<ExitCode> {
    let loaded = Config::load(paths);
    let config = loaded.config;
    println!(
        "Bundled model presets — active: {} · {}\n",
        crate::app::provider_label(config.provider, config.opencode_plan),
        config.model
    );
    print_presets(
        "DeepSeek official API (https://api.deepseek.com)",
        DEEPSEEK_MODELS,
    );
    print_presets(
        "OpenCode Go (https://opencode.ai/inference/go)",
        OPENCODE_GO_MODELS,
    );
    print_presets(
        "OpenCode Pay-as-you-go (https://opencode.ai/inference)",
        OPENCODE_PAYG_MODELS,
    );
    print_presets(
        "OpenCode Free (limited-time promotions; normally restricted to the official OpenCode app)",
        OPENCODE_FREE_MODELS,
    );
    for preset in OPENCODE_FREE_NON_CHAT {
        println!(
            "  not chat-compatible: {} ({}) — {}",
            preset.id, preset.name, preset.note
        );
    }
    println!();
    println!("Any other model id accepted by the provider works via `/model <id>` or `aster config set model <id>`.");
    println!("OpenCode documents free-tier chat models as available only from inside the OpenCode app; other clients normally receive HTTP 403/429. Some free promotions log or train on requests (see notes). Use `/free` in the TUI for details.");

    if args.refresh {
        println!();
        let endpoint = resolve_endpoint(
            config.provider,
            config.opencode_plan,
            config.base_url_for(config.provider, config.opencode_plan),
        )?;
        let store = AuthStore::new(&paths.auth_file);
        let key_status = store.resolve(config.provider);
        if key_status.key.is_none() && config.provider == ProviderKind::DeepSeek {
            return Err(AsterError::msg(format!(
                "DeepSeek's live catalogue needs an API key. Run `aster auth set deepseek` or export {}.",
                config.provider.env_var()
            )));
        }
        let cancel = AtomicBool::new(false);
        let started = Instant::now();
        let models = fetch_models(&endpoint, key_status.key.as_ref(), "ses_catalogue", &cancel)
            .map_err(|error| AsterError::api(error.message))?;
        println!(
            "Live catalogue · {} ({}, {:.0} ms)",
            crate::app::provider_label(config.provider, config.opencode_plan),
            endpoint.models_url,
            started.elapsed().as_secs_f64() * 1000.0
        );
        if models.is_empty() {
            println!("  (the provider returned an empty list)");
        }
        for model in &models {
            let context = model
                .context
                .map(|tokens| format!(" · {} ctx", format_context(tokens)))
                .unwrap_or_default();
            let apis = if model.api_families.is_empty() {
                String::new()
            } else {
                format!(" · {}", model.api_families.join(","))
            };
            let note = model
                .note
                .as_ref()
                .map(|text| format!(" · {text}"))
                .unwrap_or_default();
            let think = format!(" · think {}", model.think_summary());
            let free = if model.free { " · free" } else { "" };
            println!(
                "  {:<34} {}{apis}{context}{think}{free}{note}",
                model.id, model.name
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

// ---------------------------------------------------------------------------
// sessions
// ---------------------------------------------------------------------------

fn cmd_sessions(args: SessionsArgs, paths: &Paths) -> Result<ExitCode> {
    let store = SessionStore::new(&paths.sessions_dir);
    match args.action.unwrap_or(SessionsCommand::List) {
        SessionsCommand::List => {
            let sessions = store.list()?;
            if sessions.is_empty() {
                println!(
                    "No saved sessions yet. Start one with `aster chat` or `aster run \"...\"`."
                );
                return Ok(ExitCode::SUCCESS);
            }
            println!(
                "{:<26} {:<12} {:>5}  {:<22} {:<10} TITLE",
                "SESSION", "UPDATED", "MSGS", "MODEL", "COST"
            );
            for summary in &sessions {
                let cost = summary
                    .cost_usd
                    .map(|cost| format!("${cost:.4}"))
                    .unwrap_or_else(|| "—".to_owned());
                let title = short_inline(&summary.title, 60);
                let model = short_inline(&summary.model, 22);
                println!(
                    "{:<26} {:<12} {:>5}  {:<22} {:<10} {}",
                    summary.id,
                    format_age(summary.updated_at),
                    summary.messages,
                    model,
                    cost,
                    title
                );
            }
            println!("\nResume with `aster chat --resume <id|latest>` or `aster run --resume <id|latest> \"...\"`.");
        }
        SessionsCommand::Show { id } => {
            let session = store.resolve(&id)?;
            println!(
                "Session {} · {}",
                session.id,
                session.title.as_deref().unwrap_or("Untitled")
            );
            println!(
                "Model {} · {} messages · workspace {}",
                session.model,
                session.messages.len(),
                session.workspace
            );
            println!();
            for message in &session.messages {
                match message.role.as_str() {
                    "user" => println!(
                        "You:\n{}\n",
                        sanitize_text(message.content.as_deref().unwrap_or(""))
                    ),
                    "assistant" => {
                        let content = message.content.as_deref().unwrap_or("");
                        if !content.trim().is_empty() {
                            println!("Aster:\n{}\n", sanitize_text(content));
                        }
                        for call in &message.tool_calls {
                            println!("  [tool call] {} {}", call.name, one_line(&call.arguments));
                        }
                    }
                    "tool" => {
                        let output = sanitize_text(message.content.as_deref().unwrap_or(""));
                        let preview: Vec<&str> = output.lines().take(4).collect();
                        println!("  [tool result]\n  {}\n", preview.join("\n  "));
                    }
                    _ => {}
                }
            }
        }
        SessionsCommand::Remove { id } => {
            let path = store.delete(&id)?;
            println!("Removed session {id} ({}).", path.display());
        }
        SessionsCommand::Fork { id, title } => {
            let parent = store.resolve(&id)?;
            if parent.messages.is_empty() {
                return Err(AsterError::msg("cannot fork an empty session"));
            }
            let workspace =
                current_workspace().unwrap_or_else(|_| PathBuf::from(&parent.workspace));
            let mut fork = parent.fork(&workspace, title.as_deref());
            store.save(&mut fork)?;
            println!(
                "Forked {} → {} ({})",
                parent.id,
                fork.id,
                fork.title.as_deref().unwrap_or("Untitled")
            );
            println!("Resume it with `aster chat --resume {}`.", fork.id);
        }
    }
    Ok(ExitCode::SUCCESS)
}

// ---------------------------------------------------------------------------
// auth
// ---------------------------------------------------------------------------

fn cmd_auth(args: AuthArgs, paths: &Paths) -> Result<ExitCode> {
    let store = AuthStore::new(&paths.auth_file);
    match args.action {
        AuthCommand::Set { provider } => {
            let provider = ProviderKind::parse(&provider)?;
            let raw = if io::stdin().is_terminal() {
                rpassword::prompt_password(format!("{} API key: ", provider))
                    .map_err(|error| AsterError::msg(format!("cannot read API key: {error}")))?
            } else {
                let mut buffer = String::new();
                io::stdin()
                    .take(4096)
                    .read_to_string(&mut buffer)
                    .map_err(|error| {
                        AsterError::msg(format!("cannot read API key from stdin: {error}"))
                    })?;
                buffer.lines().next().unwrap_or("").trim().to_owned()
            };
            store.set(provider, &raw)?;
            println!(
                "Saved {} key to {} (mode 0600).",
                provider,
                paths.auth_file.display()
            );
            if std::env::var_os(provider.env_var()).is_some() {
                println!(
                    "Note: {} is set in the environment and takes precedence over the stored key.",
                    provider.env_var()
                );
            }
        }
        AuthCommand::Status => {
            println!("Credential sources (values are never printed):\n");
            for provider in ProviderKind::ALL {
                let status = store.resolve(provider);
                let line = match (&status.key, &status.source) {
                    (Some(_), Some(KeySource::Env(name))) => {
                        format!("present · environment variable {name} (takes precedence)")
                    }
                    (Some(_), Some(KeySource::File)) => {
                        format!("present · {}", paths.auth_file.display())
                    }
                    _ => format!(
                        "missing · set {} or run `aster auth set {}`",
                        provider.env_var(),
                        provider
                    ),
                };
                println!("  {:<9} {line}", provider.as_str());
                if let Some(problem) = &status.problem {
                    println!("            problem: {}", short_inline(problem, 200));
                }
            }
            println!("\nAuth file: {}", paths.auth_file.display());
            #[cfg(unix)]
            if let Ok(meta) = fs::metadata(&paths.auth_file) {
                use std::os::unix::fs::PermissionsExt;
                let mode = meta.permissions().mode() & 0o777;
                println!("Auth file mode: {mode:04o}");
                if mode & 0o077 != 0 {
                    println!("Warning: auth.toml is readable by other users; Aster will tighten it to 0600 the next time it is read.");
                }
            }
        }
        AuthCommand::Clear { provider } => {
            let provider = ProviderKind::parse(&provider)?;
            let existed = store.clear(provider)?;
            if existed {
                println!("Removed stored {} key.", provider);
            } else {
                println!("No stored {} key was present.", provider);
            }
            if std::env::var_os(provider.env_var()).is_some() {
                println!(
                    "Note: {} is still set in the environment and will continue to be used.",
                    provider.env_var()
                );
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

// ---------------------------------------------------------------------------
// config
// ---------------------------------------------------------------------------

fn cmd_config(args: ConfigArgs, paths: &Paths) -> Result<ExitCode> {
    match args.action {
        ConfigCommand::Path => {
            println!("config    {}", paths.config_file.display());
            println!("auth      {}", paths.auth_file.display());
            println!("sessions  {}", paths.sessions_dir.display());
        }
        ConfigCommand::Show => {
            let loaded = Config::load(paths);
            emit_warnings(&loaded.warnings);
            if loaded.existed {
                match fs::read_to_string(&paths.config_file) {
                    Ok(text) => print!("{text}"),
                    Err(error) => {
                        return Err(AsterError::msg(format!("cannot read config: {error}")))
                    }
                }
                if !text_ends_with_newline(&paths.config_file) {
                    println!();
                }
            } else {
                println!(
                    "# No config file yet — showing defaults for {}",
                    paths.config_file.display()
                );
                print!("{}", loaded.config.to_commented_toml());
            }
        }
        ConfigCommand::Init { force } => {
            let created = Config::init_file(paths, force)?;
            if created {
                println!("Wrote {}", paths.config_file.display());
            } else {
                println!(
                    "{} already exists; use `aster config init --force` to overwrite it.",
                    paths.config_file.display()
                );
            }
        }
        ConfigCommand::Set { key, value } => {
            let loaded = Config::load(paths);
            emit_warnings(&loaded.warnings);
            let mut config = loaded.config;
            let warnings = config.set(&key, &value)?;
            config.save(paths)?;
            println!(
                "Saved {} = {} in {}",
                key.trim(),
                short_inline(&value, 120),
                paths.config_file.display()
            );
            if key.trim().eq_ignore_ascii_case("provider") {
                println!("Active model is now {}", config.model);
            }
            emit_warnings(&warnings);
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn text_ends_with_newline(path: &std::path::Path) -> bool {
    fs::read_to_string(path).is_ok_and(|text| text.ends_with('\n'))
}

// ---------------------------------------------------------------------------
// doctor
// ---------------------------------------------------------------------------

fn cmd_doctor(args: DoctorArgs, paths: &Paths) -> ExitCode {
    let loaded = Config::load(paths);
    let mut problems: Vec<String> = Vec::new();
    let workspace = std::env::current_dir()
        .map(|cwd| fs::canonicalize(&cwd).unwrap_or(cwd))
        .unwrap_or_else(|_| PathBuf::from("."));
    let config = &loaded.config;

    println!("aster {} · doctor\n", crate::VERSION);
    println!("workspace   {}", workspace.display());
    println!(
        "config      {} ({})",
        paths.config_file.display(),
        if loaded.existed {
            "loaded"
        } else {
            "defaults; no file yet"
        }
    );
    println!("sessions    {}", paths.sessions_dir.display());
    println!(
        "provider    {} · model {}",
        crate::app::provider_label(config.provider, config.opencode_plan),
        config.model
    );
    println!(
        "mode        {} ({})",
        config.mode.label(),
        config.mode.description()
    );
    println!(
        "profile     {} ({}) · thinking {} · effort {} · effective think: {} (supported: {})",
        config.profile.as_str(),
        config.profile.label(),
        config.thinking,
        config.effort,
        config.think_display_label(),
        config.think_supported_summary()
    );
    println!(
        "context     window {} tokens · effective budget {} tokens · auto-compaction trigger {} tokens",
        format_context(config.context_window() as u64),
        format_context(config.context_budget() as u64),
        format_context(config.compaction_threshold() as u64)
    );
    println!(
        "limits      tool output {} chars · max steps {} · mouse {} · theme {}",
        config.effective_max_tool_output(),
        config.effective_max_steps(),
        config.mouse,
        config.theme
    );
    match resolve_endpoint(
        config.provider,
        config.opencode_plan,
        config.base_url_for(config.provider, config.opencode_plan),
    ) {
        Ok(endpoint) => {
            println!("endpoint    {}", endpoint.chat_url);
        }
        Err(error) => {
            println!("endpoint    INVALID: {error}");
            problems.push(format!("endpoint: {error}"));
        }
    }
    let store = AuthStore::new(&paths.auth_file);
    let key_status = store.resolve(config.provider);
    match (&key_status.key, &key_status.source) {
        (Some(_), Some(source)) => println!("api key     present ({source})"),
        _ => {
            println!(
                "api key     MISSING — run `aster auth set {}` or export {}",
                config.provider,
                config.provider.env_var()
            );
            problems.push(format!("no API key for {}", config.provider));
        }
    }
    if let Some(problem) = &key_status.problem {
        println!("            problem: {}", short_inline(problem, 200));
        problems.push(problem.clone());
    }
    println!(
        "sandbox     {}",
        match sandbox_status(config) {
            SandboxStatus::Seatbelt => "Seatbelt available — shell commands are confined to the workspace, temp, and dev caches; credential stores are hidden".to_owned(),
            SandboxStatus::Off => "off (approval-only); set sandbox = \"auto\" to enable Seatbelt on macOS".to_owned(),
            SandboxStatus::Unavailable => "not available on this platform — approval prompts and workspace rules still apply".to_owned(),
        }
    );
    println!("auth file   {}", paths.auth_file.display());
    #[cfg(unix)]
    if let Ok(meta) = fs::metadata(&paths.auth_file) {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode() & 0o777;
        println!("auth mode   {mode:04o}");
        if mode & 0o077 != 0 {
            problems.push(format!(
                "auth.toml permissions {mode:04o} are too open (expected 0600)"
            ));
        }
    }
    for warning in &loaded.warnings {
        println!("warning     {warning}");
        problems.push(warning.clone());
    }
    if let Ok(workspace_obj) = Workspace::new(&workspace) {
        if let Some(instructions) = crate::prompt::load_project_instructions(&workspace_obj) {
            println!(
                "instructions {} ({} bytes)",
                instructions.file_name,
                instructions.content.len()
            );
        }
    }
    if args.online {
        let started = Instant::now();
        let endpoint = resolve_endpoint(
            config.provider,
            config.opencode_plan,
            config.base_url_for(config.provider, config.opencode_plan),
        );
        match endpoint {
            Ok(endpoint) => {
                let key = key_status.key.as_ref();
                if key.is_none() && config.provider == ProviderKind::DeepSeek {
                    println!("online      skipped — no DeepSeek API key");
                } else {
                    let cancel = AtomicBool::new(false);
                    match fetch_models(&endpoint, key, "ses_doctor", &cancel) {
                        Ok(models) => {
                            println!(
                                "online      ✓ reachable · {} model(s) · {:.0} ms",
                                models.len(),
                                started.elapsed().as_secs_f64() * 1000.0
                            );
                        }
                        Err(error) => {
                            println!("online      ✗ {}", short_inline(&error.message, 300));
                            problems.push(format!("online check: {}", error.message));
                        }
                    }
                }
            }
            Err(_) => {}
        }
    }

    println!();
    if problems.is_empty() {
        println!("✓ configuration looks healthy");
        ExitCode::SUCCESS
    } else {
        println!("✗ {} problem(s) need attention:", problems.len());
        for problem in &problems {
            println!("  - {}", short_inline(problem, 300));
        }
        println!(
            "\nHints: `aster auth set {}` · `aster models --refresh` · `aster config show`",
            config.provider
        );
        ExitCode::from(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parses_run_flags_and_defaults() {
        let cli = Cli::try_parse_from(["aster", "run", "--auto", "fix", "the", "bug"]).unwrap();
        match cli.command {
            Some(Command::Run(args)) => {
                assert!(args.mode.auto);
                assert_eq!(args.prompt, vec!["fix", "the", "bug"]);
            }
            other => panic!("unexpected command: {other:?}"),
        }
        let cli = Cli::try_parse_from(["aster"]).unwrap();
        assert!(cli.command.is_none());
        let err = Cli::try_parse_from(["aster", "run", "--auto", "--read-only", "x"]).unwrap_err();
        assert!(err.to_string().contains("cannot be used with"));
    }

    #[test]
    fn model_args_convert_to_overrides() {
        let args = ModelArgs {
            provider: Some("Deepseek".to_owned()),
            model: Some("deepseek-v4-pro".to_owned()),
            opencode_plan: None,
            base_url: Some("https://api.deepseek.com".to_owned()),
            thinking: Some("off".to_owned()),
            effort: Some("max".to_owned()),
            profile: Some("economy".to_owned()),
        };
        let mode = ModeArgs {
            auto: false,
            read_only: true,
            ask: false,
        };
        let overrides = args.to_overrides(&mode).unwrap();
        assert_eq!(overrides.provider, Some(ProviderKind::DeepSeek));
        assert_eq!(overrides.model.as_deref(), Some("deepseek-v4-pro"));
        assert_eq!(overrides.thinking, Some(ThinkingMode::Off));
        assert_eq!(overrides.effort, Some(Effort::Max));
        assert_eq!(overrides.profile, Some(TokenProfile::Economy));
        assert_eq!(overrides.mode, Some(Mode::Plan));
        let bad = ModelArgs {
            provider: Some("nope".to_owned()),
            ..ModelArgs::default()
        };
        assert!(bad.to_overrides(&ModeArgs::default()).is_err());
    }

    #[test]
    fn prepare_config_adopts_resumed_session_unless_overridden() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::from_root(dir.path());
        let mut session = Session::new(
            std::path::Path::new("/tmp/ws"),
            ProviderKind::DeepSeek,
            OpenCodePlan::Go,
            "deepseek-v4-pro",
        );
        session.add_user("hi");
        let base = Config::default(); // OpenCode + glm-5.3
        let (config, _) = prepare_config(
            base.clone(),
            &paths,
            &CliOverrides::default(),
            Some(&session),
        )
        .unwrap();
        assert_eq!(config.provider, ProviderKind::DeepSeek);
        assert_eq!(config.model, "deepseek-v4-pro");

        let overrides = CliOverrides {
            model: Some("deepseek-flash".to_owned()),
            ..CliOverrides::default()
        };
        let (config, _) = prepare_config(base.clone(), &paths, &overrides, Some(&session)).unwrap();
        assert_eq!(config.provider, ProviderKind::DeepSeek);
        assert_eq!(config.model, "deepseek-flash");

        let overrides = CliOverrides {
            provider: Some(ProviderKind::DeepSeek),
            ..CliOverrides::default()
        };
        let (config, _) = prepare_config(base, &paths, &overrides, None).unwrap();
        assert_eq!(config.provider, ProviderKind::DeepSeek);
        assert_eq!(config.model, "deepseek-flash");
    }
}
