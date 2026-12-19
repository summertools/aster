# Changelog

All notable changes to Aster are documented in this file.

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
