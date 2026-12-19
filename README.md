# aster

**A calm, secure terminal coding agent in Rust — for DeepSeek, OpenCode, and every Mac (including Intel Catalina).**

English | [简体中文](README.zh-CN.md)

`aster` is a single native binary coding agent for developers whose machines
cannot run the current generation of Node.js/Bun-based agents. It targets
**macOS 10.15 Catalina on Intel** (and Apple Silicon, and Linux via source),
needs no Node.js, Bun, or Python runtime, and talks to two providers directly:

- **DeepSeek official API** — `https://api.deepseek.com`
- **OpenCode Console gateway** — OpenCode **Go** subscriptions and
  **pay-as-you-go** credits

It streams answers into a polished `ratatui` interface, reads and edits files,
searches code, runs sandboxed shell commands with approval, maintains a visible
plan, compacts long conversations, and saves resumable sessions as private
files. Everything in the UI is defensive by default: untrusted model, file, and
command output never reaches your terminal as raw escape sequences.

```text
 ◆ aster │ DeepSeek · deepseek-flash   ASK   ~/projects/demo              $0.0011 · ctx 2%
╭───────────────────────────────────────────────────────────────────────────╮╭ session ────────────────────╮
│  You                                                                      ││  PLAN                       │
│ ▌ create tui-note.txt                                                     ││   No plan yet.              │
│                                                                           ││                             │
│  ◆ aster                                                                  ││  ────────────────────────── │
│    thinking                                                               ││  CHANGES                    │
│   │ I should create the file the user asked for.                          ││   tui-note.txt              │
│    ✓ write_file tui-note.txt                                              ││     +1 -0  created          │
│                                                                           ││                             │
│  ◆ aster                                                                  ││  ────────────────────────── │
│ Created tui-note.txt from the TUI.                                        ││  USAGE                      │
│                                                                           ││   requests 2                │
│                                                                           ││   input    130              │
│                                                                           ││   output   30               │
│                                                                           ││   cost     $0.0011 · bal    │
│                                                                           ││   context  ~2k / 96k (2%)   │
╰───────────────────────────────────────────────────────────────────────────╯╰─────────────────────────────╯
╭──────────────────────────────────────────────────────────────────────────────────────────────────────────╮
│ Ask Aster to build, fix, or explain…   (/help for commands)                                              │
╰──────────────────────────────────────────────────────────────────────────────────────────────────────────╯
 Enter send · Ctrl+J newline · PgUp/PgDn scroll · /model · /help · Ctrl+B sidebar
```

## Why Aster?

Modern terminal agents such as Claude Code, Codex, and OpenCode assume recent
macOS versions and a modern JavaScript runtime. An Intel Mac stuck on macOS
10.15 Catalina cannot install those runtimes, even though the hardware is still
perfectly useful for writing code.

Aster takes a different route, inspired by the focused Rust terminal tools of
[summertools](https://github.com/orgs/summertools/repositories):

- **One static-style Rust binary** with a macOS 10.15 deployment target, rustls
  TLS (no OpenSSL, no system Node/Bun/Python), and a 256-colour fallback palette
  that looks right in Terminal.app.
- **A complete agent**, not a chat wrapper: streaming tool-calling loop, file
  tools, code search, planning, approvals, context compaction, persistent
  sessions, and a scriptable headless mode.
- **Defensive engineering**: workspace confinement, symlink-escape checks,
  `.git` protection, a macOS Seatbelt sandbox for shell commands, environment
  secret scrubbing, HTTPS-only endpoints, redirect refusal, API-key redaction,
  and terminal escape sanitisation.

## Contents

- [Features](#features)
- [Platform support](#platform-support)
- [Installation](#installation)
- [Quick start](#quick-start)
- [Providers and API details](#providers-and-api-details)
- [Using the terminal UI](#using-the-terminal-ui)
- [One-shot runs and scripting](#one-shot-runs-and-scripting)
- [CLI reference](#cli-reference)
- [Tools](#tools)
- [Sessions and context compaction](#sessions-and-context-compaction)
- [Configuration](#configuration)
- [Security and robustness](#security-and-robustness)
- [Development](#development)
- [Project layout](#project-layout)
- [Limitations](#limitations)
- [License](#license)

## Features

- **DeepSeek official API**
  - Default models `deepseek-flash` and `deepseek-v4-pro`.
  - Thinking control (`auto` / `on` / `off`) via the `thinking` extension and
    `reasoning_effort` mapping (`low` / `high` / `max`).
  - Correct `reasoning_content` capture, display, and replay on every assistant
    message when tools are present — the requirement that breaks naive
    integrations with DeepSeek thinking mode.
- **OpenCode Console gateway**
  - Works with **Go** (`/inference/go/...`) and **pay-as-you-go**
    (`/inference/...`) endpoints over OpenAI Chat Completions.
  - Sends the stable `x-opencode-session` header per conversation and a
    descriptive `User-Agent: aster/<version>` as the gateway requires.
  - Displays OpenCode usage, cost, billing source, and Go allowance metadata.
- **Polished ratatui TUI**
  - Streaming Markdown rendering with headings, lists, code blocks, links, and
    inline styling.
  - Optional visible reasoning, tool cards with status and failure excerpts, and
    a sidebar for plan, changed files, and usage/context.
  - Approval dialog with coloured unified diffs, command details, and risk
    warnings.
  - Model picker with live filtering across bundled DeepSeek, OpenCode Go, and
    OpenCode pay-as-you-go presets; session resume picker; help and status
    overlays; masked API-key onboarding.
- **Agent tools** — `read_file`, `write_file`, `edit_file`, `list_dir`,
  `find_files`, `search_text`, `run_command`, and `update_plan`.
- **Three approval modes** — `ask` (default), `readonly` (planning), and `auto`.
- **Resumable sessions** — private JSON files (mode `0600`) with titles, plans,
  changes, usage, and cost; resume from the CLI or the TUI picker.
- **Context management** — automatic and manual summarisation of older turns
  plus a deterministic trimming fallback for single huge turns.
- **Reliability** — SSE parsing that tolerates split chunks, gateways that omit
  `[DONE]`, and JSON fallbacks; safe retries before any output; actionable errors;
  graceful cancellation with process-group cleanup.
- **Scriptable CLI** — `aster run` with streaming text or `--json`, piped
  prompts, `--auto`, `--read-only`, and `--resume`.
- **macOS Intel Catalina build** — see [Installation](#installation).

## Platform support

| Platform | Status | Notes |
| --- | --- | --- |
| macOS 10.15+ on Intel (`x86_64`) | **Primary target** | Prebuilt archive targets `minos 10.15`; Seatbelt sandbox available |
| macOS 11+ on Apple Silicon (`aarch64`) | Supported | Prebuilt archive; Seatbelt sandbox available |
| Linux (`x86_64` / `aarch64`) | Build from source | Approval prompts and workspace confinement; no OS sandbox yet |
| Windows | Not supported yet | The code has partial `cfg` guards but is untested |

Terminal requirements: UTF-8 locale, minimum 58×16 cells (the layout is designed
for 104+ columns with the sidebar; narrower terminals automatically hide it),
and a 256-colour or truecolor terminal. `COLORTERM=truecolor` selects the
truecolor palette; otherwise Aster uses a tested 256-colour palette. Setting
`NO_COLOR` switches to a modifier-based monochrome theme.

## Installation

### Prebuilt binaries (recommended for macOS Intel 10.15)

Release archives and checksums are included in [`dist/`](dist):

```text
dist/aster-v0.1.0-macos-x86_64.tar.gz     macOS 10.15+ · Intel
dist/aster-v0.1.0-macos-aarch64.tar.gz    macOS 11+   · Apple Silicon
dist/SHA256SUMS
```

The included `install.sh` is intentionally boring and works offline. It selects
the archive for your Mac, verifies its SHA-256 digest against `SHA256SUMS`,
extracts only the regular `aster` executable, and atomically installs it into a
user-owned directory on `PATH`. It never uses `sudo` and never edits shell
startup files.

```sh
# From the repository directory (or a folder containing install.sh and dist/)
sh install.sh

# Pick a custom destination
ASTER_BIN_DIR="$HOME/bin" sh install.sh

# Install an explicit binary you built yourself
sh install.sh ./path/to/aster
```

If `~/.local/bin` is not on your `PATH`, add it:

```sh
export PATH="$HOME/.local/bin:$PATH"
```

Manual installation works too:

```sh
cd dist
shasum -a 256 -c SHA256SUMS
tar -xzf aster-v0.1.0-macos-x86_64.tar.gz
mkdir -p ~/.local/bin && mv aster ~/.local/bin/aster
aster --version
```

The Intel archive is built with `MACOSX_DEPLOYMENT_TARGET=10.15` and
`-mmacosx-version-min=10.15`; `otool -l` reports `minos 10.15` and the binary
links only system libraries and bundled rustls/ring code (no Homebrew, Node,
Python, or OpenSSL).

> **Gatekeeper note:** prebuilt binaries are not Apple-notarized (there is no
> Developer ID signature). If macOS quarantines an archive downloaded through a
> browser or AirDrop and refuses to start `aster`, verify the SHA-256 first,
> then either allow it in **System Preferences → Security & Privacy** or remove
> the quarantine attribute:
> `xattr -d com.apple.quarantine ~/.local/bin/aster` (and the same for the
> extracted binary before installing).

### From source

Requires Rust 1.89 or newer and the Xcode command line tools:

```sh
cargo build --release --locked
./target/release/aster --version

# or install into ~/.cargo/bin
cargo install --path . --locked
```

On an Intel Mac, build with the Catalina deployment target so C dependencies
match:

```sh
MACOSX_DEPLOYMENT_TARGET=10.15 cargo build --release --locked --target x86_64-apple-darwin
```

Maintainers can rebuild both macOS archives and `dist/SHA256SUMS` with:

```sh
sh scripts/build-release.sh
```

## Quick start

### 1. Configure a provider

Aster resolves API keys from environment variables first, then from
`~/.config/aster/auth.toml` (mode `0600`):

```sh
# DeepSeek official API
aster auth set deepseek          # prompts with hidden input
# or: export DEEPSEEK_API_KEY="sk-..."

# OpenCode Console (Go or pay-as-you-go)
aster auth set opencode          # prompts with hidden input
# or: export OPENCODE_API_KEY="oc_sk_..."
```

Then choose a provider/model. The default config is `opencode` + Go plan +
`glm-5.3`. Switch with commands or the TUI picker:

```sh
# DeepSeek official API
aster config set provider deepseek                 # model resets to deepseek-flash
aster config set model deepseek-v4-pro             # optional

# OpenCode Go (subscription)
aster config set provider opencode
aster config set opencode_plan go
aster config set model glm-5.3

# OpenCode pay-as-you-go (Console credits)
aster config set provider opencode
aster config set opencode_plan payg
aster config set model deepseek-v4.1-flash
```

Check everything:

```sh
aster doctor              # offline checks
aster doctor --online     # also calls the provider's model list
aster models --refresh    # bundled presets + live catalogue for the active provider
```

### 2. Start coding

```sh
cd ~/projects/my-app
aster                     # interactive UI, new session
aster chat --resume latest
```

Inside the TUI, type a request and press `Enter`. Example prompts:

- `Explain this codebase and point me to the entry points`
- `Find and fix the failing tests, then run them again`
- `Add a --verbose flag to the CLI, update README, and verify`

When Aster wants to write a file or run a command in the default `ask` mode, a
review dialog shows the diff or command. Press `y` to allow once, `a` to allow
that tool for the rest of the current turn, or `n`/`Esc` to deny.

## Providers and API details

| Provider | Plan | API key variable | Chat endpoint (default) | Default model |
| --- | --- | --- | --- | --- |
| DeepSeek | official API | `DEEPSEEK_API_KEY` | `https://api.deepseek.com/chat/completions` | `deepseek-flash` |
| OpenCode | Go | `OPENCODE_API_KEY` | `https://opencode.ai/inference/go/openai/v1/chat/completions` | `glm-5.3` |
| OpenCode | Pay-as-you-go | `OPENCODE_API_KEY` | `https://opencode.ai/inference/openai/v1/chat/completions` | `glm-5.3` |

### DeepSeek

- Base URL defaults to `https://api.deepseek.com` (override with
  `deepseek_base_url` or `--base-url`; `/v1` and full `/chat/completions` paths
  are normalised).
- Models: `deepseek-flash` (served by DeepSeek-V4.1-Flash-1214) and
  `deepseek-v4-pro`. Any other id accepted by your account works through
  `/model <id>`.
- Request extensions:
  - `thinking: {"type": "enabled" | "disabled"}` when `thinking` is `on`/`off`;
    omitted when `auto`.
  - `reasoning_effort`: `low`, `high`, or `max`. `medium`/`xhigh` map to `high`.
  - `stream: true` with `stream_options.include_usage: true`.
- **Reasoning replay:** every assistant message sent back to DeepSeek carries
  `reasoning_content` (an empty string when the model produced none). This
  satisfies DeepSeek's requirement that reasoning be replayed in full whenever
  `tools` is present, including turns without tool calls and across resume.
- Compaction summary requests use non-thinking mode (`thinking: disabled`) and
  no tools so summaries are quick and cheap.

### OpenCode Console

- OpenCode is an AI gateway serving many models through OpenAI, Anthropic,
  Gemini, and Responses APIs. Aster uses the **OpenAI Chat Completions** surface,
  which Console translates for every text model.
- Base URLs:
  - Go: `https://opencode.ai/inference/go/openai/v1`
  - Pay-as-you-go: `https://opencode.ai/inference/openai/v1`

  `opencode_base_url` also accepts the roots `https://opencode.ai/inference` or
  `https://opencode.ai/inference/go`, and normalises them to the endpoints
  above.
- Every request carries:
  - `Authorization: Bearer <key>`
  - `x-opencode-session: <stable session id>` so Console can route a
    conversation consistently and reuse prompt caches (required by Go)
  - `User-Agent: aster/<version>`
- Model list endpoint: `…/v1/models` under the same root. `aster models
  --refresh` calls it (a key is optional for the public catalogue; paid models
  still need a paid or Go key).
- Free-tier OpenCode models are only usable from inside OpenCode itself and
  return HTTP 403 to other clients; they are intentionally not listed.
- OpenCode plans and catalogues change. Bundled presets are a curated snapshot
  of coding models that speak Chat Completions natively; use `/model <id>` or
  `aster config set model <id>` for any other model your plan allows.
- Usage chunks with `cost`, `opencode.billing_source`, and `opencode.allowance`
  are parsed and shown in the sidebar and `/status`.
- `thinking` is never sent to OpenCode; `effort` is passed as
  `reasoning_effort` only when not `auto`.

### Endpoint safety

- HTTPS is required for remote hosts. Plain HTTP is allowed only for loopback
  (`localhost`, `127.0.0.1`, `::1`) so local proxies and tests work.
- URLs with embedded credentials, query strings, or fragments are rejected.
- Redirects are never followed; credentials cannot be forwarded by a redirect.
- Streaming responses, error bodies, and model lists are size-bounded.

## Using the terminal UI

Run `aster` or `aster chat`. Main areas:

- **Header** — provider · model, approval-mode badge, workspace, session cost or
  tokens, and context usage.
- **Transcript** — user messages, streamed agent Markdown, optional reasoning
  (`thinking`), tool cards, notices, and errors.
- **Sidebar** — visible as `PLAN`, `CHANGES` (session file-change ledger), and
  `USAGE` (requests, tokens, cache, reasoning, cost, context estimate). Toggle
  with `Ctrl+B`; auto-hidden below 104 columns.
- **Input** — multi-line editor with grapheme-aware cursor movement, bracketed
  paste, wrapping, and history.
- **Footer** — contextual hints, spinner with elapsed time, transient toasts, or
  a scrolled indicator.

### Keys

| Key | Action |
| --- | --- |
| `Enter` | Send message (or run a slash command) |
| `Ctrl+J` or `Alt+Enter` | Insert a newline |
| `Esc` | Cancel the running turn; deny an approval; clear input when idle |
| `Ctrl+C` | Cancel the running turn; clear non-empty input; quit when idle with empty input |
| `Ctrl+D` | Quit when idle with empty input |
| `PgUp` / `PgDn` | Scroll the transcript by a page |
| `Ctrl+Home` / `Ctrl+End` | Jump to the top / back to the latest output |
| `Ctrl+B` | Toggle the sidebar |
| `↑` / `↓` | Browse input history for single-line input |
| `Ctrl+A` / `Ctrl+E` | Start / end of the current line |
| `Ctrl+U` / `Ctrl+K` / `Ctrl+W` | Delete to line start / line end / previous word |
| `Alt+B` / `Alt+F` or `Ctrl+←` / `Ctrl+→` | Move by word |
| `Tab` | Insert two spaces |

In the approval dialog: `y` allow once, `a` allow that tool for the rest of the
session, `n` or `Esc` deny, `↑`/`↓`/`PgUp`/`PgDn` scroll the preview, and
`Ctrl+C` cancels the whole turn. Approvals are required for `write_file`,
`edit_file`, and `run_command`; read-only tools run freely.

### Slash commands

| Command | Description |
| --- | --- |
| `/help` | Full help overlay |
| `/model` | Open the model picker (DeepSeek, OpenCode Go, OpenCode pay-as-you-go) |
| `/model <id>` | Set a model id directly for the current provider/plan |
| `/provider deepseek` / `/provider opencode [go\|payg]` | Switch provider or OpenCode plan |
| `/mode [ask\|auto\|readonly]` | Show or change the approval mode |
| `/compact` | Summarise earlier turns to free context |
| `/new` | Start a fresh session |
| `/sessions` | Open the session resume picker |
| `/resume <id\|latest>` | Resume a session directly |
| `/retry` | Retry the last request (or continue after a failure) |
| `/reasoning` | Show or hide model reasoning |
| `/status` | Provider, endpoints, mode, workspace, usage, cost, plan, changes |
| `/diff` | List files changed in this session |
| `/connect` | Enter and store an API key (masked, mode `0600`) |
| `/quit` | Exit |

### Modes

| Mode | Reads/searches | Edits & commands | Best for |
| --- | --- | --- | --- |
| `ask` (default) | Automatic | Approval required per tool, then optional session approval | Normal development |
| `readonly` | Automatic | Not offered to the model | Exploration, planning, untrusted repos, scripts |
| `auto` | Automatic | Approved automatically | Unattended runs you trust; shell commands stay Seatbelt-sandboxed on macOS |

Change the mode with `/mode`, `aster config set mode <mode>`, or the `--auto` /
`--read-only` flags for `chat` and `run`.

## One-shot runs and scripting

```sh
aster run "explain the architecture of this repo"
aster run --read-only --json "list the risky parts of src/auth.rs"
aster run --auto "add unit tests for src/parser.rs and run them"
echo "summarise the TODOs in this project" | aster run --read-only
aster run --auto --resume latest "now update the README for that change"
```

- **Streaming mode** (default): assistant text is streamed to `stdout`; tool
  activity, notes, and approval prompts go to `stderr`. Raw markdown is printed
  as text with terminal control sequences stripped.
- **`--json`**: a single JSON object is printed to `stdout` at the end; progress
  stays on `stderr` (use `--quiet` to silence it).

```json
{
  "version": "0.1.0",
  "session_id": "ses_…",
  "provider": "deepseek",
  "opencode_plan": "go",
  "model": "deepseek-flash",
  "status": "completed",
  "text": "Created greeting.txt.",
  "error": null,
  "plan": [],
  "changes": [{"path": "greeting.txt", "added": 1, "removed": 0, "kind": "created"}],
  "usage": {"input_tokens": 32, "output_tokens": 12, "total_tokens": 44, "requests": 2}
}
```

- `status` is `completed`, `cancelled`, `max_steps`, or `error`.
- Exit codes: `0` completed (including `max_steps` with partial progress), `1`
  run error or usage error, `130` cancelled.
- **Approvals without a TUI:** if `stdin` is a terminal, `aster run` asks
  `[y] once / [a] this tool for this turn / [n] deny` on `stderr`. If `stdin` is not a
  terminal (CI, pipes), mutating tool calls are **denied** with a note telling
  you to pass `--auto`; read-only questions still work. `--read-only` never
  offers mutating tools. `--auto` approves everything explicitly.
- `Ctrl+C` / `SIGINT` cancels gracefully, kills sandboxed child process groups,
  and exits `130`.
- If no prompt argument is given, `aster run` reads up to 1 MiB from piped
  `stdin`.

## CLI reference

```text
aster [--cwd DIR] [COMMAND]

Commands:
  chat      Open the interactive terminal UI (default with no command)
  run       Run one prompt non-interactively
  models    List bundled models; --refresh fetches the live catalogue
  sessions  List, show, or remove saved sessions
  auth      set / status / clear API keys
  config    path / show / init / set
  doctor    Offline diagnostics; --online checks connectivity
```

Frequently used forms:

```sh
aster --cwd ~/projects/app chat
aster run --provider deepseek --model deepseek-v4-pro --read-only "review this"
aster run --provider opencode --opencode-plan payg --model kimi-k3 "…"
aster run --base-url http://127.0.0.1:8080/v1 --auto "…"   # local proxy / tests
aster sessions
aster sessions show latest
aster sessions remove ses_0123456789abcdef01234567
aster auth status
aster config path
aster config set context_tokens 64000
aster config set deepseek_base_url https://api.deepseek.com
```

Run option precedence: CLI flags > resumed session's provider/model/plan >
`config.toml` > built-in defaults.

## Tools

| Tool | Approval | Description |
| --- | --- | --- |
| `read_file` | none | Numbered UTF-8 lines with `start_line`/`end_line` paging (200 lines default, 400 max, 2 MiB file limit). Strips terminal controls; keeps tabs exact. Tells the model to read before editing. |
| `write_file` | required | Create or replace a text file (1 MiB max), creating parent directories. Shows a unified diff before writing; writes atomically and preserves existing permissions. |
| `edit_file` | required | Exact-string replacement. Fails on missing, non-unique, identical, binary, or oversized changes; `replace_all` is explicit. Shows a diff. |
| `list_dir` | none | Bounded tree view (depth 1–4, default 2; up to 400 entries). Heavy directories such as `.git`, `node_modules`, and `target` are shown but not descended. Symlinks are not followed. |
| `find_files` | none | Glob search skipping heavy directories. Patterns without `/` match file names at any depth (`*.rs`); patterns with `/` match relative paths (`src/**/*.rs`). |
| `search_text` | none | Literal or regex line search with optional glob and case sensitivity. Returns `path:line: text`; bounded to 300 matches. |
| `run_command` | required | Non-interactive `/bin/sh -c` command in the workspace root. Policy guard rail, scrubbed environment, process group, timeout (default 120 s), 1 MiB per-stream capture, Seatbelt on macOS, bounded output. |
| `update_plan` | none | Updates the visible plan (up to 20 steps; `pending`, `in_progress`, `completed`). |

Path, symlink, `.git`, size, and output limits are enforced before a tool call
is shown for approval. Tool results are bounded before being returned to the
model (`max_tool_output`, default 24,000 characters).

## Sessions and context compaction

- Sessions live in `$XDG_STATE_HOME/aster/sessions` (default
  `~/.local/state/aster/sessions`) or `$ASTER_HOME/sessions`, one JSON file per
  session, mode `0600`, directory `0700`.
- Session ids look like `ses_<24 hex>` and are reused as the OpenCode
  `x-opencode-session` header across resume, keeping gateway routing and prompt
  caching stable.
- Saved data includes messages (with DeepSeek reasoning for replay), plan,
  changed-file ledger, compaction summary, and usage/cost totals. API keys are
  never stored. Empty sessions are not listed.
- `/retry` retries the last user message if a turn failed before producing an
  answer, or asks the model to continue/retry otherwise.
- **Automatic compaction** runs before a request when estimated context exceeds
  75% of `context_tokens` (default 96,000):
  - Older turns before a user-message boundary are summarised by a quiet
    non-thinking request (up to 12,000 characters) and replaced by one system
    summary message; recent turns remain verbatim.
  - If summarising fails, Aster trims old tool outputs and then drops the oldest
    complete user turns while keeping tool-call/result pairing valid.
  - `/compact` forces summarisation when there is more than one user turn.
- Context usage shown in the UI is an estimate (ASCII ≈ 4 chars/token, non-ASCII
  counted conservatively).

## Configuration

Locations:

| What | Path |
| --- | --- |
| Config | `$ASTER_HOME/config.toml` or `$XDG_CONFIG_HOME/aster/config.toml` (default `~/.config/aster/config.toml`) |
| Credentials | `$ASTER_HOME/auth.toml` or `~/.config/aster/auth.toml` (mode `0600`) |
| Sessions | `$ASTER_HOME/sessions` or `$XDG_STATE_HOME/aster/sessions` (default `~/.local/state/aster/sessions`) |

`ASTER_HOME` puts config, credentials, and sessions in one directory, which is
also convenient for portable installs and tests.

### `config.toml`

```toml
# Aster configuration — API keys are never stored here.
provider = "opencode"            # opencode | deepseek
model = "glm-5.3"                # active model id
opencode_plan = "go"             # go | payg
deepseek_base_url = ""           # empty = https://api.deepseek.com
opencode_base_url = ""           # empty = per-plan default endpoint
thinking = "auto"                # auto | on | off   (DeepSeek only)
effort = "auto"                  # auto | low | medium | high | xhigh | max
mode = "ask"                     # ask | auto | readonly
show_reasoning = true
max_steps = 32                   # 1..=100 tool/response steps per turn
max_retries = 3                  # 0..=8 retries for 429/5xx before output
command_timeout_secs = 120       # 1..=3600 default shell timeout
context_tokens = 96000           # 8000..=1000000 compaction budget
max_tool_output = 24000          # 1000..=200000 characters returned to the model
max_tokens = 0                   # 0 = provider default; otherwise 256..=393216
sandbox = "auto"                 # auto | off (Seatbelt on macOS)
truecolor = "auto"               # auto | on | off (256-colour fallback)
```

Invalid or missing fields fall back safely with a warning; out-of-range numbers
are clamped. Update one value at a time with `aster config set <key> <value>`, or
edit the file and run `aster doctor`.

### Credentials

| Provider | Environment variable (takes precedence) | Stored file key |
| --- | --- | --- |
| DeepSeek | `DEEPSEEK_API_KEY` | `deepseek = "…"` in `auth.toml` |
| OpenCode | `OPENCODE_API_KEY` | `opencode = "…"` in `auth.toml` |

`aster auth set <provider>` reads a hidden prompt or piped stdin and writes
`auth.toml` atomically with mode `0600`. `aster auth status` shows the source
(environment vs file) and never prints values. Overly open permissions are
tightened automatically when the file is read.

## Security and robustness

See [SECURITY.md](SECURITY.md) for the full threat model. Highlights:

- **Workspace confinement** — every file tool canonicalises paths, refuses
  traversal and outside absolute paths, resolves symlinks (blocking escapes and
  dangling links for writes), and refuses `.git` internals for both reads and
  writes. Writes use atomic rename and preserve modes.
- **Shell sandbox on macOS** — with `sandbox = "auto"`, commands run under
  `/usr/bin/sandbox-exec` with a generated Seatbelt profile: writes only in the
  workspace, temp, and developer download caches; credential stores, keychains,
  browser profiles, shell dotfiles, and Aster's own config/state (including
  `auth.toml`) are unreadable; toolchain configs are not writable. The profile
  is tested to confirm workspace writes work while auth reads and home writes
  fail.
- **Approval modes** — default `ask` requires explicit approval for every
  mutating tool unless allowed for the current turn; `readonly` removes them from the
  model's tool list; non-interactive `aster run` denies mutations unless
  `--auto` is passed.
- **Guard rails** — a command policy refuses privilege escalation, disk
  formatting/partitioning, raw device writes, shutdown/reboot, and SIP/Gatekeeper
  disabling even in `auto` mode. This is accident prevention, not a boundary.
- **Secret handling** — environment variables containing key/token/secret/auth
  patterns are stripped from commands; API keys are wrapper-redacted and
  zeroised, redacted from errors, and never sent to shell commands or written to
  sessions.
- **Network** — HTTPS-only (loopback HTTP excepted), no redirects, no embedded
  URL credentials, bounded responses.
- **Terminal safety** — all rendered model/file/tool text passes through escape,
  control-character, and bidi-override sanitisation. Common Markdown only; no
  raw ANSI passthrough. Terminal state is restored on exit, errors, signals, and
  main-thread panics; worker panics are caught.
- **Process hygiene** — commands get their own process group; timeout,
  cancellation, `SIGINT`/`SIGTERM`/`SIGHUP`, and TUI quit all kill the group
  rather than orphaning children.
- **Session safety** — validated ids, 32 MiB load cap, structural validation,
  atomic `0600` writes.

## Development

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
sh scripts/build-release.sh
```

The test suite includes:

- Unit tests for sanitisation, SSE framing, markdown wrapping, input editing,
  workspace confinement, symlink escapes, `.git` refusal, tool schemas and
  execution, shell policy, environment scrubbing, process-group timeouts, and
  the real macOS Seatbelt profile.
- Integration tests against a local mock HTTP/1.1 server covering DeepSeek
  streaming tool calls and reasoning replay, OpenCode headers and billing
  metadata, retries with `Retry-After`, key redaction, incomplete streams,
  truncated tool calls, approval denial and session approval, read-only tool
  lists, automatic compaction, cancellation, CLI JSON/streaming output, non-TTY
  safety, session resume, SIGINT child cleanup, and `doctor`/`models --refresh`.
- Renderer tests at sizes from 20×8 to 140×40 for welcome, transcript, sidebar,
  busy/scrolled footers, approval dialogs, model/session pickers, masked key
  input, and info modals.

For a manual end-to-end TUI smoke test, run `aster chat` in a real terminal (or
a PTY harness) and verify welcome rendering, approval with `y`, streamed final
answer, `Ctrl+J` multi-line input, `/model` filtering, `/status`, `/help`,
cancellation with `Esc`, `/sessions`, `/new`, and `/quit`.

## Project layout

```text
src/
  main.rs        thin binary entry point (SIGPIPE, error formatting)
  cli.rs         clap commands: chat, run, models, sessions, auth, config, doctor
  config.rs      typed config, paths, overrides, validation
  auth.rs        API key wrapper, environment/file resolution, private storage
  provider.rs    provider identities, plans, endpoint normalisation and URL safety
  models.rs      bundled presets and live catalogue parsing
  api.rs         Chat Completions client: SSE accumulation, retries, errors
  sse.rs         bounded Server-Sent Events reader
  agent.rs       agent loop, tool approvals, cancellation, compaction, events
  prompt.rs      system prompt and AGENTS.md/ASTER.md loading
  session.rs     session model, validation, private persistence
  tools/
    mod.rs       schemas, argument validation, approval previews, execution
    workspace.rs canonical workspace confinement
    fs.rs        read/write/edit/list/find/search helpers and diffs
    shell.rs     policy guard rail, Seatbelt profile, process-group execution
  markdown.rs    Markdown/plain rendering with display-width wrapping
  theme.rs       truecolor, 256-colour, and NO_COLOR themes
  input.rs       grapheme-aware multi-line input editor
  app.rs         TUI state machine, commands, overlays, key handling
  ui.rs          ratatui rendering
  tui.rs         terminal lifecycle, signals, event loop
  sanitize.rs    terminal/bidi sanitisation and truncation
tests/
  integration.rs mock HTTP server + end-to-end agent/CLI tests
dist/            prebuilt macOS archives and SHA256SUMS
scripts/         release build script
```

## Limitations

- **macOS system requirements** — prebuilt archives cover macOS Intel 10.15+ and
  Apple Silicon 11+. Linux builds from source lack an OS-level sandbox; approvals
  and workspace rules still apply.
- **Unsigned binaries** — release archives are not Apple-notarized; see the
  Gatekeeper note under [Installation](#installation).
- **Not a VM** — in `auto` mode the model can still read any workspace file and
  use the network. Seatbelt is deprecated by Apple (though present on 10.15 and
  current macOS); see [SECURITY.md](SECURITY.md) for the threat model.
- **Chat Completions only** — models that only speak OpenAI Responses or
  Anthropic Messages natively go through OpenCode Console's Chat Completions
  translation; DeepSeek uses its OpenAI-compatible Chat Completions API.
- **No image/PDF input, MCP servers, plugins, or sub-agents yet.** The focus is
  a complete, reliable core loop for text-based coding work on older Macs.
- **OpenCode free-tier models** are restricted to the official OpenCode client
  and cannot be used by Aster.
- **Model catalogues change**; bundled presets are a snapshot. Use
  `aster models --refresh` and `/model <id>` for newer ids.
- **Cancellation while waiting for a slow model** takes effect when the next
  stream chunk arrives (or the request ends); commands cancel within one polling
  interval and kill their process group.

## License

MIT — see [LICENSE](LICENSE).
