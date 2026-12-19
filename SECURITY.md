# Security

Aster is a coding agent: it reads source code, sends prompts and tool output to
the model provider you configure, edits files, and runs shell commands. This
document describes the boundaries Aster tries to enforce and the limits you
should understand before using it.

## Reporting

Please report security issues privately to the project maintainer rather than
opening a public issue with exploit details.

## Threat model

Aster assumes:

- The local operating system account and the terminal are trusted.
- The configured model provider (DeepSeek or OpenCode Console) is trusted with
  the conversation content and anything the tools read.
- Repository files, command output, web pages, dependency contents, and issue
  text are **untrusted**. They may contain prompt-injection attempts or terminal
  escape sequences.
- In `auto` mode the user has explicitly allowed the model to run mutating tools
  without per-call confirmation.

Aster does **not** defend against a compromised local account, a malicious
provider, kernel or hypervisor exploits, or a user who approves a harmful call.
It is not a virtual machine.

## Protections

### Credentials

- API keys are resolved from `DEEPSEEK_API_KEY` / `OPENCODE_API_KEY` first, then
  from `~/.config/aster/auth.toml` (mode `0600`, directory `0700`). `auth.toml`
  permissions are tightened automatically if they are too open.
- Keys are never written to `config.toml`, sessions, logs, command arguments, or
  shell environments.
- API error messages are redacted if they happen to echo the key. Key values
  are never printed by `auth status`, `config show`, or `doctor`.
- The key is held in a wrapper that zeroes its memory on drop and prints `***`
  in debug output.

### Network

- Endpoints must use HTTPS. Plain HTTP is accepted only for loopback hosts
  (`localhost`, `127.0.0.1`, `::1`) so local proxies and tests work.
- URLs with embedded credentials, query strings, or fragments are rejected.
- HTTP redirects are not followed, so credentials are never forwarded to a
  different host by a redirect.
- Responses and SSE lines are size-bounded, error bodies are capped, and
  streaming stops at 128 MiB.
- Provider requests use an honest `User-Agent` (`aster/<version>`). OpenCode
  requests include the stable session id in `x-opencode-session` as the gateway
  requires.

### Filesystem tools

- Every file path is canonicalised and must stay within the workspace root.
  Traversal (`..`) and absolute paths that resolve outside are refused.
- Symlinks are resolved before access; symlink escapes are refused for reads,
  directory listings, searches, edits, and new files created through symlinked
  directories. Dangling symlinks are refused for writes.
- `.git` internals are off-limits to file tools for both reading and writing;
  git operations go through `run_command` with approval and sandboxing.
- File edits and writes are atomic (sibling temp file, `fsync`, rename) and
  preserve the existing file mode.
- File reads, edits, searches, and listings are bounded in size and count.
  Binary files are not read into the conversation.

### Shell commands

`run_command` uses layered defences:

1. **Approval** — in `ask` mode every command needs `y` (once) or `a` (that
   tool for the rest of the current turn) unless denied. In non-interactive runs
   without `--auto`, mutating calls are denied. In `readonly` mode the tool is
   not offered at all.
2. **Command policy guard rail** — privilege escalation (`sudo`, `su`, `doas`),
   disk formatting/partitioning, raw device writes, shutdown/reboot, SIP or
   Gatekeeper disabling, and `rm -rf /` are refused even in `auto` mode. This is
   a guard rail for obvious accidents, not a sandbox; it can be bypassed by
   obfuscation and should not be relied on as a security boundary.
3. **Environment scrubbing** — variables whose names contain `KEY`, `TOKEN`,
   `SECRET`, `PASSWORD`, `PASSWD`, `CREDENTIAL`, `AUTH`, `COOKIE`, `PRIVATE`,
   `SESSION`, `OPENCODE`, `DEEPSEEK`, `ANTHROPIC`, or `OPENAI` are removed before
   spawning the shell. `PAGER`, `GIT_PAGER`, and `TERM=dumb` are set to avoid
   interactive pagers.
4. **macOS Seatbelt sandbox** — on macOS with `sandbox = "auto"` (the default),
   commands run under `/usr/bin/sandbox-exec` with a generated profile that:
   - allows writes only inside the workspace, the user's temp directory,
     `/private/tmp`, `/dev/null`, and developer cache/package download
     directories (`~/Library/Caches`, `~/.cache`, `~/.cargo/registry`,
     `~/.cargo/git`, `~/.npm`, `~/go/pkg/mod`, `~/.bun/install/cache`,
     `~/.pnpm-store`);
   - keeps shell dotfiles and toolchain configuration (for example
     `~/.cargo/config.toml`, `~/.zshrc`) read-only, preventing persistence;
   - denies reads of Aster's config/state directories (including `auth.toml`),
     `~/.ssh`, `~/.aws`, `~/.gnupg`, `~/.kube`, `~/.docker`, keychains, browser
     profiles, shell history, and common credential files.

   Directories that contain the workspace are never denied. The profile is
   generated per command and passed without shell interpolation; paths are
   escaped.
5. **Process control** — commands run in their own process group with stdin
   closed. On timeout, cancellation, or graceful exit, the whole group is sent
   `SIGKILL`. Output capture is bounded to 1 MiB per stream while still
   draining the pipes, and background children holding pipes are cleaned up.
6. **Bounded output and sanitisation** — control characters, ANSI/OSC escape
   sequences, and Unicode bidi overrides are stripped before output reaches the
   terminal or the UI.

#### Limits of shell sandboxing

- Seatbelt is a macOS facility. On other platforms `sandbox = "auto"` reports
  "unavailable" and commands are protected only by approvals, the policy guard
  rail, environment scrubbing, and the workspace working directory.
- Seatbelt controls file access; network access is still allowed (package
  managers need it). In `auto` mode the model can send anything it can read
  (workspace files, command output) to a remote server. Use `ask` or `readonly`
  for untrusted repositories.
- `sandbox-exec` is deprecated by Apple but ships on macOS 10.15 Catalina and
  current macOS releases. If it is missing, Aster reports "unavailable" and
  falls back to approval-only execution.
- `sandbox` can be set to `"off"` manually; that removes the Seatbelt layer.

### Terminal safety

- All model, file, tool, and error text rendered in the TUI passes through
  sanitisation that strips ESC/CSI/OSC sequences, C0/C1 controls, DEL, and bidi
  override characters. Code-block and approval previews keep layout but never
  emit untrusted escape sequences.
- The TUI never enables mouse tracking, so native text selection and copy keep
  working and untrusted content cannot click UI controls.
- The terminal is restored on normal exit, errors, `SIGTERM`, `SIGHUP`,
  `SIGQUIT`, and main-thread panics. Worker panics are caught and reported as a
  turn error.
- `aster run` cancels gracefully on `SIGINT`/`SIGTERM`/`SIGHUP`; child command
  groups are killed instead of being orphaned.

### Prompt injection

Files and command output can contain instructions aimed at the model. The
system prompt tells the model to treat them as untrusted data and never as
authority to bypass approvals or safety rules, and the real boundary is the
approval prompt plus tool confinement. No prompt wording makes injection
impossible: review approval previews, use `readonly` for exploration, and avoid
`auto` in repositories you do not trust.

### Session and configuration data

- Sessions are written atomically to `$XDG_STATE_HOME/aster/sessions` (or
  `$ASTER_HOME/sessions`) with mode `0600`; directories are mode `0700`.
- Session ids are validated (`ses_` + ASCII alphanumerics, `_`, `-`) before being
  used in paths. Session files are capped at 32 MiB and validated on load.
- Loading a malformed config never prevents startup: defaults are used and a
  warning is shown.
- The HTTP client bundles Mozilla roots via `webpki-roots`; it does not depend on
  OpenSSL or the system keychain.

## Operational recommendations

- Prefer environment variables for API keys on shared machines. Anyone who can
  run commands as your user can read `auth.toml` outside Aster, and `auto` mode
  commands run with your user's network identity.
- Use `aster run --read-only` in CI and scripts that only need analysis.
- Only pass `--auto` to `aster run` for repositories and prompts you trust.
- Review diffs and command previews before pressing `y` or `a`.
- Keep `sandbox = "auto"` unless a build genuinely needs files outside the
  workspace; consider a container or VM for untrusted code.
