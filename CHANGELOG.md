# Changelog

All notable changes to Aster are documented in this file.

## [0.4.2] — 2026-12-20

### Added

- **Floating clickable `↓ Jump to latest` button** — while the transcript is
  scrolled away from the bottom, a high-contrast pill is rendered in the
  bottom-right corner of the transcript and recorded as a mouse hit region.
  Clicking it jumps to the newest output (including the currently streaming
  agent output) and resumes auto-follow. The button disappears once at the
  bottom and is not shown in normal follow mode. Keyboard `Ctrl+End` and
  scrolling all the way down do the same.

### Fixed

- **Streaming output no longer drags a scrolled-up viewport down** — the
  transcript scroll state now tracks an absolute top line (`scroll_top`)
  instead of a distance from the bottom. While `follow_bottom` is false, the
  viewport stays pinned to the same content lines as the agent appends new
  output; it only resumes auto-follow when the user scrolls to the bottom
  (wheel/PageDown), presses `Ctrl+End`, or clicks `↓ Jump to latest`.
- **Turn completion no longer yanks the view to the bottom** — finishing,
  cancelling, or erroring an active turn preserves the user's scroll position
  instead of forcing `follow_bottom = true`.
- **Scroll position is preserved per tab** through `OpenTab.scroll_top` /
  `follow_bottom`; terminal resize keeps the anchored top line when scrolled
  up and stays at the bottom while following.
- Footer scrolled hints now point to the clickable button and `Ctrl+End`.

### Changed

- Version bumped to `0.4.2`; release archives in `dist/` rebuilt for
  `x86_64` (macOS 10.15+) and `aarch64` (macOS 11+).

## [0.4.1] — 2026-12-19

### Fixed

- **Linux CI build fix** — `tools::shell::build_command` compiled with an
  unused `profile` parameter on non-macOS Unix targets, which failed
  `cargo clippy -- -D warnings` on Ubuntu CI; it is now gated to macOS where
  Seatbelt is actually used.
- **Rust 1.100 / Clippy compatibility** — updated six test assertions for the
  new `clippy::assert_is_empty` lint (no behavioural change) and removed the
  unused `pulldown-cmark` dependency (and its lockfile entries) flagged by
  Cargo 1.100, so `cargo clippy --locked --all-targets -- -D warnings` passes
  on Linux and macOS with the current stable toolchain.
- **Idle CPU / orphaned process spin after terminal closes** — crossterm 0.29's
  Unix event source ignores EOF/EIO and busy-loops inside `read()` when the
  terminal/PTY disappears (closing a Terminal/iTerm tab or window, SSH drop,
  or a hung-up PTY). Aster previously kept calling `crossterm::event::poll()`
  and never observed `POLLHUP`, leaving orphaned `aster chat` processes at
  ~100% CPU per instance. The TUI now waits with its own `poll(2)` wrapper,
  detects `POLLHUP`/`POLLERR`/`POLLNVAL` before touching crossterm, exits
  cleanly (cancelling/persisting any active turn), and treats EIO/EPIPE during
  draw as a clean hangup. `SIGWINCH` and termination flags are checked every
  iteration without relying on crossterm's blocked event source.
- **Mouse hover flood** — mouse capture now enables only button/wheel press +
  SGR coordinates (`?1000h` + `?1006h`) instead of crossterm's
  `EnableMouseCapture` (which also enabled `?1003h` any-motion tracking and
  `?1002h` drag reporting). Unhandled mouse events (such as button releases) no
  longer mark the UI dirty or trigger redraws.
- **Idle event loop** — the wait timeout is 12 ms while a turn is running or a
  redraw is pending, 80 ms while a toast is visible (so it disappears
  promptly), and 100 ms when fully idle; no frames are rendered while idle.
  Mouse-input batches are capped at 512 events per frame to prevent floods
  from starving rendering or shutdown checks.
- **Toast expiry redraw** — the tick that removes an expired toast now marks
  the frame dirty so the footer actually refreshes.

### Changed

- Version bumped to `0.4.1`; release archives in `dist/` rebuilt for
  `x86_64` (macOS 10.15+) and `aarch64` (macOS 11+).
- Repository metadata now points to `https://github.com/summertools/aster`
  (`Cargo.toml` `repository`, local `origin` remote updated).
- **GitHub Actions CI/CD hardened** (`.github/workflows/ci.yml` and
  `release.yml`): pinned runner labels (`ubuntu-24.04`, `macos-15`,
  `macos-15-intel`), Cargo caching, read-only default permissions with
  write access scoped only to the publish job, `persist-credentials: false`,
  concurrency groups, and per-job timeouts. The release workflow validates the
  tag against `Cargo.toml`/`Cargo.lock`/`CHANGELOG.md`, runs fmt/clippy/tests,
  builds each macOS archive natively, verifies version/architecture/minimum
  macOS (`10.15`/`11.0`), smoke-tests `install.sh` with checksums, publishes
  both archives plus `SHA256SUMS`, and verifies the published release assets
  through the GitHub API. See `README.md` → Development → CI/CD.

## [0.4.0] — 2026-12-19

Token profiles, model-aware thinking controls, and OpenCode free-model reference.

### Added

- **Token profiles (`normal` / `economy` / `quality`)**
  - `normal` (default) preserves the existing behaviour and shows **no profile
    badge**.
  - `economy` saves tokens and accepts lower quality: automatic thinking becomes
    `off` or the lowest supported level, the auto-compaction budget is halved
    (500k / 450k trigger on a 1M window; 90k trigger on a 200k model), tool
    output is capped at 12k characters, and steps are halved (max 16). Shows a
    **`SAVE TOKENS`** badge in the input title.
  - `quality` spends more tokens for higher quality: automatic thinking becomes
    the highest supported level, the full model budget is kept, tool output is
    raised to at least 48k characters, and steps are doubled (up to 100). Shows
    a **`HIGH QUALITY`** badge in the input title.
  - Configure via `/profile [normal|economy|quality]` (aliases `/tokens`,
    `/spend`), `profile` in `config.toml`, `aster config set profile ...`, or
    `--profile` on `chat`/`run`. `/profile` without arguments opens a guide
    with the effective limits.
- **Model-aware thinking strength display and controls**
  - The input title always shows the effective thinking label (`think auto`,
    `think off`, `think low`, `think high`, `think max`, …); `/status`,
    `/context`, `/profile`, `/think`, model-picker rows, and `aster models`
    show configured/effective/supported levels.
  - `/think [auto|off|minimal|low|medium|high|xhigh|max]` (aliases `/thinking`,
    `/effort`) validates against the active model's capabilities and reports
    actionable errors with the supported levels. DeepSeek aliases map
    canonically; OpenCode sends `reasoning_effort` only when supported and
    clamps cross-model settings to the nearest supported level.
  - Added `Effort::Minimal` for OpenCode models that support `minimal`.
- **OpenCode free models listed with thinking strengths**
  - Bundled 2026-12-19 public-catalogue snapshot: 10 free chat models (Big
    Pickle, MiMo-V2.6-Flash Free, DeepSeek V4.1 Flash Free, Iceman Free,
    Nemotron 3.5 Super VL/Lightning Free, Hy4 flash Free, SubQ Savant 1.4
    Free, Muse Ember 1.1 Free, Flint 1.1 Free) plus decision-only Jev 1.13
    Free. Each lists context window, supported thinking levels, and privacy
    notes.
  - `/free` overlay, a new **OpenCode Free** model-picker group, `/model`
    selection that switches to the pay-as-you-go endpoint, `/free` warning
    toasts, and free-model error hints (OpenCode normally restricts free-tier
    chat models to its own client and returns 403/429 to other clients).
  - `aster models` now prints a `think:` column, a free-models section, and
    non-chat free entries; `aster models --refresh` parses live
    `capabilities.reasoning`, `cost` free flags, and tool support, printing
    `think …` and `free` markers.
- **Model capability accuracy**
  - Bundled presets now carry reasoning capabilities and corrected context
    windows from the live catalogue (`qwen3.8-max` 262k, `minimax-m3` 512k,
    `mistral-large-4` 524k, Kimi 1,048,576, free models 200k–4.19M).
  - Automatic compaction keeps 50k headroom on 1M+ budgets and 10% headroom on
    smaller windows (for example 180k trigger on a 200k model).
  - `aster doctor` reports profile, effective thinking, window/budget/trigger,
    and effective limits.

### Changed

- Profile limits apply to actual request shaping: effective `max_steps`,
  `max_tool_output`, context budget/threshold, and resolved thinking request.
  Explicit `/think` settings override profile automatic thinking while the
  other limits still follow the profile.
- OpenCode requests never send unsupported `reasoning_effort` levels; `none`
  is sent only for toggle-capable or `none`-supporting models (and unknown
  custom ids on explicit off). Fixed-reasoning models never receive effort
  fields.
- Version bumped to `0.4.0`; release archives in `dist/` rebuilt for
  `x86_64` (macOS 10.15+) and `aarch64` (macOS 11+).

## [0.3.0] — 2026-12-19

A session, mouse, and context-accuracy release.

### Added

- **Top session tabs** — the tab bar lists every open session with its number,
  sanitised title, and clickable `×` close button, plus `+ New` and `‹`/`›`
  overflow arrows. Each tab keeps its own session, transcript, scroll position,
  and input draft.
  - `/new` and `/fork` now open the result in a new tab; the original
    conversation stays open. `/tab [n|next|prev]` reports or switches tabs,
    `/close` closes the current tab (saved sessions remain on disk), and
    `Ctrl+T`, `Ctrl+N`, `Ctrl+P` open/cycle tabs. Closing the last tab starts a
    fresh empty session.
  - `/resume` and `/sessions` switch to an already-open tab, replace a pristine
    initial tab, or open a new tab otherwise.
  - Tab creation, switching, and closing are blocked while an agent turn is
    running so worker events can never land in the wrong session. Tab titles
    are sanitised before rendering.
- **Mouse support** (`mouse = true` by default; `aster config set mouse false`
  disables reporting and restores plain text selection):
  - Wheel scrolls the transcript (3 lines per tick), info/help overlays,
    approval preview details, the slash palette, and model/session/theme
    pickers (themes keep live preview while scrolling).
  - Click thinking headers to collapse/expand reasoning, tool rows to
    collapse/expand sanitised details, the header mode badge or input title to
    toggle BUILD/PLAN, sidebar section headers to open context/changes/status
    overlays, tabs/`×`/`+ New`/overflow arrows, slash-popup rows to run, picker
    rows (models/sessions apply immediately; themes preview then apply), and
    approval dialog action buttons. Clicking outside an overlay closes it.
  - Hitboxes are rebuilt every frame from the actual rendered layout; terminal
    mouse capture is restored on exit, signals, and panics. In macOS Terminal,
    hold Option while dragging to select text.
- **Accurate 1M context display**
  - Config schema `config_version = 2`; `context_tokens = 0` now means automatic
    mode using the real model context window (1,000,000 tokens for DeepSeek and
    OpenCode presets, and as the fallback for custom ids). Legacy v0.1 configs
    with `context_tokens = 96000` migrate automatically to `0` with a warning;
    other explicit budgets are preserved.
  - Header, sidebar, and `/context` display usage against the real 1M window
    with precise labels (`<0.01%`, `0.21%`, `1.2%`, `50%`, `95%`) instead of
    coarse integer rounding.
  - The session now records a provider-reported baseline (prompt tokens plus the
    assistant reply) and adds estimated tokens for messages appended since that
    reply; the local heuristic is used only before the first reply. Baseline
    measurements reset after compaction, trimming, or forking.
- **Seamless auto-compaction around 950k**
  - Automatic mode triggers at 950k tokens (1M window minus 50k headroom);
    explicit `context_tokens` overrides trigger at 95% of that budget.
  - Compaction summarises older complete turns (transcript cap raised up to
    500,000 characters, summary capped at 12,000 characters) and immediately
    continues the current request in the same turn against the summary plus
    kept recent turns.
  - If usage is still above the threshold after summarising, the turn trims
    deterministically to 60% of the budget before continuing. Failed or empty
    summaries fall back to trimming old tool outputs, oldest complete turns, and
    stale reasoning, resetting the measured baseline so the request can proceed.

### Changed

- Config files include `mouse = true` and `config_version = 2`; new configs
  write `context_tokens = 0` (automatic) instead of `1000000`.
- Footer, help overlay, `/context`, README, README.zh-CN, and SECURITY describe
  tabs, mouse interaction, Option+drag selection, accurate 1M usage, and the
  950k auto-compaction flow.
- Version bumped to `0.3.0`; release archives in `dist/` rebuilt for
  `x86_64` (macOS 10.15+) and `aarch64` (macOS 11+).

### Fixed

- Context meters no longer compare against a stale 96k budget or lose
  provider-reported usage after appending messages; the 1M denominator is used
  consistently for presets and custom models.
- Auto-compaction now resets measurements when trimming removes only stale
  reasoning, and guarantees continuation of the current turn after compaction
  or fallback trimming.

## [0.2.0] — 2026-12-19

A major workflow and experience release.

### Added

- **Slash-command guidance and completion** — typing `/` opens a floating,
  filterable command palette above the input with descriptions and argument
  hints. `↑`/`↓` select, `Tab` completes, `Enter` runs (or fills required
  arguments), and `Esc` dismisses.
- **Build / Plan modes with Tab** — `Tab` toggles **BUILD** (the new default:
  tools are auto-approved without prompts) and **PLAN** (read-only planning).
  Shell commands in BUILD still run under the command guard rail, secret
  scrubbing, process-group control, and the macOS Seatbelt sandbox. The old
  approval-first workflow remains available as optional `ASK` mode.
- **Plan-mode hard enforcement** — mutation tools are not offered to the model
  in PLAN, and hallucinated mutation calls are blocked before execution.
- **Built-in themes** — 11 themes: **One Atom Dark** (default), One Light,
  GitHub Dark, GitHub Light, Catppuccin Mocha, Tokyo Night, Dracula, Nord,
  Gruvbox Dark, Rosé Pine, and Monokai. `/theme` opens a picker with live
  preview; every theme automatically converts to a 256-colour palette for
  classic terminals.
- **Context monitoring for 1M-token models** — DeepSeek presets and the default
  context budget now use 1M tokens. Aster tracks provider-reported prompt
  tokens from the last reply alongside a local heuristic, and shows a live
  context meter in the header and sidebar. `/context` opens a detailed monitor
  with effective usage, provider vs. local source, component breakdown,
  auto-compaction threshold, and the largest messages in the conversation.
- **More session and agent commands**
  - `/fork [title]` — branch the conversation into a new session with a fresh
    id, parent link, and copied plan/changes/summary.
  - `/rename <title>` — rename and persist the current session.
  - `/export [path]` — export the session as Markdown inside the workspace
    (tool outputs safely fenced, reasoning collapsed, paths confined).
  - `/init` — ask Aster to analyse the repository and write `AGENTS.md`.
  - `/new [title]`, `/context`, `/theme [name]`, `/plan`, `/build`.
  - `aster sessions fork <id|latest> [--title TITLE]` in the CLI.
- **Refreshed interface** — new One Atom Dark default palette, mode-coloured
  input frame with mode/description title, header context bar with
  used/budget tokens, redesigned sidebar (PLAN, CHANGES, CONTEXT, USAGE),
  revised welcome screen and footer hints, and a compact theme picker.

### Changed

- Default mode is **BUILD** (auto-approved tools). New configs are written with
  `mode = "build"`. Legacy `mode = "auto"` loads as BUILD and `mode = "readonly"`
  loads as PLAN. `--auto`/`--build` and `--read-only`/`--plan` flags are
  accepted; `--ask` selects the optional approval mode.
- Default `context_tokens` is now `1_000_000` (clamped up to 4M); auto-compaction
  triggers at 75% of the budget.
- Picker and status copy now say "this turn" instead of "this session" for
  per-turn approval reuse.
- Rust version requirement is now 1.89.

## [0.1.0] — 2026-12-19

First release. A calm, secure terminal coding agent that runs as a single
native binary on macOS 10.15 Catalina (Intel) and newer, with no Node.js, Bun,
or Python runtime.

### Highlights

- **Two first-class providers**
  - DeepSeek official API (`https://api.deepseek.com`), default model
    `deepseek-flash`, with `deepseek-v4-pro` preset, thinking-mode controls,
    reasoning-effort mapping, and full `reasoning_content` replay for tool
    calls.
  - OpenCode Console gateway (Go subscription and pay-as-you-go) through its
    OpenAI Chat Completions endpoint, with stable `x-opencode-session` headers,
    honest `User-Agent`, usage/cost/billing metadata, and live model listing.
- **Polished ratatui terminal UI** with streaming Markdown, visible reasoning,
  tool cards, a session sidebar (plan, changes, usage), approval dialogs with
  coloured diffs, model picker with live filtering, session resume picker,
  help/status overlays, and a masked API-key onboarding dialog.
- **Agent tools** — `read_file`, `write_file`, `edit_file`, `list_dir`,
  `find_files`, `search_text`, `run_command`, and `update_plan`; all bounded
  and sanitised.
- **Approval modes** — `ask` (default), `readonly`/planning, and `auto`.
- **Sessions** — resumable JSON sessions stored privately (mode `0600`), with
  titles, plans, change ledgers, usage/cost totals, and session pickers.
- **Context management** — automatic and manual (`/compact`) summarisation of
  older turns, with deterministic trimming fallback.
- **Reliability** — SSE streaming with fragmented tool calls, safe retries
  before output (429/5xx, `Retry-After`), actionable errors, cancellation via
  `Esc`/`Ctrl+C`/signals, process-group cleanup, and secret redaction.
- **Scriptable CLI** — `aster run` with streaming text or `--json`, prompt from
  stdin, `--auto`, `--read-only`, `--resume`, `aster models --refresh`,
  `aster sessions`, `aster auth`, `aster config`, and `aster doctor --online`.
- **Security** — workspace confinement with symlink checks, `.git` protection
  for file tools, macOS Seatbelt sandbox for shell commands (write confinement
  and credential-store hiding), environment secret scrubbing, HTTPS-only
  endpoints, blocked redirects, and terminal-escape sanitisation.
- **macOS Intel Catalina build** — release artifacts target
  `x86_64-apple-darwin` with minimum macOS 10.15, using rustls (no OpenSSL) and
  a 256-colour fallback palette for Terminal.app.
