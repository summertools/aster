# aster

**A calm, secure terminal coding agent in Rust — for DeepSeek, OpenCode, and every Mac (including Intel Catalina).**

English | [简体中文](README.zh-CN.md) | [GitHub](https://github.com/summertools/aster)

`aster` is a single native binary coding agent for developers whose machines
cannot run the current generation of Node.js/Bun-based agents. It targets
**macOS 10.15 Catalina on Intel** (and Apple Silicon, and Linux via source),
needs no Node.js, Bun, or Python runtime, and talks to two providers directly:

- **DeepSeek official API** — `https://api.deepseek.com` with 1M-token context
- **OpenCode Console gateway** — OpenCode **Go** subscriptions and
  **pay-as-you-go** credits

It streams answers into a polished `ratatui` interface, reads and edits files,
searches code, runs sandboxed shell commands, maintains a visible plan,
monitors and compacts long conversations, keeps multiple sessions open in a top
tab bar, offers normal/economy/quality token profiles and model-aware thinking
strength controls, lists OpenCode's limited-time free models with their
supported thinking levels, and saves resumable or forked sessions as private
files. The default **BUILD** mode works autonomously without permission prompts,
**PLAN** mode is read-only, and `Tab` switches between them. The mouse wheel
scrolls history and clicks toggle thinking, tool details, modes, sidebar
sections, tabs, pickers, and approval buttons. Everything in the UI is
defensive by default: untrusted model, file, and command output never reaches
your terminal as raw escape sequences.

```text
 1 New session ×  2 Refactor auth ×                                              + New
 ◆ aster │ DeepSeek · deepseek-flash   BUILD   ~/projects/demo   $0.0011  ·  ctx ░░░░░░   0.22% 2.2k/1M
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
│ Created tui-note.txt from the TUI.                                        ││  CONTEXT                    │
│                                                                           ││   ░░░░░░░░   0.22%          │
│                                                                           ││   2.2k/1M tokens            │
│                                                                           ││   last reply 80 actual      │
│                                                                           ││  USAGE                      │
│                                                                           ││   requests 2                │
│                                                                           ││   input    130              │
│                                                                           ││   output   30               │
│                                                                           ││   cost     $0.0011 · bal    │
╰───────────────────────────────────────────────────────────────────────────╯╰─────────────────────────────╯
╭ BUILD · auto tools · sandboxed ──────────────────────────────────────────────────────────────────────────╮
│ Ask Aster to build, fix, or explain…   type / for commands                                               │
╰──────────────────────────────────────────────────────────────────────────────────────────────────────────╯
 Enter send · Tab Build/Plan · / commands · Ctrl+T new tab · PgUp/PgDn scroll · /help
```

## Why Aster?

Modern terminal agents such as Claude Code, Codex, and OpenCode assume recent
macOS versions and a modern JavaScript runtime. An Intel Mac stuck on macOS
10.15 Catalina cannot install those runtimes, even though the hardware is still
perfectly useful for writing code.

Aster takes a different route, inspired by the focused Rust terminal tools of
[summertools](https://github.com/orgs/summertools/repositories):

- **One static-style Rust binary** with a macOS 10.15 deployment target, rustls
  TLS (no OpenSSL, no system Node/Bun/Python), and automatic 256-colour theme
  conversion for Terminal.app.
- **A complete agent**, not a chat wrapper: streaming tool-calling loop, file
  tools, code search, planning, BUILD/PLAN modes, token-saving/quality
  profiles, model-aware thinking strength controls, accurate context monitoring
  with seamless auto-compaction, OpenCode free-model reference, session tabs,
  mouse interaction, persistent/forkable sessions, themes, and a scriptable
  headless mode.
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
- [Themes](#themes)
- [Token profiles and thinking strength](#token-profiles-and-thinking-strength)
- [Context monitoring](#context-monitoring)
- [One-shot runs and scripting](#one-shot-runs-and-scripting)
- [CLI reference](#cli-reference)
- [Tools](#tools)
- [Sessions and forking](#sessions-and-forking)
- [Configuration](#configuration)
- [Security and robustness](#security-and-robustness)
- [Development](#development)
- [Project layout](#project-layout)
- [Limitations](#limitations)
- [License](#license)

## Features

- **DeepSeek official API**
  - Models `deepseek-flash` and `deepseek-v4-pro`, both with a **1M-token context
    window** in Aster's presets and context budget.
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
- **BUILD / PLAN modes with `Tab`**
  - **BUILD** (default): every tool runs automatically without permission
    prompts so Aster can edit, test, and iterate end-to-end. Commands still run
    under the command policy, secret scrubbing, process-group control, and the
    macOS Seatbelt sandbox.
  - **PLAN**: read-only planning; mutation tools are not offered and are blocked
    even if the model hallucinates a call.
  - Optional **ASK** mode (`--ask` or `mode = "ask"`) brings back per-call
    approval dialogs with coloured diffs.
- **Slash-command guidance and completion**
  - Type `/` to open a floating command palette above the input with
    descriptions and argument hints. Keep typing to filter, use `↑`/`↓` to
    select, `Tab` to complete, `Enter` to run (or fill required arguments), and
    `Esc` to dismiss.
- **11 built-in themes**
  - **One Atom Dark** (default), One Light, GitHub Dark, GitHub Light,
    Catppuccin Mocha, Tokyo Night, Dracula, Nord, Gruvbox Dark, Rosé Pine, and
    Monokai. `/theme` opens a picker with live preview; every theme converts to
    256 colours automatically and respects `NO_COLOR`.
- **Session tabs**
  - The top bar shows every open session with its number, sanitised title, and
    a clickable `×` close button, plus `+ New` and `‹`/`›` overflow navigation.
  - `/new` and `/fork` open their result in a new tab; `/tab [n|next|prev]`,
    `/close`, `Ctrl+T`, `Ctrl+N`, and `Ctrl+P` manage tabs; `/resume` switches
    to an already-open tab or opens one.
  - Each tab keeps its own transcript, scroll position, and input draft.
    Creating, switching, or closing tabs is blocked while a turn is running so
    worker output can never land in the wrong session.
- **Mouse support** (enabled by default, `mouse = false` to opt out)
  - Wheel scrolls the transcript, overlays, pickers, slash palette, and
    approval details.
  - Click thinking headers and tool rows to collapse or expand details; click
    the header mode badge or input title to toggle BUILD/PLAN; click sidebar
    section headers to open context/changes/status overlays; click tab titles,
    `×`, `+ New`, and overflow arrows; click picker rows, slash commands, and
    approval buttons.
  - On macOS Terminal, hold **Option** while dragging to select text while
    mouse reporting is active.
- **Token profiles: normal / economy / quality**
  - **`normal`** (default) keeps the existing behaviour exactly: configured
    thinking/effort, full model window, configured tool-output cap and step
    limit. Normal mode shows **no profile badge**.
  - **`economy`** saves tokens and accepts lower quality: automatic thinking
    becomes `off` or the lowest supported level, the auto-compaction budget is
    halved, tool output is capped at 12k characters, and per-turn steps are
    halved (maximum 16). The input title shows a **`SAVE TOKENS`** badge.
  - **`quality`** spends more tokens for higher quality: automatic thinking
    becomes the highest supported level, the full model context budget is kept,
    tool output is raised to at least 48k characters, and per-turn steps are
    doubled (up to 100). The input title shows a **`HIGH QUALITY`** badge.
  - Configure with `/profile [normal|economy|quality]` (aliases `/tokens`,
    `/spend`), `profile = "..."` in `config.toml`, `aster config set profile
    ...`, or `--profile` on `chat`/`run`. Explicit `/think` settings override
    the profile's automatic thinking choice while the other limits still apply.
- **Thinking strength display and model-aware configuration**
  - The effective thinking strength is always shown in the input title
    (`think auto`, `think low`, `think max`, `think off`, …) and in
    `/status`; `/think` opens a model-aware overview and `/think <level>` sets
    `auto`, `off`, `minimal`, `low`, `medium`, `high`, `xhigh`, or `max` when
    the active model supports it.
  - Supported levels are shown in the `/think` overlay, `/profile`, `/status`,
    the `/free` list, every model-picker row, and `aster models`; they come
    from the live OpenCode catalogue snapshot (for example GLM-5.3 supports
    `auto/low/high/max`, DeepSeek V4 Pro on Go supports `auto/high/max`, and
    toggle-only MiniMax-M3 supports `auto/off`).
  - DeepSeek aliases map canonically (`minimal`/`low` → `low`,
    `medium`/`high`/`xhigh` → `high`, `max` → `max`). OpenCode sends
    `reasoning_effort` only when the model supports that level; switching to a
    model with a narrower range clamps to the nearest supported level, and
    fixed-reasoning models never receive invalid effort values. `none` is sent
    only for models with a toggle or explicit `none` level.
  - Configure via `/think`, `thinking`/`effort` in `config.toml`, `--thinking`
    / `--effort`, or `aster config set thinking|effort ...`.
- **OpenCode free models listed with thinking strengths**
  - Bundled snapshot of the public OpenCode catalogue (2026-12-19): 10
    limited-time free chat models plus the decision-only Jev 1.13 Free, each
    with context window, supported thinking strengths, and privacy notes.
  - View in `/free`, the model picker's **OpenCode Free** group, or
    `aster models`; `aster models --refresh` prints live `think …` and `free`
    markers. Selecting a free id via `/model` switches OpenCode to the
    pay-as-you-go endpoint where those ids are listed.
  - **Access caveat:** OpenCode documents free-tier chat models as available
    only inside the official OpenCode client; other clients (including Aster)
    normally receive HTTP 403/429 even with an API key. Aster refuses unsafe
    fallbacks, reports a targeted error hint, and clearly warns about
    limited-time promotions and models whose providers log or train on data.
- **Accurate context monitoring and seamless auto-compaction**
  - Aster uses each model's real context window as the denominator:
    DeepSeek and most paid OpenCode presets are 1M, Kimi presets are 1,048,576,
    `qwen3.8-max` is 262,144, `minimax-m3` is 512,000, `mistral-large-4` is
    524,288, and free models range from 200k to 4.19M; custom ids fall back to
    1M. `context_tokens = 0` means automatic; legacy v0.1 configs with
    `context_tokens = 96000` migrate automatically.
  - Automatic compaction keeps 50k headroom on 1M+ budgets (950k trigger) and
    10% headroom on smaller windows (for example 180k on a 200k free model).
    The economy profile halves the budget first (450k trigger on a 1M window;
    90k on a 200k model). An explicit `context_tokens` override triggers at 95%
    of the effective budget while still displaying usage against the real
    window.
  - Effective usage is the provider-reported prompt baseline from the last
    reply plus estimated tokens appended since then (or a local heuristic
    before the first reply), so the meter stays accurate across tool steps and
    new messages.
  - Header meter, sidebar CONTEXT section, and `/context` detail overlay with
    effective usage, measured baseline, component breakdown, token profile,
    effective thinking strength, trigger threshold, and the five largest
    messages. Compaction summarises older turns and continues the current
    request in the same turn; if the summary fails or is not enough, old tool
    outputs and turns are trimmed automatically.
- **More complete agent and session commands**
  - `/new [title]`, `/fork [title]`, `/tab [n|next|prev]`, `/close`,
    `/rename <title>`, `/sessions`, `/resume <id|latest>`, `/export [path]`,
    `/init`, `/compact`, `/context`, `/profile`, `/think`, `/free`, `/retry`,
    `/status`, `/diff`, and more.
  - CLI `aster sessions fork <id|latest> [--title TITLE]`.
- **Polished ratatui TUI**
  - Top session tabs with hitboxes, streaming Markdown, collapsible thinking
    and tool details, tool cards with status and failure excerpts, mode-coloured
    input frame whose title always shows effective thinking strength and (for
    non-normal profiles only) a `SAVE TOKENS` / `HIGH QUALITY` badge, approval
    dialog (ASK mode) with clickable buttons, model picker with live filtering
    and thinking-strength notes, session picker, theme picker, `/think` and
    `/free` overlays, masked API-key onboarding.
- **Agent tools** — `read_file`, `write_file`, `edit_file`, `list_dir`,
  `find_files`, `search_text`, `run_command`, and `update_plan`.
- **Reliability** — SSE parsing tolerant of split chunks, gateways that omit
  `[DONE]`, and JSON fallbacks; safe retries before any output; actionable
  errors; graceful cancellation with process-group cleanup.
- **Scriptable CLI** — `aster run` with streaming text or `--json`, piped
  prompts, `--read-only`/`--plan`, `--auto`/`--build`, `--ask`, and `--resume`.

## Platform support

| Platform | Status | Notes |
| --- | --- | --- |
| macOS 10.15+ on Intel (`x86_64`) | **Primary target** | Prebuilt archive targets `minos 10.15`; Seatbelt sandbox available |
| macOS 11+ on Apple Silicon (`aarch64`) | Supported | Prebuilt archive; Seatbelt sandbox available |
| Linux (`x86_64` / `aarch64`) | Build from source | Mode gates and workspace confinement; no OS sandbox yet |
| Windows | Not supported yet | The code has partial `cfg` guards but is untested |

Terminal requirements: UTF-8 locale, minimum 58×16 cells (the sidebar appears
at 104+ columns and when the main area has at least 19 rows, roughly 25+
terminal rows including the tab bar and input; it hides automatically on
narrow or short terminals), and a 256-colour or truecolor terminal.
`COLORTERM=truecolor` selects RGB palettes; otherwise Aster converts every theme
to its nearest xterm 256-colour palette. Setting `NO_COLOR` switches to a
modifier-based monochrome theme. Mouse reporting is enabled by default and can
be turned off with `aster config set mouse false`; with it on, hold **Option**
while dragging in macOS Terminal to select text.

## Installation

### Prebuilt binaries (recommended for macOS Intel 10.15)

Release archives and checksums are included in [`dist/`](dist):

```text
dist/aster-v0.4.2-macos-x86_64.tar.gz     macOS 10.15+ · Intel
dist/aster-v0.4.2-macos-aarch64.tar.gz    macOS 11+   · Apple Silicon
dist/SHA256SUMS
```

The included `install.sh` is intentionally boring and works offline. It selects
the archive for your Mac, verifies its SHA-256 digest against `SHA256SUMS`,
extracts only the regular `aster` executable, checks that it runs, and
atomically installs it into a user-owned directory on `PATH`. It never uses
`sudo` and never edits shell startup files.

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
tar -xzf aster-v0.4.2-macos-x86_64.tar.gz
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
aster                     # interactive UI, new session, BUILD mode
aster chat --resume latest
```

Inside the TUI, type a request and press `Enter`. Example prompts:

- `Explain this codebase and point me to the entry points`
- `Find and fix the failing tests, then run them again`
- `Add a --verbose flag to the CLI, update README, and verify`

Aster starts in **BUILD** mode: it edits files and runs sandboxed commands
without interrupting you. Press `Tab` at any time to switch to **PLAN**
(read-only planning), and `Tab` again to return to BUILD. Type `/` to see the
command palette, `/theme` to change colours, `/context` to inspect accurate
context usage, `/profile economy` or `/profile quality` to trade tokens for
quality, `/think` to inspect or set the model's thinking strength, and `/free`
to list OpenCode's limited-time free models. `Ctrl+T`, `/new`, or clicking
`+ New` opens another session tab; click a tab or use `Ctrl+N`/`Ctrl+P` to
switch. The mouse wheel scrolls the transcript, and clicking thinking labels or
tool rows folds details.

## Providers and API details

| Provider | Plan | API key variable | Chat endpoint (default) | Default model | Context |
| --- | --- | --- | --- | --- | --- |
| DeepSeek | official API | `DEEPSEEK_API_KEY` | `https://api.deepseek.com/chat/completions` | `deepseek-flash` | 1M |
| OpenCode | Go | `OPENCODE_API_KEY` | `https://opencode.ai/inference/go/openai/v1/chat/completions` | `glm-5.3` | 1M |
| OpenCode | Pay-as-you-go | `OPENCODE_API_KEY` | `https://opencode.ai/inference/openai/v1/chat/completions` | `glm-5.3` | 1M |

### DeepSeek

- Base URL defaults to `https://api.deepseek.com` (override with
  `deepseek_base_url` or `--base-url`; `/v1` and full `/chat/completions` paths
  are normalised).
- Models: `deepseek-flash` (served by DeepSeek-V4.1-Flash-1214, 1M context) and
  `deepseek-v4-pro` (1M context). Any other id accepted by your account works
  through `/model <id>`.
- Request extensions:
  - `thinking: {"type": "enabled" | "disabled"}` when `thinking` is `on`/`off`;
    omitted when `auto`.
  - `reasoning_effort`: `low`, `high`, or `max` (DeepSeek default `high`;
    `minimal`/`low` map to `low`, `medium`/`high`/`xhigh` map to `high`, and
    `max`/`ultra` map to `max`). `/think` accepts the supported levels and
    reports the mapping. `thinking` and `effort` are resolved through the
    active token profile only when both are `auto`.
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
- OpenCode plans and catalogues change. Bundled presets are a curated snapshot
  of coding models that speak Chat Completions natively; use `/model <id>` or
  `aster config set model <id>` for any other model your plan allows.
- Usage chunks with `cost`, `opencode.billing_source`, and `opencode.allowance`
  are parsed and shown in the sidebar and `/status`.
- `thinking` is never sent to OpenCode. `reasoning_effort` is sent only when
  the model's capability metadata supports the resolved level (or `none` for
  models with a toggle/`none` level); it is never sent as an unsupported level.
- **OpenCode free models (snapshot 2026-12-19):** the public catalogue
  currently lists the limited-time free models below. Aster shows them in
  `/free`, in the model picker under **OpenCode Free**, and in `aster models`;
  `/model` selects them on the pay-as-you-go endpoint. OpenCode's docs state
  that free-tier chat models are available only inside the official OpenCode
  client and other clients normally receive HTTP 403/429 even with an API key —
  if refused, choose a paid or Go model. Some free promotions log or train on
  requests (see notes), so avoid confidential data with those models.

  | Model | ID | Context | Supported thinking | Notes |
  | --- | --- | --- | --- | --- |
  | Big Pickle | `big-pickle` | 200k | fixed on (`auto` only) | stealth · data may improve model |
  | MiMo-V2.6-Flash Free | `mimo-v2.6-flash-free` | 200k | fixed on (`auto` only) | feedback promo |
  | DeepSeek V4.1 Flash Free | `deepseek-v4.1-flash-free` | 200k | `auto/off/low/high/max` | zero-retention |
  | Iceman Free | `iceman-free` | 262k | fixed on (`auto` only) | stealth · data used to improve |
  | Nemotron 3.5 Super VL Free | `nemotron-3.5-super-vl-free` | 1M | `auto/off/minimal/low/medium/high/xhigh` | NVIDIA trial logging |
  | Nemotron 3.5 Lightning Free | `nemotron-3.5-lightning-free` | 262k | fixed on (`auto` only) | NVIDIA trial logging |
  | Hy4 flash Free | `hy4-flash-free` | 1M | `auto/off/high` | zero-retention |
  | SubQ Savant 1.4 Free | `subq-savant-1.4-free` | 4.19M | `auto/low/high/max` (default high) | beta · daily limit · retained for misuse review |
  | Muse Ember 1.1 Free | `muse-ember-1.1-free` | 1M | `auto/minimal/low/medium/high/xhigh/max` | region-limited · 30d retention · not used for training |
  | Flint 1.1 Free | `flint-v1.1-free` | 262k | fixed on (`auto` only) | data may improve model |
  | Jev 1.13 Free | `jev-1.13-free` | 64k | no reasoning | decision (System One) API only; not usable for chat/tools |

  `aster models --refresh` reads the live catalogue and prints each model's
  current `think …` summary and `free` marker; official docs occasionally list
  additional region-gated promos (for example Tidepool Alpha Free) that the
  public catalogue may not return from your region.

### Endpoint safety

- HTTPS is required for remote hosts. Plain HTTP is allowed only for loopback
  (`localhost`, `127.0.0.1`, `::1`) so local proxies and tests work.
- URLs with embedded credentials, query strings, or fragments are rejected.
- Redirects are never followed; credentials cannot be forwarded by a redirect.
- Streaming responses, error bodies, and model lists are size-bounded.

## Using the terminal UI

Run `aster` or `aster chat`. Main areas:

- **Tab bar** — the top row lists open sessions as `N title ×` tabs, with `+ New`
  on the right and `‹`/`›` overflow arrows when there are more tabs than fit.
  The active tab is highlighted and uses the live session title; background
  tabs keep their own session, transcript, scroll position, and input draft.
- **Header** — provider · model, mode badge (`BUILD` / `PLAN` / `ASK`),
  workspace, last cost (or tokens), and the live context meter
  (`bar · percent · used/context window`; free and smaller-window models show
  their real window such as `200k` or `262k`).
- **Transcript** — user messages, streamed agent Markdown, collapsible
  reasoning (`thinking`), tool cards with clickable detail rows, notices, and
  errors.
- **Sidebar** — visible at 104+ columns when the main area has 19+ rows (about
  25+ terminal rows): `PLAN`, `CHANGES`, `CONTEXT` (bar, used/real window,
  provider-reported `last reply actual`), and `USAGE` (requests, tokens, cache,
  reasoning, cost). Toggle with `Ctrl+B`; click a section header to open its
  overlay.
- **Command palette** — opens above the input while typing `/`; shows matching
  commands, argument hints, and descriptions. Clicking a row runs it.
- **Input** — multi-line editor with grapheme-aware cursor movement, bracketed
  paste, wrapping, history, and a mode-coloured frame whose title always shows
  the effective thinking strength (`think auto`, `think low`, `think max`, …)
  alongside the mode meaning. When a non-normal token profile is active the
  title also shows **`SAVE TOKENS`** (economy, warning colour) or
  **`HIGH QUALITY`** (quality, accent colour); normal mode shows no profile
  badge. Clicking the title toggles BUILD/PLAN.
- **Footer** — contextual hints, spinner with elapsed time, transient toasts,
  or a scrolled indicator.

### Keys

| Key | Action |
| --- | --- |
| `Tab` (or `Shift+Tab`) | Toggle **BUILD** ↔ **PLAN** (when the `/` popup is open: complete the highlighted command) |
| `/` | Open slash-command guidance and completion |
| `↑` / `↓` | Select a command in the popup; otherwise browse single-line input history |
| `Enter` | Send message; in the popup: run the highlighted command (or fill required arguments) |
| `Ctrl+J` or `Alt+Enter` | Insert a newline |
| `Esc` | Dismiss the popup; cancel the running turn; close overlays; clear input when idle |
| `Ctrl+C` | Cancel the running turn; clear non-empty input; quit when idle with empty input |
| `Ctrl+D` | Quit when idle with empty input |
| `PgUp` / `PgDn` | Scroll the transcript by a page |
| `Ctrl+Home` / `Ctrl+End` | Jump to the top / back to the latest output |
| `Ctrl+B` | Toggle the sidebar |
| `Ctrl+T` | Open a new session tab (blocked while a turn is running) |
| `Ctrl+N` / `Ctrl+P` | Switch to the next / previous tab |
| `Ctrl+A` / `Ctrl+E` | Start / end of the current line |
| `Ctrl+U` / `Ctrl+K` / `Ctrl+W` | Delete to line start / line end / previous word |
| `Alt+B` / `Alt+F` or `Ctrl+←` / `Ctrl+→` | Move by word |

In overlays: `↑`/`↓` move or preview, `PgUp`/`PgDn` page, `Enter` confirm,
`Esc` cancel/close; clicking a session or model row selects and applies it,
and clicking outside closes the overlay. In the model picker, type to filter.
In the theme picker, moving previews the theme live, clicking a row previews it
and clicking the selected row applies it, and `Esc` restores the original
theme. In optional ASK mode, the approval dialog uses `y` allow once,
`a` allow that tool for the rest of the current turn, `n`/`Esc` deny,
`↑`/`↓`/`PgUp`/`PgDn` scroll the preview, and `Ctrl+C` cancels the whole turn;
the three action buttons are also clickable.

### Mouse

Mouse reporting is enabled by default (`mouse = true` in `config.toml`).
Only button/wheel presses and SGR coordinates are requested (`?1000h` +
`?1006h`); hover/drag motion tracking is deliberately disabled so moving the
mouse over the terminal cannot flood the event loop. Scroll events and left
clicks are matched against hitboxes rebuilt every frame from what is actually
on screen:

- **Wheel** scrolls the transcript (three lines per tick), info/help overlays,
  approval preview details, and moves the selection in the slash palette,
  model/session/theme pickers, and theme preview.
- **Stable history while streaming** — scrolling up during a live agent turn
  anchors the viewport to the same transcript lines; newly streamed output
  appends below without pushing the view down. Auto-follow resumes only when
  you scroll all the way back to the bottom, press `Ctrl+End`, or click the
  floating **`↓ Jump to latest`** pill in the transcript's bottom-right corner
  (which jumps to the currently streaming output). Finishing or cancelling a
  turn also preserves your scroll position; each tab keeps its own.
- **Click** a tab title to switch, `×` to close it, `+ New` to create a tab, and
  `‹`/`›` to move through hidden tabs. Closing a tab never deletes the saved
  session on disk; closing the last tab starts a fresh empty session.
- **Click** thinking headers or tool rows to collapse/expand details, the
  header mode badge or input title to toggle BUILD/PLAN, sidebar section
  headers to open context/changes/status overlays, and overlay rows to select,
  preview, or run.
- On macOS Terminal, hold **Option** while dragging to select and copy text
  while mouse reporting is active. Set `mouse = false` (or `aster config set
  mouse false`) to restore plain terminal selection and disable click/wheel
  handling entirely.

### Slash-command palette

Typing `/` shows every command (filtered as you keep typing). `Enter` runs the
highlighted command immediately; commands that require arguments (`/rename`,
`/resume`) are filled in with a trailing space instead. `Tab` completes the
command name without running it: no-argument commands are filled exactly, and
commands that accept arguments get a trailing space. `Esc` dismisses the popup
while keeping your text; a second `Esc` clears the input.

### Slash commands

| Command | Description |
| --- | --- |
| `/help` | Full help overlay |
| `/model [id]` | Pick a model (DeepSeek, OpenCode Go, OpenCode pay-as-you-go, OpenCode Free) or set an id |
| `/provider [deepseek\|opencode] [go\|payg]` | Switch provider or OpenCode plan (no args opens the model picker) |
| `/theme [name]` | Open the theme picker with live preview, or switch by name/id |
| `/mode [build\|plan\|ask]` | Show or set the mode (`Tab` toggles BUILD/PLAN) |
| `/plan` · `/build` | Switch directly to PLAN or BUILD |
| `/profile [normal\|economy\|quality]` | Show the token-profile guide/effective limits, or set normal (default, no badge), economy (save tokens, `SAVE TOKENS` badge), or quality (higher quality, `HIGH QUALITY` badge); aliases `/tokens`, `/spend` |
| `/think [auto\|off\|minimal\|low\|medium\|high\|xhigh\|max]` | Show configured/effective thinking strength, model default, and supported levels, or set a supported level for the active model; aliases `/thinking`, `/effort` |
| `/context` | Open the accurate context monitor (effective usage, real window, baseline, breakdown, profile-aware threshold, largest messages) |
| `/compact` | Summarise earlier turns to free context |
| `/free` | List OpenCode's free models with context windows, supported thinking strengths, access caveats, and privacy notes |
| `/new [title]` | Start a fresh session in a new tab |
| `/fork [title]` | Branch this conversation into a new session with a fresh id and open it in a new tab |
| `/tab [n\|next\|prev]` | Show tab status or switch to a tab by number / relative direction |
| `/close` | Close the current tab (saved sessions remain on disk) |
| `/rename <title>` | Rename and persist the current session |
| `/sessions` | Open the session resume picker |
| `/resume <id\|latest>` | Resume a session directly |
| `/export [path]` | Export this session as Markdown inside the workspace (default `aster-session-<id8>.md`) |
| `/init` | Ask Aster to analyse the repository and write `AGENTS.md` (BUILD mode) |
| `/retry` | Retry the last request (or continue after a failure) |
| `/reasoning` | Show or hide model reasoning |
| `/status` | Provider, model, mode, theme, workspace, usage, context, plan, changes |
| `/diff` | List files changed in this session |
| `/connect` | Enter and store an API key (masked, mode `0600`) |
| `/quit` | Exit |

Aliases: `/models` → `/model`, `/clear` → `/new`, `/tokens` or `/spend` →
`/profile`, `/thinking` or `/effort` → `/think`, `/auth` or `/login` →
`/connect`, `/exit` or `/q` → `/quit`, `/?` → `/help`.

### Modes

| Mode | Reads/searches | Edits & commands | Best for |
| --- | --- | --- | --- |
| **BUILD** (default) | Automatic | Auto-approved, no prompts; still under workspace rules, command policy, secret scrubbing, and macOS Seatbelt | Normal development and autonomous tasks in repositories you trust |
| **PLAN** | Automatic | Not offered to the model and blocked if hallucinated | Exploration, planning, untrusted repositories, scripts |
| **ASK** (optional) | Automatic | Approval required per tool, then optional approval for that tool for the rest of the turn | Extra confirmation when reviewing every change |

`Tab` toggles BUILD ↔ PLAN. `/mode`, `aster config set mode <mode>`, or the
`--auto`/`--build`, `--read-only`/`--plan`, and `--ask` CLI flags also set the
mode. If ASK is active, the first `Tab` moves to PLAN and the next to BUILD.

## Themes

Aster ships 11 built-in themes, all defined as RGB palettes and converted
automatically to xterm 256-colour palettes when truecolor is unavailable:

| Theme | Id | Notes |
| --- | --- | --- |
| **One Atom Dark** | `one-atom-dark` | Default · classic Atom One Dark blues, greens, and purples |
| One Light | `one-light` | Atom One Light for bright daytime terminals |
| GitHub Dark | `github-dark` | GitHub's dark canvas with high-contrast blue accents |
| GitHub Light | `github-light` | GitHub's light canvas |
| Catppuccin Mocha | `catppuccin-mocha` | Soft pastel mauve and lavender |
| Tokyo Night | `tokyo-night` | Deep indigo night with electric blue and violet |
| Dracula | `dracula` | Vivid purple and pink on charcoal |
| Nord | `nord` | Arctic, north-bluish calm |
| Gruvbox Dark | `gruvbox-dark` | Warm retro earth tones |
| Rosé Pine | `rosé-pine` (`rose-pine`) | Muted rose, gold, and iris on deep pine |
| Monokai | `monokai` | High-energy lime, pink, and cyan |

- `/theme` opens a picker. Focused rows preview live in the whole interface
  (header, transcript, sidebar, input, modal); `Enter` applies and persists the
  theme, `Esc` restores the original.
- `/theme Dracula`, `/theme "One Atom Dark"`, or
  `aster config set theme one-light` switch directly.
- `truecolor = "auto"` (default) uses RGB when `COLORTERM` advertises truecolor
  or a known modern terminal, otherwise 256 colours. `truecolor = "on"` / `"off"`
  force a mode; `NO_COLOR` forces monochrome modifiers while keeping the
  selected theme id.

## Token profiles and thinking strength

### Token profiles

A token profile is a one-command trade-off between token spend and model
quality. It never weakens Aster's safety boundaries: workspace confinement,
BUILD/PLAN/ASK gates, command policy, secret scrubbing, and Seatbelt behave
identically in every profile.

| Profile | Badge in UI | Automatic thinking | Context budget (1M model) | Tool output | Max steps (default 32) |
| --- | --- | --- | --- | --- | --- |
| **normal** (default) | none shown | configured `thinking`/`effort` (default `auto`) | full window, 950k trigger | configured cap (24k default) | configured (32 default) |
| **economy** | `SAVE TOKENS` | `off` if supported, else lowest level | 50% (500k, 450k trigger) | capped at 12k chars | halved, max 16 |
| **quality** | `HIGH QUALITY` | highest supported level | full window, 950k trigger | at least 48k chars | doubled, max 100 |

- Configure with `/profile normal|economy|quality` (aliases `/tokens`,
  `/spend`), `profile = "normal"` in `config.toml`, `aster config set profile
  economy`, or `--profile economy` on `aster chat` / `aster run`.
- `/profile` with no argument opens an overlay explaining all three profiles
  and showing the effective limits right now (including the actual budget for
  smaller-window or free models; for example a 200k model gets a 100k budget /
  90k trigger in economy).
- The profile badge appears **only** for economy and quality, in the input
  frame title; normal mode shows no profile badge so the default interface is
  unchanged. The effective thinking label is always shown next to it.
- Profile defaults apply to thinking only while `thinking` and `effort` are
  both `auto`; an explicit `/think <level>` or config setting overrides the
  thinking choice while the other limits (context budget, tool output, steps)
  still follow the active profile.

### Thinking strength

- The input title always shows the effective thinking strength (`think auto`,
  `think off`, `think low`, `think high`, `think max`, …). `/status`, `/think`,
  `/context`, `/profile`, and the model picker show the configured setting,
  effective level, and supported levels.
- `/think` (aliases `/thinking`, `/effort`) with no argument opens a
  model-aware overlay with the model default and supported levels; `/think
  <level>` accepts `auto`, `off`, `minimal`, `low`, `medium`, `high`, `xhigh`,
  or `max` only when the active model supports it, and gives an actionable
  error listing the supported levels otherwise.
- **DeepSeek** models support `auto`, `off`, `low`, `high`, `max`; compatibility
  aliases are mapped canonically (`minimal`/`low` → `low`, `medium`/`high`/
  `xhigh` → `high`, `max` → `max`). Chat requests send `thinking` (`enabled` /
  `disabled`) and `reasoning_effort` (`low` / `high` / `max`).
- **OpenCode** capability metadata comes from the catalogue snapshot:
  - `auto` sends no `reasoning_effort` (provider/model default).
  - `off` sends `reasoning_effort: "none"` only for models with a toggle or an
    explicit `none` level (for example `deepseek-v4.1-flash-free`, `hy4-flash-free`,
    `qwen3.8-max`, `minimax-m3`, `deepseek-v4.1-flash` on pay-as-you-go).
  - Explicit levels are sent only when listed in the model's capabilities. If
    you change to a model with a different range, an unsupported setting maps
    to the nearest supported level (ties prefer the lower-effort level);
    models with fixed reasoning never receive invalid effort values.
  - `/think on` is not needed; legacy `thinking = "on"` with `effort = "auto"`
    remains supported and displayed as `think on`.
- `/model` picker rows start with `think <supported levels>` and `/free` lists
  every free model's levels; `aster models` prints a `think:` column and
  `aster models --refresh` parses live `capabilities.reasoning` metadata.
- Settings persist as `thinking` and `effort` in `config.toml`; CLI flags
  `--thinking`, `--effort`, and `--profile` still work for one-off runs.

## Context monitoring

- **Real window, automatic budget.** Aster uses each model's real context
  window as the denominator and automatic budget: DeepSeek and most paid
  OpenCode presets are **1,000,000 tokens**; Kimi K3/K3.1 Pro are 1,048,576;
  `qwen3.8-max` is 262,144; `minimax-m3` is 512,000; `mistral-large-4` is
  524,288; free models range from 200k to 4.19M; custom ids fall back to 1M.
  The default `context_tokens = 0` means *automatic*. Automatic mode keeps 50k
  headroom on 1M+ budgets (**950k trigger** on 1M) and 10% headroom on smaller
  windows (for example 180k trigger on a 200k model). The economy profile
  halves the effective budget first (500k budget / 450k trigger on 1M; 100k /
  90k on 200k). An explicit `context_tokens` (8,000–4,000,000) sets the base
  budget and triggers at 95% of the effective budget; the meter denominator
  still reflects the real model window.
- **Legacy config migration.** v0.1 configs with the old default
  `context_tokens = 96000` and no `config_version = 2` are migrated
  automatically to `0` (automatic model window) with a warning; any other
  explicit budget is preserved.
- **Accurate measurement.** Aster tracks:
  - **Measured baseline** — provider-reported prompt tokens from the last
    completed model response, plus the assistant reply that followed and
    estimated tokens for every message appended since that reply. This keeps
    the reading accurate even after tool results or new user messages.
  - **Local next-request estimate** — system prompt (including `AGENTS.md`),
    tool schemas, messages, compaction summary, and plan — used until the first
    provider reply and shown as a breakdown in `/context`.
  - After compaction, trimming, or forking, the measured baseline resets until
    the next reply.
- **Where to see it:**
  - **Header**: colored mini bar, precise percentage of the real window (for
    example `0.22%`, `41%`), and `used/window` (`2.2k/1M`, `2.1k/200k`).
  - **Sidebar CONTEXT**: 8-cell bar with the same percentage, `used/window
    tokens`, and `last reply N actual` once a reply has arrived.
  - **`/context`**: effective usage out of the real window, provider-reported
    last reply, measured baseline plus newer-message tokens, effective source,
    local next-request estimate, token profile and effective thinking strength,
    system/instructions/tools/conversation/summary/plan breakdown, the
    profile-aware auto-compaction trigger and current budget usage, and the
    five largest messages with role, index, estimated tokens, and a preview.
- **Auto-compaction** runs before a request when effective usage exceeds the
  threshold (950k on a 1M automatic window, 450k in economy, 95% of an explicit
  budget):
  - Older complete turns before a user-message boundary are summarised by a
    quiet non-thinking request (transcript up to 500,000 characters, summary up
    to 12,000 characters) and replaced by one system summary message; recent
    turns are kept verbatim. The current request then **continues in the same
    turn** against the compacted history.
  - If the session is still over the limit after summarising, or if the
    summary request fails or returns nothing, Aster trims old tool outputs,
    drops the oldest complete user turns while keeping tool-call/result pairing
    valid, and strips old reasoning, resetting the measured baseline so the
    turn can continue safely.
  - `/compact` forces summarisation when there is more than one user turn.
- Token estimates are conservative for non-ASCII text; provider usage is the
  authoritative measurement after each reply.

## One-shot runs and scripting

```sh
aster run "explain the architecture of this repo"
aster run --read-only --json "list the risky parts of src/auth.rs"
aster run "add unit tests for src/parser.rs and run them"     # BUILD (default): no prompts
aster run --ask "refactor the parser"                         # approval before mutations
echo "summarise the TODOs in this project" | aster run --read-only
aster run --resume latest "now update the README for that change"
```

- **Streaming mode** (default): assistant text is streamed to `stdout`; tool
  activity, notes, and approval prompts go to `stderr`. Raw markdown is printed
  as text with terminal control sequences stripped.
- **`--json`**: a single JSON object is printed to `stdout` at the end; progress
  stays on `stderr` (use `--quiet` to silence it).

```json
{
  "version": "0.4.2",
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
- **Modes in `aster run`:**
  - Default **BUILD** approves tools automatically (Seatbelt still sandboxes
    shell commands on macOS); no `--auto` needed.
  - `--plan` / `--read-only` runs in PLAN; mutating tools are not offered.
  - `--ask` restores approval prompts. If `stdin` is not a terminal, mutating
    calls are denied with a note; read-only questions still work.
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
  models    List bundled models (with context windows); --refresh fetches the live catalogue
  sessions  list / show / remove (rm) / fork
  auth      set / status / clear API keys
  config    path / show / init / set
  doctor    Offline diagnostics; --online checks connectivity
```

Frequently used forms:

```sh
aster --cwd ~/projects/app chat
aster run --provider deepseek --model deepseek-v4-pro --plan "review this"
aster run --provider opencode --opencode-plan payg --model kimi-k3 "…"
aster run --profile economy "summarise this module"        # save tokens, lower effect
aster run --profile quality --effort max "review this design" # higher effect, more tokens
aster run --base-url http://127.0.0.1:8080/v1 "…"          # local proxy / tests
aster sessions
aster sessions show latest
aster sessions fork latest --title "Fix attempt B"
aster sessions remove ses_0123456789abcdef01234567
aster auth status
aster config path
aster config set context_tokens 64000
aster config set profile economy
aster config set theme tokyo-night
aster config set deepseek_base_url https://api.deepseek.com
```

Run option precedence: CLI flags > resumed session's provider/model/plan >
`config.toml` > built-in defaults.

## Tools

| Tool | Mutating | Description |
| --- | --- | --- |
| `read_file` | no | Numbered UTF-8 lines with `start_line`/`end_line` paging (200 lines default, 400 max, 2 MiB file limit). Strips terminal controls; keeps tabs exact. Tells the model to read before editing. |
| `write_file` | yes | Create or replace a text file (1 MiB max), creating parent directories. Shows a unified diff in approval previews; writes atomically and preserves permissions. |
| `edit_file` | yes | Exact-string replacement. Fails on missing, non-unique, identical, binary, or oversized changes; `replace_all` is explicit. |
| `list_dir` | no | Bounded tree view (depth 1–4, default 2; up to 400 entries). Heavy directories such as `.git`, `node_modules`, and `target` are shown but not descended. Symlinks are not followed. |
| `find_files` | no | Glob search skipping heavy directories. Patterns without `/` match file names at any depth (`*.rs`); patterns with `/` match relative paths (`src/**/*.rs`). |
| `search_text` | no | Literal or regex line search with optional glob and case sensitivity. Returns `path:line: text`; bounded to 300 matches. |
| `run_command` | yes | Non-interactive `/bin/sh -c` command in the workspace root. Policy guard rail, scrubbed environment, process group, timeout (default 120 s), 1 MiB per-stream capture, Seatbelt on macOS, bounded output. |
| `update_plan` | no | Updates the visible plan (up to 20 steps; `pending`, `in_progress`, `completed`). |

In BUILD mode, mutating tools are approved automatically. In PLAN mode they are
removed from the tool list and blocked by the executor if the model emits one
anyway. In ASK mode, mutating tools require approval unless allowed for the
current turn. Path, symlink, and `.git` limits are enforced before a tool call
can run. Tool results are bounded before being returned to the model
(`max_tool_output`, default 24,000 characters).

## Sessions and forking

- Sessions live in `$XDG_STATE_HOME/aster/sessions` (default
  `~/.local/state/aster/sessions`) or `$ASTER_HOME/sessions`, one JSON file per
  session, mode `0600`, directory `0700`.
- Session ids look like `ses_<24 hex>` and are reused as the OpenCode
  `x-opencode-session` header across resume, keeping gateway routing and prompt
  caching stable.
- Saved data includes messages (with DeepSeek reasoning for replay), plan,
  changed-file ledger, compaction summary, usage/cost totals, provider-reported
  `last_prompt_tokens`, and an optional `parent_id` for forks. API keys are
  never stored. Empty sessions are not listed.
- **Open tabs** — creating a session with `/new`, `Ctrl+T`, `+ New`, or a
  pristine startup opens a tab; `/tab [n|next|prev]` and `Ctrl+N`/`Ctrl+P`
  switch tabs. Each tab keeps its own transcript, scroll offset, and input
  draft. Definitions are sanitised before display; creating, switching, or
  closing tabs is blocked while a turn is running so worker events always
  belong to the visible session. Closing a tab never deletes its saved JSON;
  closing the last tab starts a fresh session.
- **Fork** (`/fork [title]` or `aster sessions fork <id|latest> [--title …]`)
  creates a new session with a fresh id, copies the conversation, plan,
  compaction summary, and change ledger, resets usage/context counters, and
  records the parent id. In the TUI the fork opens in a **new tab** immediately;
  the original conversation stays open in its own tab and untouched.
- **Resume** (`/resume <id|latest>` or `/sessions`) switches to the tab if that
  session is already open, replaces a pristine empty tab in place, or otherwise
  opens a new tab.
- **Rename** (`/rename <title>`) updates the title and saves it.
- **Export** (`/export [path]`) writes a Markdown transcript inside the
  workspace (same path confinement as file tools); tool outputs use safe fences,
  reasoning is placed in collapsed `<details>` blocks, and the default filename
  is `aster-session-<id8>.md`.
- `/retry` retries the last user message if a turn failed before producing an
  answer, or asks the model to continue/retry otherwise.
- `/init` asks the model to read the repository and create or update `AGENTS.md`
  (only in BUILD mode).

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
thinking = "auto"                # auto | on | off   (DeepSeek; OpenCode uses effort)
effort = "auto"                  # auto | minimal | low | medium | high | xhigh | max
profile = "normal"               # normal (default, no badge) | economy | quality
mode = "build"                   # build (default, auto tools) | plan | ask
theme = "one-atom-dark"          # any built-in theme id
show_reasoning = true
max_steps = 32                   # 1..=100 tool/response steps per turn
max_retries = 3                  # 0..=8 retries for 429/5xx before output
command_timeout_secs = 120       # 1..=3600 default shell timeout
config_version = 2               # internal schema version (migrations)
context_tokens = 0               # 0 = automatic model window; or 8000..=4000000 override (95% trigger)
max_tool_output = 24000          # 1000..=200000 characters returned to the model
max_tokens = 0                   # 0 = provider default; otherwise 256..=393216
sandbox = "auto"                 # auto | off (Seatbelt on macOS)
mouse = true                     # mouse wheel + click; false restores plain selection
truecolor = "auto"               # auto | on | off (256-colour fallback)
```

Invalid or missing fields fall back safely with a warning; out-of-range numbers
are clamped. Legacy `mode = "auto"` loads as BUILD and `mode = "readonly"` loads
as PLAN. Legacy v0.1 `context_tokens = 96000` (without `config_version = 2`)
migrates to `0` = automatic model window; use `aster config set context_tokens 0`
to return to automatic mode at any time. `profile` defaults to `normal` and
`aster config set profile economy|quality` switches the token profile.
`thinking`/`effort` are the persisted form of `/think`; switching models keeps
them and safely maps unsupported levels to the nearest supported level.
OpenCode free models are selected via `/model` (group **OpenCode Free**) so the
plan switches to pay-as-you-go automatically; if you edit the file manually,
set `opencode_plan = "payg"` and `model = "<free-id>"`. Unknown themes warn and
fall back to `one-atom-dark`. Update one value at a time with `aster config set
<key> <value>`, or edit the file and run `aster doctor`.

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
- **BUILD mode is autonomous but bounded** — no approval prompts, yet every
  command goes through the command policy guard rail, secret environment
  scrubbing, process-group timeout/cancellation, and (on macOS) the Seatbelt
  sandbox. PLAN mode blocks all mutation tools. Optional ASK mode restores
  per-call approvals. Token profiles and thinking strength only change model
  parameters/limits; they never relax mode gates, workspace confinement, the
  command policy, or Seatbelt. Free OpenCode promotions are clearly marked
  with privacy notes (some log or train on requests); selecting one shows a
  warning, and Aster never stores or sends data to a model other than the one
  you selected.
- **Shell sandbox on macOS** — with `sandbox = "auto"`, commands run under
  `/usr/bin/sandbox-exec` with a generated Seatbelt profile: writes only in the
  workspace, temp, and developer download caches; credential stores, keychains,
  browser profiles, shell dotfiles, and Aster's own config/state (including
  `auth.toml`) are unreadable; toolchain configs are not writable.
- **Guard rails** — a command policy refuses privilege escalation, disk
  formatting/partitioning, raw device writes, shutdown/reboot, and SIP/Gatekeeper
  disabling even in BUILD/auto mode. This is accident prevention, not a
  boundary.
- **Secret handling** — environment variables containing key/token/secret/auth
  patterns are stripped from commands; API keys are wrapper-redacted and
  zeroised, redacted from errors, and never sent to shell commands or written to
  sessions.
- **Network** — HTTPS-only (loopback HTTP excepted), no redirects, no embedded
  URL credentials, bounded responses.
- **Terminal safety** — all rendered model/file/tool text (including tab
  titles) passes through escape, control-character, and bidi-override
  sanitisation. Terminal state, including mouse capture, is restored on exit,
  errors, signals, and main-thread panics; worker panics are caught. Mouse
  events only hit server-rendered regions; set `mouse = false` to disable mouse
  reporting.
- **Process hygiene** — commands get their own process group; timeout,
  cancellation, `SIGINT`/`SIGTERM`/`SIGHUP`, and TUI quit all kill the group
  rather than orphaning children.
- **Session safety** — validated ids and parent ids, 32 MiB load cap, structural
  validation, atomic `0600` writes; export paths stay inside the workspace.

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
  execution, shell policy, environment scrubbing, process-group timeouts, the
  real macOS Seatbelt profile, theme palettes and RGB→256 conversion, slash
  command filtering/completion, theme preview/commit/revert, BUILD↔PLAN
  toggling, session tabs and active-turn guards, fork/rename/export, mouse
  click/wheel hit-testing, context helpers, legacy config migration, precise
  context labels, token profiles and effective limits, model-aware thinking
  resolution/validation for official and free models, and OpenCode capability
  parsing (thinking levels, free flags).
- Integration tests against a local mock HTTP/1.1 server covering DeepSeek
  streaming tool calls and reasoning replay, OpenCode headers and billing
  metadata, retries with `Retry-After`, key redaction, incomplete streams,
  truncated tool calls, BUILD executing without approvals, PLAN blocking
  hallucinated mutations, optional ASK denial and per-turn approval, read-only
  tool lists, automatic compaction at the 950k 1M-window trigger and fallback
  trimming when summarisation fails (both continuing the same turn),
  provider prompt-token baselines, token-profile request shaping
  (normal/economy/quality), DeepSeek/OpenCode model-aware reasoning
  parameters, cancellation, CLI JSON/streaming output, CLI `models`/`doctor`
  profile and thinking output, CLI fork and resume, SIGINT child cleanup, and
  `doctor`/`models --refresh`.
- Renderer tests at sizes from 20×8 to 140×40 for welcome, transcript, sidebar,
  busy/scrolled footers, tab bar and overflow navigation, token-profile
  badges (hidden in normal, visible in economy/quality) and always-visible
  think labels, free-model picker rows with thinking strengths, approval
  dialogs, slash-command popup, model/session/theme pickers, masked key input,
  context monitor, and info modals across truecolor, 256-colour, and
  monochrome themes.

A real PTY smoke test with a mock provider verifies welcome and tab-bar
rendering, `/` guidance and filtering, BUILD auto-execution, `/profile`,
`/think`, `/free`, profile badge visibility, thinking strength display, theme
live preview, `Ctrl+J` multi-line input, `Tab` BUILD↔PLAN toggling with
persisted config, accurate `/context`, `/fork`, `/rename`, `/export`,
`/sessions`, `/new`, `/tab`, `/close` and live tabs, SGR mouse wheel/click
handling, cancellation with `Esc`, resume, and `/quit`.

### CI/CD (GitHub Actions)

- **`.github/workflows/ci.yml`** runs on pushes to `main`, pull requests, and
  manual dispatch with read-only permissions, a concurrency group that cancels
  stale runs, Cargo caching, and timeouts:
  - `ubuntu-24.04`: `cargo fmt --all -- --check`, `cargo clippy --locked
    --all-targets -- -D warnings`, and `cargo test --locked --all-targets`.
  - `macos-15` (arm64) and `macos-15-intel` (x86_64): full test suite plus a
    release-build smoke test (`cargo build --locked --release` and
    `aster --version`).
- **`.github/workflows/release.yml`** runs when a `v[X.Y.Z]` tag is pushed:
  1. **Validate** on `ubuntu-24.04`: the tag must equal `v` + `Cargo.toml`
     version, `Cargo.lock` must record the same version, `CHANGELOG.md` must
     contain the matching section, then fmt, clippy, and tests must pass.
  2. **Build** natively on `macos-15-intel` (`x86_64-apple-darwin`, min macOS
     `10.15`) and `macos-15` (`aarch64-apple-darwin`, min macOS `11.0`):
     verifies `aster --version`, architecture via `lipo`, `minos` via
     `otool -l`, packages a single regular `aster` into
     `aster-v<version>-macos-<arch>.tar.gz`, and smoke-tests `install.sh`
     with SHA-256 verification into a temporary directory.
  3. **Publish** (only this job has `contents: write`): downloads both
     archives, asserts exactly the two expected archives and that each
     contains only `aster`, writes sorted `SHA256SUMS`, publishes the GitHub
     Release with generated notes, then verifies the release is not a draft
     and lists exactly both archives plus `SHA256SUMS` via the GitHub API.
- To cut a release locally:

  ```sh
  # 1. Update version in Cargo.toml/Cargo.lock, CHANGELOG.md and README dist names
  sh scripts/build-release.sh        # optional: refresh tracked dist/ mirrors
  git commit -am "vX.Y.Z"
  git tag -a "vX.Y.Z" -m "aster vX.Y.Z"
  git push origin main "vX.Y.Z"      # tag push triggers the Release workflow
  ```

## Project layout

```text
src/
  main.rs        thin binary entry point (SIGPIPE, error formatting)
  cli.rs         clap commands: chat, run, models, sessions (incl. fork), auth, config, doctor
  config.rs      typed config, paths, overrides, token profiles, thinking resolution, legacy migration
  auth.rs        API key wrapper, environment/file resolution, private storage
  provider.rs    provider identities, plans, endpoint normalisation and URL safety
  models.rs      bundled presets (paid + free) with context/reasoning capabilities and live catalogue parsing
  api.rs         Chat Completions client: SSE accumulation, retries, errors
  sse.rs         bounded Server-Sent Events reader
  agent.rs       agent loop, mode gates, tool approvals, compaction, events
  prompt.rs      system prompt and AGENTS.md/ASTER.md loading
  session.rs     session model, forks, Markdown export, private persistence
  tools/
    mod.rs       schemas, argument validation, approval previews, execution
    workspace.rs canonical workspace confinement
    fs.rs        read/write/edit/list/find/search helpers and diffs
    shell.rs     policy guard rail, Seatbelt profile, process-group execution
  markdown.rs    Markdown/plain rendering with display-width wrapping
  theme.rs       11 RGB themes, automatic 256-colour conversion, NO_COLOR
  input.rs       grapheme-aware multi-line input editor
  app.rs         TUI state machine, session tabs, slash palette, token profile/think/free overlays, context monitor, key/mouse handling
  ui.rs          ratatui rendering, tab bar, hit regions for mouse interaction
  tui.rs         terminal lifecycle, signals, event loop
  sanitize.rs    terminal/bidi sanitisation and truncation
tests/
  integration.rs mock HTTP server + end-to-end agent/CLI tests
dist/            prebuilt macOS v0.4.2 archives and SHA256SUMS
scripts/         release build script
```

## Limitations

- **macOS system requirements** — prebuilt archives cover macOS Intel 10.15+ and
  Apple Silicon 11+. Linux builds from source lack an OS-level sandbox; mode
  gates and workspace rules still apply.
- **Unsigned binaries** — release archives are not Apple-notarized; see the
  Gatekeeper note under [Installation](#installation).
- **Not a VM** — BUILD mode edits workspace files and runs commands without
  prompts and can use the network. Seatbelt confines filesystem writes and hides
  credential stores, not network access. Use PLAN or optional ASK for untrusted
  repositories. Seatbelt is deprecated by Apple (though present on 10.15 and
  current macOS); see [SECURITY.md](SECURITY.md).
- **Chat Completions only** — models that only speak OpenAI Responses or
  Anthropic Messages natively go through OpenCode Console's Chat Completions
  translation; DeepSeek uses its OpenAI-compatible Chat Completions API.
- **No image/PDF input, MCP servers, plugins, or sub-agents yet.** The focus is
  a complete, reliable core loop for text-based coding work on older Macs.
- **OpenCode free-tier models** are listed and selectable for visibility, but
  OpenCode documents them as restricted to the official OpenCode client;
  requests from Aster normally receive HTTP 403/429. Promotions are
  limited-time, region-gated, and some log or train on requests.
- **Model catalogues change**; bundled presets and thinking capabilities are a
  snapshot of the public catalogue (2026-12-19). Use `aster models --refresh`
  and `/model <id>` for newer ids; live refresh output includes current
  `think` levels and `free` markers. Custom model ids use the 1M fallback
  context window and pass configured thinking levels through; set an explicit
  `context_tokens` if your gateway model has a smaller window.
- **Token profiles are trade-offs, not guarantees** — economy reduces effort
  and limits (lower quality possible), quality increases them (higher token
  usage); explicit `/think` settings override the profile's automatic thinking
  choice, and provider token counts can vary by tokenizer.
- **Cancellation while waiting for a slow model** takes effect when the next
  stream chunk arrives (or the request ends); commands cancel within one polling
  interval and kill their process group.

## License

MIT — see [LICENSE](LICENSE).
