# Changelog

All notable changes to Aster are documented in this file.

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
