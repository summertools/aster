//! Terminal UI application state and key handling.
//!
//! [`App`] is backend-independent: it owns the session, transcript blocks,
//! overlays, input editor, and the active worker thread. The [`crate::ui`]
//! module renders it and [`crate::tui`] drives the event loop, which keeps the
//! state machine straightforward to test.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

use crate::agent::{
    call_summary, spawn_turn, wait_for_decision, AgentEvent, ApprovalDecision, Approver,
    NoticeLevel, ToolViewStatus, TurnKind, TurnOutcome, TurnRequest,
};
use crate::auth::AuthStore;
use crate::config::{Config, Mode, Paths, TokenProfile};
use crate::input::InputEditor;
use crate::models::{bundled_choices, ModelChoice};
use crate::prompt::{build_system_prompt, estimate_prompt_tokens, load_project_instructions};
use crate::provider::{resolve_endpoint, OpenCodePlan, ProviderKind};
use crate::sanitize::{one_line, short_inline, truncate_chars};
use crate::session::{format_age, session_to_markdown, Session, SessionStore, SessionSummary};
use crate::theme::{self, Theme};
use crate::tools::workspace::Workspace;
use crate::tools::{tool_specs, ApprovalRequest, FileChange, PlanStatus};
use crate::util::atomic_write;

const TOAST_SECONDS: u64 = 4;
const MAX_HISTORY: usize = 100;

/// Status of one tool call as displayed in the transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolStatus {
    Pending,
    Running,
    Ok,
    Error,
    Denied,
    Cancelled,
}

impl ToolStatus {
    pub fn is_finished(self) -> bool {
        !matches!(self, Self::Pending | Self::Running)
    }
}

/// One tool call shown under an assistant message.
#[derive(Clone, Debug)]
pub struct ToolCallView {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub status: ToolStatus,
    pub detail: Option<String>,
    pub duration_ms: u64,
    pub change: Option<FileChange>,
}

/// One assistant message in the transcript.
#[derive(Clone, Debug, Default)]
pub struct AssistantBlock {
    /// Stable key used for reasoning fold state (session id + message index).
    pub key: String,
    pub content: String,
    pub reasoning: String,
    pub tool_calls: Vec<ToolCallView>,
    pub streaming: bool,
}

/// A transcript block. Notice and error blocks are ephemeral UI annotations.
#[derive(Clone, Debug)]
pub enum Block {
    User { text: String },
    Assistant(AssistantBlock),
    Notice { level: NoticeLevel, text: String },
    Error { text: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastLevel {
    Info,
    Warn,
    Error,
}

#[derive(Clone, Debug)]
pub struct Toast {
    pub text: String,
    pub level: ToastLevel,
    pub since: Instant,
}

/// An in-progress turn and its worker channel.
pub struct ActiveTurn {
    pub rx: Receiver<AgentEvent>,
    pub cancel: Arc<AtomicBool>,
    pub started: Instant,
    pub last_activity: Instant,
    pub step: usize,
    pub kind: TurnKind,
    pub cancelling: bool,
    pub worker: Option<std::thread::JoinHandle<()>>,
    pub notices: Vec<(NoticeLevel, String)>,
    pub input_backup: Option<String>,
}

/// A mutating tool call waiting for the user's decision.
pub struct PendingApproval {
    pub request: ApprovalRequest,
    pub responder: mpsc::SyncSender<ApprovalDecision>,
    pub scroll: usize,
}

/// Another open session tab (or the active tab's synced snapshot).
#[derive(Clone, Debug)]
pub struct OpenTab {
    pub session: Session,
    pub blocks: Vec<Block>,
    pub input: InputEditor,
    /// Absolute top line of the transcript when not following the bottom.
    pub scroll_top: usize,
    pub follow_bottom: bool,
}

impl OpenTab {
    fn from_parts(
        session: Session,
        blocks: Vec<Block>,
        input: InputEditor,
        scroll_top: usize,
        follow_bottom: bool,
    ) -> Self {
        Self {
            session,
            blocks,
            input,
            scroll_top,
            follow_bottom,
        }
    }
}

/// A clickable transcript line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TranscriptHit {
    ToggleReasoning(String),
    ToggleTool { key: String, default_open: bool },
}

/// A clickable sidebar section header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarHit {
    Plan,
    Changes,
    Context,
    Usage,
}

/// Screen regions recorded by the renderer for mouse interaction. Rebuilt on
/// every frame so hit testing can never drift from what is on screen.
#[derive(Clone, Debug, Default)]
pub struct HitRegions {
    pub header_mode: Option<Rect>,
    pub input_title: Option<Rect>,
    pub tab_hits: Vec<(Rect, usize)>,
    pub tab_close_hits: Vec<(Rect, usize)>,
    pub tab_new: Option<Rect>,
    pub tab_nav: Vec<(Rect, i8)>,
    pub transcript_hits: Vec<(Rect, TranscriptHit)>,
    /// Floating "Jump to latest" button shown while scrolled away from the
    /// bottom of the transcript.
    pub jump_bottom: Option<Rect>,
    pub sidebar_hits: Vec<(Rect, SidebarHit)>,
    pub popup_rows: Vec<(Rect, usize)>,
    pub popup_rect: Option<Rect>,
    pub overlay_rows: Vec<(Rect, usize)>,
    pub overlay_rect: Option<Rect>,
    pub approval_buttons: Vec<(Rect, ApprovalDecision)>,
}

fn rect_contains(rect: Rect, column: u16, row: u16) -> bool {
    column >= rect.x
        && column < rect.x.saturating_add(rect.width)
        && row >= rect.y
        && row < rect.y.saturating_add(rect.height)
}

/// Modal overlays.
pub enum Overlay {
    Help,
    Models {
        choices: Vec<ModelChoice>,
        selected: usize,
        filter: String,
    },
    Sessions {
        sessions: Vec<SessionSummary>,
        selected: usize,
    },
    Info {
        title: String,
        body: String,
        scroll: usize,
    },
    KeyInput {
        provider: ProviderKind,
        value: String,
        error: Option<String>,
    },
    Themes {
        selected: usize,
        original: String,
    },
}

/// One entry in the slash-command palette.
#[derive(Clone, Copy, Debug)]
pub struct SlashCommandSpec {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub args: &'static str,
    pub description: &'static str,
    /// The command cannot run without arguments; Enter/Tab fill `/name `.
    pub needs_arg: bool,
    /// The command accepts optional arguments; Tab adds a trailing space.
    pub takes_args: bool,
}

/// Slash commands shown in the input guidance popup.
pub const SLASH_COMMANDS: &[SlashCommandSpec] = &[
    SlashCommandSpec {
        name: "help",
        aliases: &["?"],
        args: "",
        description: "Show keys, commands, and modes",
        needs_arg: false,
        takes_args: false,
    },
    SlashCommandSpec {
        name: "model",
        aliases: &["models"],
        args: "[id]",
        description: "Pick a model or set an id directly",
        needs_arg: false,
        takes_args: true,
    },
    SlashCommandSpec {
        name: "theme",
        aliases: &[],
        args: "[name]",
        description: "Preview and switch built-in colour themes",
        needs_arg: false,
        takes_args: true,
    },
    SlashCommandSpec {
        name: "mode",
        aliases: &[],
        args: "[build|plan|ask]",
        description: "Show or set the mode (Tab toggles Build/Plan)",
        needs_arg: false,
        takes_args: true,
    },
    SlashCommandSpec {
        name: "context",
        aliases: &[],
        args: "",
        description:
            "Monitor context usage, breakdown, auto-compaction threshold, and largest messages",
        needs_arg: false,
        takes_args: false,
    },
    SlashCommandSpec {
        name: "compact",
        aliases: &[],
        args: "",
        description: "Summarise earlier turns to free context",
        needs_arg: false,
        takes_args: false,
    },
    SlashCommandSpec {
        name: "new",
        aliases: &["clear"],
        args: "[title]",
        description: "Start a fresh session in a new tab",
        needs_arg: false,
        takes_args: true,
    },
    SlashCommandSpec {
        name: "fork",
        aliases: &[],
        args: "[title]",
        description: "Open a forked copy of this conversation in a new tab",
        needs_arg: false,
        takes_args: true,
    },
    SlashCommandSpec {
        name: "tab",
        aliases: &["tabs"],
        args: "[n|next|prev]",
        description: "Show or switch the top session tabs",
        needs_arg: false,
        takes_args: true,
    },
    SlashCommandSpec {
        name: "close",
        aliases: &[],
        args: "",
        description: "Close the current tab (saved sessions stay on disk)",
        needs_arg: false,
        takes_args: false,
    },
    SlashCommandSpec {
        name: "free",
        aliases: &[],
        args: "",
        description: "List OpenCode free models and their supported thinking strengths",
        needs_arg: false,
        takes_args: false,
    },
    SlashCommandSpec {
        name: "sessions",
        aliases: &[],
        args: "",
        description: "Open the session resume picker",
        needs_arg: false,
        takes_args: false,
    },
    SlashCommandSpec {
        name: "resume",
        aliases: &[],
        args: "<id|latest>",
        description: "Resume a saved session directly",
        needs_arg: true,
        takes_args: true,
    },
    SlashCommandSpec {
        name: "status",
        aliases: &[],
        args: "",
        description: "Provider, model, mode, usage, plan, and changes",
        needs_arg: false,
        takes_args: false,
    },
    SlashCommandSpec {
        name: "diff",
        aliases: &[],
        args: "",
        description: "List files changed in this session",
        needs_arg: false,
        takes_args: false,
    },
    SlashCommandSpec {
        name: "export",
        aliases: &[],
        args: "[path]",
        description: "Export this session as Markdown inside the workspace",
        needs_arg: false,
        takes_args: true,
    },
    SlashCommandSpec {
        name: "rename",
        aliases: &[],
        args: "<title>",
        description: "Rename the current session",
        needs_arg: true,
        takes_args: true,
    },
    SlashCommandSpec {
        name: "init",
        aliases: &[],
        args: "",
        description: "Ask Aster to analyse the repo and write AGENTS.md",
        needs_arg: false,
        takes_args: false,
    },
    SlashCommandSpec {
        name: "retry",
        aliases: &[],
        args: "",
        description: "Retry the last request or continue after a failure",
        needs_arg: false,
        takes_args: false,
    },
    SlashCommandSpec {
        name: "reasoning",
        aliases: &[],
        args: "",
        description: "Show or hide model reasoning",
        needs_arg: false,
        takes_args: false,
    },
    SlashCommandSpec {
        name: "plan",
        aliases: &[],
        args: "",
        description: "Switch to PLAN (read-only)",
        needs_arg: false,
        takes_args: false,
    },
    SlashCommandSpec {
        name: "build",
        aliases: &[],
        args: "",
        description: "Switch to BUILD (tools auto-approved, sandboxed)",
        needs_arg: false,
        takes_args: false,
    },
    SlashCommandSpec {
        name: "provider",
        aliases: &[],
        args: "[deepseek|opencode] [go|payg]",
        description: "Switch provider or OpenCode plan",
        needs_arg: false,
        takes_args: true,
    },
    SlashCommandSpec {
        name: "profile",
        aliases: &["tokens", "spend"],
        args: "[normal|economy|quality]",
        description:
            "Token profile: normal (default) | economy (save tokens) | quality (more tokens)",
        needs_arg: false,
        takes_args: true,
    },
    SlashCommandSpec {
        name: "think",
        aliases: &["thinking", "effort"],
        args: "[level]",
        description: "Show or set the thinking strength supported by the current model",
        needs_arg: false,
        takes_args: true,
    },
    SlashCommandSpec {
        name: "connect",
        aliases: &["auth", "login"],
        args: "",
        description: "Enter and store an API key (masked, mode 0600)",
        needs_arg: false,
        takes_args: false,
    },
    SlashCommandSpec {
        name: "quit",
        aliases: &["exit", "q"],
        args: "",
        description: "Exit Aster",
        needs_arg: false,
        takes_args: false,
    },
];

/// Input guidance state while the user is typing a slash command.
#[derive(Clone, Debug)]
pub struct SlashPopup {
    pub matches: Vec<&'static SlashCommandSpec>,
    pub selected: usize,
}

/// Prompt used by `/init` to generate project instructions.
pub const INIT_PROMPT: &str = "Analyse this repository and create (or update) AGENTS.md at the workspace root with concise, high-value guidance for future coding agents: build, test, and lint commands; project structure; coding conventions; and pitfalls. Read the key files first and never invent commands that do not exist. Keep it under 80 lines.";

/// Application state for the terminal UI.
pub struct App {
    pub config: Config,
    pub paths: Paths,
    pub workspace: PathBuf,
    pub workspace_label: String,
    pub session: Session,
    pub blocks: Vec<Block>,
    pub input: InputEditor,
    pub theme: Theme,
    pub sidebar_enabled: bool,
    /// Absolute top line of the transcript when `follow_bottom` is false.
    /// Unlike a distance-from-bottom counter this stays anchored to the same
    /// content while the agent appends new output below the viewport.
    pub scroll_top: usize,
    pub follow_bottom: bool,
    pub chat_view_height: usize,
    /// Total transcript height measured by the last render.
    pub chat_total_lines: usize,
    pub overlay: Option<Overlay>,
    pub pending_approval: Option<PendingApproval>,
    pub active: Option<ActiveTurn>,
    pub toast: Option<Toast>,
    pub input_history: Vec<String>,
    pub history_index: Option<usize>,
    pub should_quit: bool,
    pub spinner_tick: usize,
    /// Effective context usage: max(local heuristic, last provider-reported prompt tokens).
    pub context_estimate: usize,
    /// Local heuristic estimate for the next request (system + tools + messages).
    pub context_local_estimate: usize,
    pub pending_submit: Option<String>,
    pub command_selection: usize,
    pub command_dismissed: bool,
    /// Open session tabs. `tabs[active_tab]` is kept in sync whenever the
    /// active tab is switched, closed, or a turn finishes.
    pub tabs: Vec<OpenTab>,
    pub active_tab: usize,
    /// Reasoning blocks collapsed by click, keyed by AssistantBlock.key.
    pub collapsed_reasoning: HashSet<String>,
    /// Per-tool detail overrides, keyed by "<session id>:<tool call id>".
    pub tool_detail_overrides: HashMap<String, bool>,
    /// Mouse hit regions from the most recent rendered frame.
    pub hit_regions: HitRegions,
}

impl App {
    /// Create the app from resolved configuration and an optional session to
    /// resume. If no session is supplied, a fresh one is created.
    pub fn new(
        mut config: Config,
        paths: Paths,
        workspace: PathBuf,
        session: Option<Session>,
    ) -> Self {
        let theme = Theme::for_config(config.truecolor, &config.theme);
        let workspace_label = one_line(&compact_workspace_label(&workspace));
        let (session, blocks) = if let Some(session) = session {
            config.provider = session.provider;
            config.opencode_plan = session.opencode_plan;
            config.model = session.model.clone();
            let blocks = initial_blocks_for(&session);
            (session, blocks)
        } else {
            let session = Session::new(
                &workspace,
                config.provider,
                config.opencode_plan,
                &config.model,
            );
            (session, Vec::new())
        };
        let tab = OpenTab::from_parts(session.clone(), blocks.clone(), InputEditor::new(), 0, true);
        let mut app = Self {
            session,
            config,
            paths,
            workspace,
            workspace_label,
            blocks,
            input: InputEditor::new(),
            theme,
            sidebar_enabled: true,
            scroll_top: 0,
            follow_bottom: true,
            chat_view_height: 20,
            chat_total_lines: 0,
            overlay: None,
            pending_approval: None,
            active: None,
            toast: None,
            input_history: Vec::new(),
            history_index: None,
            should_quit: false,
            spinner_tick: 0,
            context_estimate: 0,
            context_local_estimate: 0,
            pending_submit: None,
            command_selection: 0,
            command_dismissed: false,
            tabs: vec![tab],
            active_tab: 0,
            collapsed_reasoning: HashSet::new(),
            tool_detail_overrides: HashMap::new(),
            hit_regions: HitRegions::default(),
        };
        app.update_context_estimate();
        app
    }

    pub fn is_busy(&self) -> bool {
        self.active.is_some()
    }

    /// Context usage percentage (not clamped; can exceed 100 just before auto-compaction).
    pub fn context_window(&self) -> usize {
        self.config.context_window()
    }

    pub fn context_budget(&self) -> usize {
        self.config.context_budget()
    }

    /// Integer percentage of the real model context window.
    pub fn context_percent(&self) -> usize {
        let window = self.context_window().max(1);
        (self.context_estimate.saturating_mul(100) / window).min(999)
    }

    /// Percentage of the model context window in basis points (0.01% units),
    /// clamped to 0..=10000 for meters and bars.
    pub fn context_permille(&self) -> usize {
        let window = self.context_window().max(1);
        (self.context_estimate.saturating_mul(1000) / window).min(1000)
    }

    /// Human-friendly percentage with enough precision for large 1M contexts.
    pub fn context_percent_label(&self) -> String {
        format_context_percent(self.context_estimate, self.context_window())
    }

    /// Percentage of the auto-compaction budget (used for warning colors).
    pub fn context_budget_percent(&self) -> usize {
        let budget = self.context_budget().max(1);
        (self.context_estimate.saturating_mul(100) / budget).min(999)
    }

    /// Local heuristic estimate for the next request: messages, summary, plan,
    /// system prompt (including AGENTS.md), and tool schemas.
    pub fn local_context_estimate(&self) -> usize {
        let (system_tokens, tools_tokens) = if let Ok(workspace) = Workspace::new(&self.workspace) {
            let instructions = load_project_instructions(&workspace);
            let system = build_system_prompt(&workspace, self.config.mode, instructions.as_ref());
            let tools = tool_specs(self.config.mode);
            let tools_tokens =
                serde_json::to_string(&tools).map_or(0, |text| text.chars().count().div_ceil(4));
            (estimate_prompt_tokens(&system), tools_tokens)
        } else {
            (1_200, 1_500)
        };
        let messages = self.session.estimated_tokens();
        system_tokens
            .saturating_add(tools_tokens)
            .saturating_add(messages)
            .saturating_add(32)
    }

    pub fn update_context_estimate(&mut self) {
        let local = self.local_context_estimate();
        self.context_local_estimate = local;
        self.context_estimate = self.session.effective_context_tokens(local);
    }

    pub fn reset_command_popup(&mut self) {
        self.command_selection = 0;
        self.command_dismissed = false;
    }

    /// Active slash-command guidance, if the input is a slash token.
    pub fn slash_popup(&self) -> Option<SlashPopup> {
        if self.command_dismissed
            || self.overlay.is_some()
            || self.pending_approval.is_some()
            || self.active.is_some()
        {
            return None;
        }
        let text = self.input.text();
        if !text.starts_with('/') || text.chars().any(char::is_whitespace) {
            return None;
        }
        let query = text[1..].to_ascii_lowercase();
        let matches: Vec<&'static SlashCommandSpec> = SLASH_COMMANDS
            .iter()
            .filter(|spec| {
                spec.name.starts_with(&query)
                    || spec.aliases.iter().any(|alias| alias.starts_with(&query))
            })
            .collect();
        if matches.is_empty() {
            return None;
        }
        let selected = self.command_selection.min(matches.len() - 1);
        Some(SlashPopup { matches, selected })
    }

    fn accept_slash_popup(&mut self, popup: &SlashPopup, execute: bool) {
        let Some(spec) = popup.matches.get(popup.selected).copied() else {
            return;
        };
        self.reset_command_popup();
        self.history_index = None;
        if spec.needs_arg {
            self.input.set_text(&format!("/{} ", spec.name));
            return;
        }
        if !execute {
            // Tab completes the command without running it.
            if spec.takes_args {
                self.input.set_text(&format!("/{} ", spec.name));
            } else {
                self.input.set_text(&format!("/{}", spec.name));
                self.command_dismissed = true;
            }
            return;
        }
        let command = format!("/{}", spec.name);
        self.input.clear();
        self.push_history(&command);
        self.handle_slash(&command);
    }

    pub fn toast(&mut self, level: ToastLevel, text: impl Into<String>) {
        self.toast = Some(Toast {
            text: short_inline(&text.into(), 200),
            level,
            since: Instant::now(),
        });
    }

    pub fn on_tick(&mut self) {
        self.spinner_tick = self.spinner_tick.wrapping_add(1);
        if let Some(toast) = &self.toast {
            if toast.since.elapsed() >= Duration::from_secs(TOAST_SECONDS) {
                self.toast = None;
            }
        }
    }

    fn push_history(&mut self, text: &str) {
        if self.input_history.last().map(String::as_str) != Some(text) {
            self.input_history.push(text.to_owned());
            if self.input_history.len() > MAX_HISTORY {
                self.input_history.remove(0);
            }
        }
        self.history_index = None;
    }

    fn history_previous(&mut self) {
        if self.input_history.is_empty() {
            return;
        }
        let next = match self.history_index {
            None => Some(self.input_history.len() - 1),
            Some(0) => Some(0),
            Some(index) => Some(index - 1),
        };
        self.history_index = next;
        if let Some(index) = next {
            self.input.set_text(&self.input_history[index]);
        }
    }

    fn history_next(&mut self) {
        let Some(index) = self.history_index else {
            return;
        };
        if index + 1 < self.input_history.len() {
            let next = index + 1;
            self.history_index = Some(next);
            self.input.set_text(&self.input_history[next]);
        } else {
            self.history_index = None;
            self.input.clear();
        }
    }

    /// Scroll up into history. The first wheel-up while following the bottom
    /// anchors the viewport to the currently visible content (not to a fixed
    /// distance from the bottom), so later agent output does not push it down.
    pub fn scroll_up(&mut self, lines: usize) {
        if lines == 0 {
            return;
        }
        let max_top = self
            .chat_total_lines
            .saturating_sub(self.chat_view_height.max(1));
        if self.follow_bottom {
            self.follow_bottom = false;
            self.scroll_top = max_top.saturating_sub(lines);
        } else {
            self.scroll_top = self.scroll_top.saturating_sub(lines);
        }
    }

    /// Scroll down toward the latest output. Only reaching the bottom resumes
    /// auto-follow; while scrolling up, new output keeps the viewport pinned
    /// to the same lines until the user explicitly returns to the bottom.
    pub fn scroll_down(&mut self, lines: usize) {
        if self.follow_bottom {
            return;
        }
        let max_top = self
            .chat_total_lines
            .saturating_sub(self.chat_view_height.max(1));
        self.scroll_top = self.scroll_top.saturating_add(lines).min(max_top);
        if self.scroll_top >= max_top {
            self.follow_bottom = true;
        }
    }

    /// Jump back to the latest output and resume following the live agent
    /// stream (clickable "Jump to latest" button, `Ctrl+End`, or click).
    pub fn jump_to_bottom(&mut self) {
        self.follow_bottom = true;
        self.scroll_top = self
            .chat_total_lines
            .saturating_sub(self.chat_view_height.max(1));
    }

    /// Jump to the oldest visible content and stop following new output.
    pub fn jump_to_top(&mut self) {
        self.follow_bottom = false;
        self.scroll_top = 0;
    }

    // -----------------------------------------------------------------------
    // Turn lifecycle
    // -----------------------------------------------------------------------

    fn spawn_worker(
        &mut self,
        kind: TurnKind,
        input: Option<String>,
        input_backup: Option<String>,
    ) {
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let tx_approver = tx.clone();
        let cancel_approver = Arc::clone(&cancel);
        let approver: Approver = Arc::new(move |request| {
            let (responder, responses) = mpsc::sync_channel(1);
            if tx_approver
                .send(AgentEvent::ApprovalRequest { request, responder })
                .is_err()
            {
                return ApprovalDecision::Deny;
            }
            wait_for_decision(&responses, &cancel_approver)
        });
        self.session.provider = self.config.provider;
        self.session.opencode_plan = self.config.opencode_plan;
        self.session.model = self.config.model.clone();
        let request = TurnRequest {
            config: self.config.clone(),
            paths: self.paths.clone(),
            workspace: self.workspace.clone(),
            session: self.session.clone(),
            kind,
            input,
        };
        let handle = spawn_turn(request, tx, Arc::clone(&cancel), approver);
        let now = Instant::now();
        self.active = Some(ActiveTurn {
            rx,
            cancel,
            started: now,
            last_activity: now,
            step: 0,
            cancelling: false,
            kind,
            worker: Some(handle),
            notices: Vec::new(),
            input_backup,
        });
    }

    /// Submit the current input: run a slash command or start a chat turn.
    pub fn start_turn(&mut self) {
        if self.overlay.is_some() || self.pending_approval.is_some() {
            return;
        }
        if self.active.is_some() {
            self.toast(
                ToastLevel::Warn,
                "Agent is running — press Esc to cancel first.",
            );
            return;
        }
        let raw = self.input.text().to_owned();
        let trimmed = raw.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        if trimmed.starts_with('/') && !trimmed.contains('\n') {
            self.input.clear();
            self.reset_command_popup();
            self.push_history(&trimmed);
            self.handle_slash(&trimmed);
            return;
        }
        let key_status = AuthStore::new(&self.paths.auth_file).resolve(self.config.provider);
        if !key_status.is_present() {
            self.pending_submit = Some(raw);
            self.overlay = Some(Overlay::KeyInput {
                provider: self.config.provider,
                value: String::new(),
                error: key_status.problem,
            });
            self.toast(
                ToastLevel::Warn,
                format!(
                    "No API key for {} — paste one to continue.",
                    self.config.provider
                ),
            );
            return;
        }
        self.push_history(&trimmed);
        self.input.clear();
        self.reset_command_popup();
        self.launch_chat(trimmed);
    }

    fn launch_chat(&mut self, text: String) {
        self.blocks.push(Block::User { text: text.clone() });
        self.follow_bottom = true;
        self.scroll_top = 0;
        let backup = text.clone();
        self.spawn_worker(TurnKind::Chat, Some(text), Some(backup));
    }

    fn start_compact(&mut self) {
        if self.active.is_some() {
            self.toast(
                ToastLevel::Warn,
                "Agent is running — wait or press Esc to cancel.",
            );
            return;
        }
        if self.pending_approval.is_some() {
            return;
        }
        let key_status = AuthStore::new(&self.paths.auth_file).resolve(self.config.provider);
        if !key_status.is_present() {
            self.pending_submit = None;
            self.overlay = Some(Overlay::KeyInput {
                provider: self.config.provider,
                value: String::new(),
                error: key_status.problem,
            });
            self.toast(
                ToastLevel::Warn,
                "An API key is needed to summarise the conversation.",
            );
            return;
        }
        if self.session.messages.len() < 3 {
            self.toast(ToastLevel::Info, "Nothing to compact yet.");
            return;
        }
        self.spawn_worker(TurnKind::Compact, None, None);
    }

    // -----------------------------------------------------------------------
    // Session tabs
    // -----------------------------------------------------------------------

    /// Copy the active in-memory state into its tab slot.
    pub fn sync_active_to_tabs(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.session = self.session.clone();
            tab.blocks = self.blocks.clone();
            tab.input = self.input.clone();
            tab.scroll_top = self.scroll_top;
            tab.follow_bottom = self.follow_bottom;
        }
    }

    /// Load `tabs[active_tab]` into the active fields.
    fn load_active_tab(&mut self) {
        if let Some(tab) = self.tabs.get(self.active_tab) {
            self.session = tab.session.clone();
            self.blocks = tab.blocks.clone();
            self.input = tab.input.clone();
            self.scroll_top = tab.scroll_top;
            self.follow_bottom = tab.follow_bottom;
            self.chat_total_lines = 0;
            self.config.provider = self.session.provider;
            self.config.opencode_plan = self.session.opencode_plan;
            self.config.model = self.session.model.clone();
        }
        self.history_index = None;
        self.overlay = None;
        self.pending_approval = None;
        self.reset_command_popup();
        self.update_context_estimate();
    }

    /// Title shown on a tab: the live active title for the current tab, and the
    /// snapshot title for background tabs.
    pub fn tab_title(&self, index: usize) -> Option<&str> {
        if index == self.active_tab {
            self.session.title.as_deref()
        } else {
            self.tabs
                .get(index)
                .and_then(|tab| tab.session.title.as_deref())
        }
    }

    pub fn display_tab_title(&self, index: usize) -> String {
        self.tab_title(index)
            .map(one_line)
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| "New session".to_owned())
    }

    fn is_pristine_tab(&self) -> bool {
        self.session.messages.is_empty() && self.session.title.is_none()
    }

    /// Open a session in a new tab and make it active. Returns false (and
    /// warns) while a turn is running in the current tab.
    fn open_tab(&mut self, session: Session, persist_config: bool) -> bool {
        if self.active.is_some() {
            self.toast(
                ToastLevel::Warn,
                "Agent is running — wait or press Esc before opening another tab.",
            );
            return false;
        }
        self.sync_active_to_tabs();
        let blocks = initial_blocks_for(&session);
        self.tabs.push(OpenTab::from_parts(
            session,
            blocks,
            InputEditor::new(),
            0,
            true,
        ));
        self.active_tab = self.tabs.len() - 1;
        self.load_active_tab();
        if persist_config {
            self.persist_config();
        }
        true
    }

    /// Replace the current tab's session in place (used when resuming into a
    /// pristine empty tab).
    fn replace_active_session(&mut self, session: Session, save_config: bool) {
        self.config.provider = session.provider;
        self.config.opencode_plan = session.opencode_plan;
        self.config.model = session.model.clone();
        self.blocks = initial_blocks_for(&session);
        self.session = session;
        self.input = InputEditor::new();
        self.follow_bottom = true;
        self.scroll_top = 0;
        self.overlay = None;
        self.pending_approval = None;
        self.history_index = None;
        self.reset_command_popup();
        self.update_context_estimate();
        self.sync_active_to_tabs();
        if save_config {
            self.persist_config();
        }
    }

    /// Create a new session in a new tab and switch to it.
    pub fn new_tab(&mut self, title: Option<&str>) {
        if self.active.is_some() {
            self.toast(
                ToastLevel::Warn,
                "Agent is running — wait or press Esc before opening a new tab.",
            );
            return;
        }
        let mut session = Session::new(
            &self.workspace,
            self.config.provider,
            self.config.opencode_plan,
            &self.config.model,
        );
        if let Some(title) = title.map(one_line).filter(|text| !text.is_empty()) {
            session.title = Some(truncate_chars(&title, 72));
        }
        if self.open_tab(session, false) {
            match self.session.title.as_deref() {
                Some(title) => self.toast(
                    ToastLevel::Info,
                    format!("New tab {} · {title}", self.active_tab + 1),
                ),
                None => self.toast(
                    ToastLevel::Info,
                    format!("New session in tab {}", self.active_tab + 1),
                ),
            }
        }
    }

    /// Switch to an open tab by index. Blocked while a turn is running so
    /// worker events can never land in the wrong session.
    pub fn switch_tab(&mut self, index: usize) {
        if index >= self.tabs.len() || index == self.active_tab {
            return;
        }
        if self.active.is_some() {
            self.toast(
                ToastLevel::Warn,
                "Agent is running in this tab — wait or press Esc before switching tabs.",
            );
            return;
        }
        self.sync_active_to_tabs();
        self.active_tab = index;
        self.load_active_tab();
        self.persist_config();
        self.toast(
            ToastLevel::Info,
            format!(
                "Tab {} · {}",
                index + 1,
                truncate_chars(&self.display_tab_title(index), 48)
            ),
        );
    }

    pub fn switch_relative(&mut self, delta: i8) {
        if self.tabs.len() < 2 {
            return;
        }
        let len = self.tabs.len() as i32;
        let next = (self.active_tab as i32 + i32::from(delta)).rem_euclid(len) as usize;
        self.switch_tab(next);
    }

    /// Close a tab. Saved sessions remain on disk and can be resumed later. If
    /// the last tab is closed, a fresh empty session takes its place.
    pub fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        if self.active.is_some() {
            self.toast(
                ToastLevel::Warn,
                "Agent is running in this tab — wait or press Esc before closing tabs.",
            );
            return;
        }
        if self.tabs.len() <= 1 {
            let session = Session::new(
                &self.workspace,
                self.config.provider,
                self.config.opencode_plan,
                &self.config.model,
            );
            self.active_tab = 0;
            self.session = session;
            self.blocks.clear();
            self.input = InputEditor::new();
            self.follow_bottom = true;
            self.scroll_top = 0;
            self.overlay = None;
            self.pending_approval = None;
            self.history_index = None;
            self.reset_command_popup();
            self.update_context_estimate();
            self.tabs = vec![OpenTab::from_parts(
                self.session.clone(),
                self.blocks.clone(),
                self.input.clone(),
                0,
                true,
            )];
            self.toast(ToastLevel::Info, "Closed tab · started a fresh session.");
            return;
        }
        self.sync_active_to_tabs();
        let closing_active = index == self.active_tab;
        self.tabs.remove(index);
        if closing_active {
            if self.active_tab >= self.tabs.len() {
                self.active_tab = self.tabs.len() - 1;
            }
            self.load_active_tab();
            self.persist_config();
        } else if index < self.active_tab {
            self.active_tab -= 1;
        }
        self.reset_command_popup();
        self.toast(
            ToastLevel::Info,
            format!(
                "Closed tab · now on tab {} · {}",
                self.active_tab + 1,
                truncate_chars(&self.display_tab_title(self.active_tab), 40)
            ),
        );
    }

    fn handle_tab_command(&mut self, argument: &str) {
        let arg = argument.trim().to_ascii_lowercase();
        if arg.is_empty() {
            self.toast(
                ToastLevel::Info,
                format!(
                    "Tab {} of {} — use /tab <n>, /tab next, /tab prev, or click a tab.",
                    self.active_tab + 1,
                    self.tabs.len()
                ),
            );
        } else if arg == "next" || arg == "n" {
            self.switch_relative(1);
        } else if arg == "prev" || arg == "previous" || arg == "p" {
            self.switch_relative(-1);
        } else if let Ok(number) = arg.parse::<usize>() {
            if number >= 1 && number <= self.tabs.len() {
                self.switch_tab(number - 1);
            } else {
                self.toast(
                    ToastLevel::Warn,
                    format!("No tab {number}; open tabs: 1..{}", self.tabs.len()),
                );
            }
        } else {
            self.toast(ToastLevel::Warn, "Usage: /tab <n|next|prev>");
        }
    }

    /// Branch the current conversation into a new saved session and open it in
    /// a new tab (the original conversation stays open in its tab).
    fn fork_session(&mut self, title: Option<&str>) {
        if self.active.is_some() {
            self.toast(
                ToastLevel::Warn,
                "Agent is running — wait or press Esc to cancel.",
            );
            return;
        }
        if self.session.messages.is_empty() {
            self.toast(
                ToastLevel::Warn,
                "Nothing to fork yet — send a message first.",
            );
            return;
        }
        let mut fork = self.session.fork(&self.workspace, title);
        let store = SessionStore::new(&self.paths.sessions_dir);
        match store.save(&mut fork) {
            Ok(()) => {
                let id = fork.id.clone();
                if self.open_tab(fork, false) {
                    self.toast(
                        ToastLevel::Info,
                        format!("Forked into {id} · tab {}", self.active_tab + 1),
                    );
                }
            }
            Err(error) => self.toast(
                ToastLevel::Error,
                format!("Could not fork session: {error}"),
            ),
        }
    }

    fn rename_session(&mut self, title: &str) {
        let clean = truncate_chars(&one_line(title), 72);
        if clean.is_empty() {
            self.toast(ToastLevel::Warn, "Usage: /rename <new title>");
            return;
        }
        self.session.title = Some(clean.clone());
        self.session.touch();
        let store = SessionStore::new(&self.paths.sessions_dir);
        match store.save(&mut self.session) {
            Ok(()) => {
                self.sync_active_to_tabs();
                self.toast(ToastLevel::Info, format!("Renamed session to: {clean}"));
            }
            Err(error) => self.toast(
                ToastLevel::Error,
                format!("Could not rename session: {error}"),
            ),
        }
    }

    fn export_session(&mut self, raw_path: &str) {
        if self.session.messages.is_empty() {
            self.toast(ToastLevel::Warn, "Nothing to export yet.");
            return;
        }
        let workspace = match Workspace::new(&self.workspace) {
            Ok(workspace) => workspace,
            Err(error) => {
                self.toast(ToastLevel::Error, error);
                return;
            }
        };
        let short_id: String = self
            .session
            .id
            .trim_start_matches("ses_")
            .chars()
            .take(8)
            .collect();
        let raw = raw_path.trim();
        let requested = if raw.is_empty() {
            format!("aster-session-{short_id}.md")
        } else {
            raw.to_owned()
        };
        let target = match workspace.resolve_for_write(&requested) {
            Ok(target) => target,
            Err(error) => {
                self.toast(ToastLevel::Error, format!("Export refused: {error}"));
                return;
            }
        };
        let markdown = session_to_markdown(&self.session);
        match atomic_write(&target, markdown.as_bytes(), 0o644) {
            Ok(()) => {
                let rel = workspace.relative_display(&target);
                self.toast(ToastLevel::Info, format!("Exported session to {rel}"));
            }
            Err(error) => self.toast(ToastLevel::Error, format!("Export failed: {error}")),
        }
    }

    /// Toggle BUILD <-> PLAN (Tab). If the optional ASK mode is active, the
    /// first Tab moves to PLAN and the next to BUILD.
    pub fn toggle_mode(&mut self) {
        if self.active.is_some() {
            self.toast(
                ToastLevel::Warn,
                "Can't switch mode while Aster is running — press Esc to cancel first.",
            );
            return;
        }
        let next = if self.config.mode == Mode::Plan {
            Mode::Build
        } else {
            Mode::Plan
        };
        self.set_mode(next);
    }

    pub fn set_mode(&mut self, mode: Mode) {
        if self.config.mode == mode {
            self.toast(
                ToastLevel::Info,
                format!("Mode: {} — {}", mode.label(), mode.description()),
            );
            return;
        }
        self.config.mode = mode;
        self.persist_config();
        self.update_context_estimate();
        self.toast(
            ToastLevel::Info,
            format!("Mode: {} — {}", mode.label(), mode.description()),
        );
    }

    fn set_theme(&mut self, query: &str) {
        match theme::canonical_theme_id(query) {
            Some(id) => {
                self.config.theme = id.to_owned();
                self.theme = Theme::for_config(self.config.truecolor, id);
                self.persist_config();
                self.update_context_estimate();
                self.toast(
                    ToastLevel::Info,
                    format!("Theme: {}", self.theme.display_name),
                );
            }
            None => {
                let names: Vec<&str> = theme::THEMES.iter().map(|spec| spec.name).collect();
                self.toast(
                    ToastLevel::Error,
                    format!("Unknown theme '{query}'. Try: {}", names.join(", ")),
                );
            }
        }
    }

    fn open_theme_picker(&mut self) {
        let selected = theme::THEMES
            .iter()
            .position(|spec| spec.id == self.config.theme)
            .unwrap_or(0);
        self.overlay = Some(Overlay::Themes {
            selected,
            original: self.config.theme.clone(),
        });
    }

    fn persist_config(&mut self) {
        if let Err(error) = self.config.save(&self.paths) {
            self.toast(ToastLevel::Warn, format!("Could not save config: {error}"));
        }
    }

    fn retry_last(&mut self) {
        if self.active.is_some() {
            self.toast(
                ToastLevel::Warn,
                "Agent is running — wait or press Esc to cancel.",
            );
            return;
        }
        let Some(last_user) = self
            .session
            .messages
            .iter()
            .rev()
            .find(|message| message.is_user())
            .and_then(|message| message.content.clone())
        else {
            self.toast(ToastLevel::Info, "Nothing to retry yet.");
            return;
        };
        if self
            .session
            .messages
            .last()
            .is_some_and(|message| message.is_user())
        {
            self.session.messages.pop();
            self.blocks = blocks_from_session(&self.session);
            self.overlay = None;
            self.input.set_text(&last_user);
            self.history_index = None;
            self.start_turn();
        } else {
            self.overlay = None;
            self.input
                .set_text("Please continue from where you left off, or retry the previous step.");
            self.history_index = None;
            self.start_turn();
        }
    }

    // -----------------------------------------------------------------------
    // Worker events
    // -----------------------------------------------------------------------

    /// Drain events from the active worker. Returns true if anything changed.
    pub fn process_events(&mut self) -> bool {
        let mut events = Vec::new();
        let mut disconnected = false;
        if let Some(active) = &self.active {
            for _ in 0..512 {
                match active.rx.try_recv() {
                    Ok(event) => events.push(event),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        let changed = !events.is_empty() || disconnected;
        for event in events {
            if let Some(active) = &mut self.active {
                active.last_activity = Instant::now();
            }
            self.handle_event(event);
        }
        if disconnected && self.active.is_some() {
            // The worker vanished without sending Finished. Never leave the UI
            // stuck in a running state.
            self.finish_without_event("The agent worker stopped unexpectedly. Please try again.");
        }
        changed
    }

    fn handle_event(&mut self, event: AgentEvent) {
        match event {
            AgentEvent::StepStarted { step } => {
                if let Some(active) = &mut self.active {
                    active.step = step;
                }
                self.ensure_streaming_block();
            }
            AgentEvent::ReasoningDelta(text) => {
                if self
                    .active
                    .as_ref()
                    .is_some_and(|active| active.kind == TurnKind::Chat)
                {
                    self.ensure_streaming_block();
                    if let Some(Block::Assistant(block)) = self.blocks.last_mut() {
                        block.reasoning.push_str(&text);
                    }
                }
            }
            AgentEvent::TextDelta(text) => {
                if self
                    .active
                    .as_ref()
                    .is_some_and(|active| active.kind == TurnKind::Chat)
                {
                    self.ensure_streaming_block();
                    if let Some(Block::Assistant(block)) = self.blocks.last_mut() {
                        block.content.push_str(&text);
                    }
                }
            }
            AgentEvent::AssistantDone {
                content,
                has_reasoning: _,
                tool_calls,
            } => {
                if self
                    .active
                    .as_ref()
                    .is_some_and(|active| active.kind != TurnKind::Chat)
                {
                    return;
                }
                // Ensure a block exists even when nothing streamed incrementally.
                if !matches!(self.blocks.last(), Some(Block::Assistant(block)) if block.streaming) {
                    if content.is_empty() && tool_calls.is_empty() {
                        return;
                    }
                    self.ensure_streaming_block();
                }
                let views: Vec<ToolCallView> = tool_calls
                    .into_iter()
                    .map(|view| ToolCallView {
                        id: view.id,
                        name: view.name,
                        summary: view.summary,
                        status: ToolStatus::Pending,
                        detail: None,
                        duration_ms: 0,
                        change: None,
                    })
                    .collect();
                let mut remove_empty = false;
                if let Some(Block::Assistant(block)) = self.blocks.last_mut() {
                    block.content = content;
                    block.tool_calls = views;
                    remove_empty = block.content.is_empty()
                        && block.reasoning.is_empty()
                        && block.tool_calls.is_empty();
                    if !remove_empty {
                        block.streaming = false;
                    }
                }
                if remove_empty {
                    self.blocks.pop();
                }
                self.update_context_estimate();
            }
            AgentEvent::ToolStarted {
                call_id,
                name,
                summary,
            } => {
                self.with_tool_view(&call_id, &name, |view| {
                    view.summary = summary;
                    view.status = ToolStatus::Running;
                });
            }
            AgentEvent::ToolFinished {
                call_id,
                name,
                status,
                summary,
                detail,
                duration_ms,
                change,
            } => {
                let mapped = match status {
                    ToolViewStatus::Ok => ToolStatus::Ok,
                    ToolViewStatus::Error => ToolStatus::Error,
                    ToolViewStatus::Denied => ToolStatus::Denied,
                    ToolViewStatus::Cancelled => ToolStatus::Cancelled,
                };
                self.with_tool_view(&call_id, &name, |view| {
                    view.summary = summary;
                    view.status = mapped;
                    view.detail = detail;
                    view.duration_ms = duration_ms;
                    view.change = change;
                });
            }
            AgentEvent::PlanUpdated(plan) => {
                self.session.plan = plan;
                self.toast(ToastLevel::Info, "Plan updated.");
            }
            AgentEvent::ApprovalRequest { request, responder } => {
                self.pending_approval = Some(PendingApproval {
                    request,
                    responder,
                    scroll: 0,
                });
            }
            AgentEvent::Notice { level, text } => {
                if let Some(active) = &mut self.active {
                    active.notices.push((level, text.clone()));
                }
                // Keep the live transcript responsive during long operations;
                // the definitive list is re-applied on Finished.
                self.blocks.push(Block::Notice { level, text });
            }
            AgentEvent::UsageUpdated(totals) => {
                self.session.usage = totals;
            }
            AgentEvent::Finished {
                session,
                outcome,
                error,
            } => {
                self.handle_finished(session.map(|boxed| *boxed), outcome, error);
            }
        }
    }

    fn ensure_streaming_block(&mut self) {
        let needs_new =
            !matches!(self.blocks.last(), Some(Block::Assistant(block)) if block.streaming);
        if needs_new {
            let key = format!("{}:live:{}", self.session.id, self.blocks.len());
            self.blocks.push(Block::Assistant(AssistantBlock {
                key,
                streaming: true,
                ..AssistantBlock::default()
            }));
        }
    }

    fn with_tool_view(
        &mut self,
        call_id: &str,
        name: &str,
        update: impl FnOnce(&mut ToolCallView),
    ) {
        let Some(Block::Assistant(block)) = self.blocks.last_mut() else {
            return;
        };
        if let Some(view) = block.tool_calls.iter_mut().find(|view| view.id == call_id) {
            update(view);
            return;
        }
        // Some gateways fail to echo tool call ids in later frames.
        if let Some(view) = block
            .tool_calls
            .iter_mut()
            .find(|view| view.name == name && view.status == ToolStatus::Pending)
        {
            view.id = call_id.to_owned();
            update(view);
            return;
        }
        block.tool_calls.push(ToolCallView {
            id: call_id.to_owned(),
            name: name.to_owned(),
            summary: String::new(),
            status: ToolStatus::Pending,
            detail: None,
            duration_ms: 0,
            change: None,
        });
        if let Some(view) = block.tool_calls.last_mut() {
            update(view);
        }
    }

    fn handle_finished(
        &mut self,
        new_session: Option<Session>,
        outcome: TurnOutcome,
        error: Option<String>,
    ) {
        let Some(active) = self.active.take() else {
            return;
        };
        if let Some(handle) = active.worker {
            let _ = handle.join();
        }
        self.pending_approval = None;
        let mut notices = active.notices;
        notices.retain(|(_, text)| {
            !text.contains("Summarising earlier conversation")
                && !text.contains("Context is getting large")
                && !text.contains("Retrying in")
        });

        match new_session {
            Some(session) => {
                let previous_len = self.session.messages.len();
                self.session = session;
                self.blocks = blocks_from_session(&self.session);
                if self.session.summary.is_some() && active.kind == TurnKind::Chat {
                    self.blocks.insert(
                        0,
                        Block::Notice {
                            level: NoticeLevel::Info,
                            text: "Earlier turns are represented by a compacted summary for the model. Use /status to inspect it."
                                .to_owned(),
                        },
                    );
                }
                // If the turn failed before the user message reached the API,
                // restore it for editing.
                let user_not_persisted = active.kind == TurnKind::Chat
                    && matches!(outcome, TurnOutcome::Error)
                    && self.session.messages.len() <= previous_len
                    && active.input_backup.is_some();
                if user_not_persisted && self.input.is_empty() {
                    if let Some(backup) = active.input_backup {
                        self.input.set_text(&backup);
                    }
                }
            }
            None => {
                if let Some(error) = &error {
                    self.blocks.push(Block::Error {
                        text: error.clone(),
                    });
                }
            }
        }
        for (level, text) in notices {
            self.blocks.push(Block::Notice { level, text });
        }
        match outcome {
            TurnOutcome::Completed => {}
            TurnOutcome::Cancelled => {
                self.blocks.push(Block::Notice {
                    level: NoticeLevel::Warn,
                    text: "Cancelled.".to_owned(),
                });
            }
            TurnOutcome::MaxSteps => {
                self.blocks.push(Block::Notice {
                    level: NoticeLevel::Warn,
                    text: format!(
                        "Reached the maximum of {} steps. Send “continue” to keep going.",
                        self.config.effective_max_steps()
                    ),
                });
            }
            TurnOutcome::Error => {
                let text = error.unwrap_or_else(|| "The request failed.".to_owned());
                let already_shown = matches!(self.blocks.last(), Some(Block::Error { text: last }) if last == &text);
                if !already_shown {
                    self.blocks.push(Block::Error { text });
                }
            }
        }
        self.overlay = None;
        // Preserve the user's scroll position: if they scrolled up while the
        // agent was streaming, finishing the turn must not yank the view to
        // the bottom. `follow_bottom` stays true only if it already was.
        self.update_context_estimate();
        self.sync_active_to_tabs();
    }

    fn finish_without_event(&mut self, message: &str) {
        if let Some(active) = self.active.take() {
            if let Some(handle) = active.worker {
                let _ = handle.join();
            }
        }
        self.pending_approval = None;
        self.blocks.push(Block::Error {
            text: message.to_owned(),
        });
    }

    pub fn cancel_active(&mut self) {
        if let Some(pending) = self.pending_approval.take() {
            let _ = pending.responder.send(ApprovalDecision::Deny);
        }
        if let Some(active) = &mut self.active {
            active.cancel.store(true, Ordering::SeqCst);
            active.cancelling = true;
            self.toast(ToastLevel::Warn, "Cancelling…");
        }
    }

    // -----------------------------------------------------------------------
    // Keyboard and paste handling
    // -----------------------------------------------------------------------

    // -----------------------------------------------------------------------
    // Mouse handling
    // -----------------------------------------------------------------------

    /// Handle a crossterm mouse event (wheel, left click). All targets come
    /// from `hit_regions`, which the renderer rebuilds every frame. Returns
    /// `true` when the event changed UI state and a redraw is needed.
    pub fn handle_mouse(&mut self, mouse: MouseEvent) -> bool {
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                self.mouse_scroll(-3);
                true
            }
            MouseEventKind::ScrollDown => {
                self.mouse_scroll(3);
                true
            }
            MouseEventKind::Down(MouseButton::Left) => {
                self.mouse_click(mouse.column, mouse.row);
                // Invalidate hitboxes until the next frame so a double click
                // arriving before redraw can never activate a stale target.
                self.hit_regions = HitRegions::default();
                true
            }
            _ => false,
        }
    }

    fn open_info_overlay(&mut self, title: &str, body: String) {
        self.overlay = Some(Overlay::Info {
            title: title.to_owned(),
            body,
            scroll: 0,
        });
    }

    fn open_context_overlay(&mut self) {
        let body = self.context_markdown();
        self.open_info_overlay("Context monitor", body);
    }

    fn open_diff_overlay(&mut self) {
        let body = diff_markdown(&self.session);
        self.open_info_overlay("Changed files", body);
    }

    fn open_status_overlay(&mut self) {
        let body = self.status_markdown();
        self.open_info_overlay("Session status", body);
    }

    fn handle_profile_command(&mut self, argument: &str) {
        if argument.trim().is_empty() {
            let body = self.profile_markdown();
            self.open_info_overlay("Token profile", body);
            return;
        }
        match TokenProfile::parse(argument) {
            Ok(profile) => {
                self.config.profile = profile;
                self.persist_config();
                let message = if profile.is_normal() {
                    "Token profile: normal — current behaviour (badge hidden)".to_owned()
                } else {
                    format!(
                        "Token profile: {} — {} · think {}",
                        profile.as_str(),
                        profile.label().to_ascii_lowercase(),
                        self.config.think_display_label()
                    )
                };
                self.toast(ToastLevel::Info, message);
            }
            Err(error) => {
                let message = error.to_string();
                let message = message
                    .strip_prefix("configuration error: ")
                    .unwrap_or(&message);
                self.toast(ToastLevel::Error, message.to_owned());
            }
        }
    }

    fn handle_think_command(&mut self, argument: &str) {
        if argument.trim().is_empty() {
            let body = self.thinking_markdown();
            self.open_info_overlay("Thinking strength", body);
            return;
        }
        match self.config.set_think(argument) {
            Ok(note) => {
                self.persist_config();
                let effective = self.config.think_display_label();
                let configured = self.config.configured_think_label();
                let mut message = match note {
                    Some(note) => format!("Thinking: {effective} ({note})"),
                    None if configured != effective => {
                        format!("Thinking: {effective} (configured {configured})")
                    }
                    None => format!("Thinking: {effective}"),
                };
                message.push_str(" · supported: ");
                message.push_str(&self.config.think_supported_summary());
                self.toast(ToastLevel::Info, message);
            }
            Err(error) => {
                let message = error.to_string();
                let message = message
                    .strip_prefix("configuration error: ")
                    .unwrap_or(&message);
                self.toast(ToastLevel::Error, format!("Thinking: {message}"));
            }
        }
    }

    fn toggle_reasoning_key(&mut self, key: &str) {
        if !self.collapsed_reasoning.remove(key) {
            self.collapsed_reasoning.insert(key.to_owned());
        }
    }

    fn toggle_tool_key(&mut self, key: &str, default_open: bool) {
        let current = self
            .tool_detail_overrides
            .get(key)
            .copied()
            .unwrap_or(default_open);
        self.tool_detail_overrides.insert(key.to_owned(), !current);
    }

    fn mouse_scroll(&mut self, delta: i8) {
        let up = delta < 0;
        let step = delta.unsigned_abs() as usize;
        if self.pending_approval.is_some() {
            if let Some(pending) = &mut self.pending_approval {
                pending.scroll = if up {
                    pending.scroll.saturating_sub(step)
                } else {
                    pending.scroll.saturating_add(step)
                };
            }
            return;
        }
        if let Some(overlay) = self.overlay.take() {
            match overlay {
                Overlay::Info {
                    title,
                    body,
                    scroll,
                } => {
                    let scroll = if up {
                        scroll.saturating_sub(step)
                    } else {
                        scroll.saturating_add(step)
                    };
                    self.overlay = Some(Overlay::Info {
                        title,
                        body,
                        scroll,
                    });
                }
                Overlay::Help => {
                    if up {
                        self.overlay = Some(Overlay::Help);
                    } else {
                        self.overlay = Some(Overlay::Info {
                            title: "Help".to_owned(),
                            body: help_markdown().to_owned(),
                            scroll: step,
                        });
                    }
                }
                Overlay::Models {
                    choices,
                    selected,
                    filter,
                } => {
                    let visible = filtered_model_indices(&choices, &filter);
                    let selected = if visible.is_empty() {
                        selected
                    } else if up {
                        selected.saturating_sub(step)
                    } else {
                        (selected + step).min(visible.len() - 1)
                    };
                    self.overlay = Some(Overlay::Models {
                        choices,
                        selected,
                        filter,
                    });
                }
                Overlay::Sessions { sessions, selected } => {
                    let selected = if sessions.is_empty() {
                        selected
                    } else if up {
                        selected.saturating_sub(step)
                    } else {
                        (selected + step).min(sessions.len() - 1)
                    };
                    self.overlay = Some(Overlay::Sessions { sessions, selected });
                }
                Overlay::Themes { selected, original } => {
                    let selected = if up {
                        selected.saturating_sub(step)
                    } else {
                        (selected + step).min(theme::THEMES.len() - 1)
                    };
                    let id = theme::THEMES[selected].id;
                    self.theme = Theme::for_config(self.config.truecolor, id);
                    self.overlay = Some(Overlay::Themes { selected, original });
                }
                other @ Overlay::KeyInput { .. } => self.overlay = Some(other),
            }
            return;
        }
        if let Some(popup) = self.slash_popup() {
            let len = popup.matches.len();
            self.command_selection = if up {
                popup.selected.saturating_sub(step.min(3))
            } else {
                (popup.selected + step.min(3)).min(len - 1)
            };
            return;
        }
        if up {
            self.scroll_up(step);
        } else {
            self.scroll_down(step);
        }
    }

    fn mouse_click(&mut self, column: u16, row: u16) {
        if self.pending_approval.is_some() {
            let decision = self
                .hit_regions
                .approval_buttons
                .iter()
                .find(|(rect, _)| rect_contains(*rect, column, row))
                .map(|(_, decision)| *decision);
            if let Some(decision) = decision {
                self.answer_approval(decision);
            }
            return;
        }
        if self.overlay.is_some() {
            self.mouse_click_overlay(column, row);
            return;
        }
        // Slash-command rows: clicking a row highlights and runs that command.
        // Clicking anywhere outside the popup dismisses it and lets the click
        // continue to whatever was underneath.
        if let Some(popup) = self.slash_popup() {
            let hit = self
                .hit_regions
                .popup_rows
                .iter()
                .find(|(rect, _)| rect_contains(*rect, column, row))
                .map(|(_, index)| *index);
            if let Some(index) = hit {
                if index < popup.matches.len() {
                    self.command_selection = index;
                    if let Some(clicked) = self.slash_popup() {
                        self.accept_slash_popup(&clicked, true);
                    }
                }
                return;
            }
            if self
                .hit_regions
                .popup_rect
                .is_some_and(|rect| rect_contains(rect, column, row))
            {
                return;
            }
            self.command_dismissed = true;
        }
        if self
            .hit_regions
            .header_mode
            .is_some_and(|rect| rect_contains(rect, column, row))
            || self
                .hit_regions
                .input_title
                .is_some_and(|rect| rect_contains(rect, column, row))
        {
            self.toggle_mode();
            return;
        }
        let tab_close = self
            .hit_regions
            .tab_close_hits
            .iter()
            .find(|(rect, _)| rect_contains(*rect, column, row))
            .map(|(_, index)| *index);
        if let Some(index) = tab_close {
            self.close_tab(index);
            return;
        }
        let tab_hit = self
            .hit_regions
            .tab_hits
            .iter()
            .find(|(rect, _)| rect_contains(*rect, column, row))
            .map(|(_, index)| *index);
        if let Some(index) = tab_hit {
            self.switch_tab(index);
            return;
        }
        if self
            .hit_regions
            .tab_new
            .is_some_and(|rect| rect_contains(rect, column, row))
        {
            self.new_tab(None);
            return;
        }
        let nav = self
            .hit_regions
            .tab_nav
            .iter()
            .find(|(rect, _)| rect_contains(*rect, column, row))
            .map(|(_, dir)| *dir);
        if let Some(dir) = nav {
            self.switch_relative(dir);
            return;
        }
        if self
            .hit_regions
            .jump_bottom
            .is_some_and(|rect| rect_contains(rect, column, row))
        {
            self.jump_to_bottom();
            return;
        }
        let sidebar_hit = self
            .hit_regions
            .sidebar_hits
            .iter()
            .find(|(rect, _)| rect_contains(*rect, column, row))
            .map(|(_, hit)| *hit);
        if let Some(hit) = sidebar_hit {
            match hit {
                SidebarHit::Plan | SidebarHit::Usage => self.open_status_overlay(),
                SidebarHit::Changes => self.open_diff_overlay(),
                SidebarHit::Context => self.open_context_overlay(),
            }
            return;
        }
        let transcript_hit = self
            .hit_regions
            .transcript_hits
            .iter()
            .find(|(rect, _)| rect_contains(*rect, column, row))
            .map(|(_, hit)| hit.clone());
        if let Some(hit) = transcript_hit {
            match hit {
                TranscriptHit::ToggleReasoning(key) => self.toggle_reasoning_key(&key),
                TranscriptHit::ToggleTool { key, default_open } => {
                    self.toggle_tool_key(&key, default_open)
                }
            }
        }
    }

    fn mouse_click_overlay(&mut self, column: u16, row: u16) {
        let Some(overlay) = self.overlay.take() else {
            return;
        };
        let clicked_row = self
            .hit_regions
            .overlay_rows
            .iter()
            .find(|(rect, _)| rect_contains(*rect, column, row))
            .map(|(_, index)| *index);
        let inside = self
            .hit_regions
            .overlay_rect
            .is_some_and(|rect| rect_contains(rect, column, row));
        match overlay {
            Overlay::Models {
                choices,
                selected,
                filter,
            } => {
                if let Some(index) = clicked_row {
                    if index < choices.len() {
                        let choice = choices[index].clone();
                        self.apply_model_choice(choice);
                        return;
                    }
                }
                if inside {
                    self.overlay = Some(Overlay::Models {
                        choices,
                        selected,
                        filter,
                    });
                }
            }
            Overlay::Sessions { sessions, selected } => {
                if let Some(index) = clicked_row {
                    if let Some(summary) = sessions.get(index) {
                        let id = summary.id.clone();
                        self.resume_session(&id);
                        return;
                    }
                }
                if inside {
                    self.overlay = Some(Overlay::Sessions { sessions, selected });
                }
            }
            Overlay::Themes { selected, original } => {
                if let Some(index) = clicked_row {
                    if index < theme::THEMES.len() {
                        if index == selected {
                            let id = theme::THEMES[index].id;
                            self.config.theme = id.to_owned();
                            self.theme = Theme::for_config(self.config.truecolor, id);
                            self.persist_config();
                            self.update_context_estimate();
                            self.toast(
                                ToastLevel::Info,
                                format!("Theme: {}", self.theme.display_name),
                            );
                        } else {
                            let id = theme::THEMES[index].id;
                            self.theme = Theme::for_config(self.config.truecolor, id);
                            self.overlay = Some(Overlay::Themes {
                                selected: index,
                                original,
                            });
                        }
                    }
                } else if !inside {
                    self.theme = Theme::for_config(self.config.truecolor, &original);
                } else {
                    self.overlay = Some(Overlay::Themes { selected, original });
                }
            }
            Overlay::Info {
                title,
                body,
                scroll,
            } => {
                if inside {
                    self.overlay = Some(Overlay::Info {
                        title,
                        body,
                        scroll,
                    });
                }
            }
            Overlay::Help => {
                if inside {
                    self.overlay = Some(Overlay::Help);
                }
            }
            Overlay::KeyInput {
                provider,
                value,
                error,
            } => {
                self.overlay = Some(Overlay::KeyInput {
                    provider,
                    value,
                    error,
                });
            }
        }
    }

    /// Handle one key press.
    pub fn handle_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);

        if self.pending_approval.is_some() {
            self.handle_approval_key(key);
            return;
        }
        if self.overlay.is_some() {
            self.handle_overlay_key(key);
            return;
        }

        // Global shortcuts.
        if ctrl && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C')) {
            if self.active.is_some() {
                self.cancel_active();
            } else if !self.input.is_empty() {
                self.input.clear();
                self.history_index = None;
                self.reset_command_popup();
            } else {
                self.should_quit = true;
            }
            return;
        }
        if ctrl && matches!(key.code, KeyCode::Char('d') | KeyCode::Char('D')) {
            if self.input.is_empty() && self.active.is_none() {
                self.should_quit = true;
            }
            return;
        }
        if ctrl && matches!(key.code, KeyCode::Char('b') | KeyCode::Char('B')) {
            self.sidebar_enabled = !self.sidebar_enabled;
            self.toast(
                ToastLevel::Info,
                if self.sidebar_enabled {
                    "Sidebar shown."
                } else {
                    "Sidebar hidden."
                },
            );
            return;
        }
        if ctrl && matches!(key.code, KeyCode::Char('t') | KeyCode::Char('T')) {
            self.new_tab(None);
            return;
        }
        if ctrl && matches!(key.code, KeyCode::Char('n') | KeyCode::Char('N')) {
            self.switch_relative(1);
            return;
        }
        if ctrl && matches!(key.code, KeyCode::Char('p') | KeyCode::Char('P')) {
            self.switch_relative(-1);
            return;
        }
        // Slash-command guidance takes precedence over history and mode keys.
        if let Some(popup) = self.slash_popup() {
            match key.code {
                KeyCode::Up => {
                    self.command_selection = popup.selected.saturating_sub(1);
                    return;
                }
                KeyCode::Down => {
                    self.command_selection = (popup.selected + 1).min(popup.matches.len() - 1);
                    return;
                }
                KeyCode::Tab => {
                    self.accept_slash_popup(&popup, false);
                    return;
                }
                KeyCode::Enter => {
                    self.accept_slash_popup(&popup, true);
                    return;
                }
                KeyCode::Esc => {
                    self.command_dismissed = true;
                    return;
                }
                _ => {}
            }
        }

        // Tab switches BUILD <-> PLAN whenever the command popup is not active.
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
            if self.active.is_some() {
                self.toast(
                    ToastLevel::Warn,
                    "Can't switch mode while Aster is running — press Esc to cancel first.",
                );
            } else {
                self.toggle_mode();
            }
            return;
        }

        match key.code {
            KeyCode::PageUp => {
                let page = self.chat_view_height.saturating_sub(2).max(3);
                self.scroll_up(page);
                return;
            }
            KeyCode::PageDown => {
                let page = self.chat_view_height.saturating_sub(2).max(3);
                self.scroll_down(page);
                return;
            }
            KeyCode::Home if ctrl || alt => {
                self.jump_to_top();
                return;
            }
            KeyCode::End if ctrl || alt => {
                self.jump_to_bottom();
                return;
            }
            _ => {}
        }

        // While a turn is running, typing/drafting is allowed but submitting
        // waits; Escape or Ctrl+C cancels.
        if self.active.is_some() {
            if key.code == KeyCode::Esc {
                self.cancel_active();
                return;
            }
            if key.code == KeyCode::Enter && !shift && !alt {
                self.toast(
                    ToastLevel::Warn,
                    "Agent is running — press Esc to cancel first.",
                );
                return;
            }
            self.handle_editor_key(key, ctrl, alt, shift);
            return;
        }

        // Idle editor keys.
        if key.code == KeyCode::Enter {
            if shift || alt {
                self.input.newline();
            } else {
                self.start_turn();
            }
            self.history_index = None;
            return;
        }
        if key.code == KeyCode::Esc {
            if !self.input.is_empty() {
                self.input.clear();
                self.history_index = None;
                self.reset_command_popup();
            }
            return;
        }
        if key.code == KeyCode::Up && !self.input.has_newline() && !alt {
            self.history_previous();
            return;
        }
        if key.code == KeyCode::Down && !self.input.has_newline() && !alt {
            self.history_next();
            return;
        }
        self.handle_editor_key(key, ctrl, alt, shift);
    }

    fn handle_editor_key(&mut self, key: KeyEvent, ctrl: bool, alt: bool, _shift: bool) {
        match key.code {
            KeyCode::Char('j') | KeyCode::Char('J') if ctrl => self.input.newline(),
            KeyCode::Enter if alt => self.input.newline(),
            KeyCode::Char('a') | KeyCode::Char('A') if ctrl => self.input.move_home(),
            KeyCode::Char('e') | KeyCode::Char('E') if ctrl => self.input.move_end(),
            KeyCode::Char('u') | KeyCode::Char('U') if ctrl => self.input.kill_to_line_start(),
            KeyCode::Char('k') | KeyCode::Char('K') if ctrl => self.input.kill_to_line_end(),
            KeyCode::Char('w') | KeyCode::Char('W') if ctrl => self.input.delete_word_back(),
            KeyCode::Char('b') | KeyCode::Char('B') if alt => self.input.move_word_left(),
            KeyCode::Char('f') | KeyCode::Char('F') if alt => self.input.move_word_right(),
            KeyCode::Backspace => self.input.backspace(),
            KeyCode::Delete => self.input.delete(),
            KeyCode::Left if ctrl || alt => self.input.move_word_left(),
            KeyCode::Right if ctrl || alt => self.input.move_word_right(),
            KeyCode::Left => self.input.move_left(),
            KeyCode::Right => self.input.move_right(),
            KeyCode::Home => self.input.move_home(),
            KeyCode::End => self.input.move_end(),
            KeyCode::Up => self.input.move_line_up(),
            KeyCode::Down => self.input.move_line_down(),
            KeyCode::Char(ch) if !ctrl && !alt => self.input.insert(&ch.to_string()),
            _ => {}
        }
        self.history_index = None;
        self.command_selection = 0;
        self.command_dismissed = false;
    }

    /// Handle a bracketed paste.
    pub fn handle_paste(&mut self, text: &str) {
        if let Some(Overlay::KeyInput { value, .. }) = &mut self.overlay {
            let cleaned: String = text
                .chars()
                .filter(|ch| !ch.is_whitespace() && !ch.is_control())
                .collect();
            for ch in cleaned.chars() {
                if value.chars().count() < 512 {
                    value.push(ch);
                }
            }
            return;
        }
        if self.pending_approval.is_some() {
            return;
        }
        if let Some(Overlay::Models {
            filter, selected, ..
        }) = &mut self.overlay
        {
            let cleaned: String = text
                .chars()
                .filter(|ch| !ch.is_control())
                .take(60)
                .collect();
            filter.push_str(&cleaned);
            *selected = 0;
            return;
        }
        if self.overlay.is_some() {
            return;
        }
        self.input.insert(text);
        self.history_index = None;
        self.reset_command_popup();
    }

    fn handle_approval_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C')) {
            self.cancel_active();
            return;
        }
        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.answer_approval(ApprovalDecision::AllowOnce)
            }
            KeyCode::Char('a') | KeyCode::Char('A') => {
                self.answer_approval(ApprovalDecision::AllowSession)
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                self.answer_approval(ApprovalDecision::Deny)
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if let Some(pending) = &mut self.pending_approval {
                    pending.scroll = pending.scroll.saturating_sub(1);
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if let Some(pending) = &mut self.pending_approval {
                    pending.scroll = pending.scroll.saturating_add(1);
                }
            }
            KeyCode::PageUp => {
                if let Some(pending) = &mut self.pending_approval {
                    pending.scroll = pending.scroll.saturating_sub(12);
                }
            }
            KeyCode::PageDown => {
                if let Some(pending) = &mut self.pending_approval {
                    pending.scroll = pending.scroll.saturating_add(12);
                }
            }
            _ => {}
        }
    }

    fn answer_approval(&mut self, decision: ApprovalDecision) {
        if let Some(pending) = self.pending_approval.take() {
            if pending.responder.send(decision).is_err() {
                self.toast(
                    ToastLevel::Warn,
                    "The agent is no longer waiting for approval.",
                );
            }
        }
    }

    fn handle_overlay_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let Some(overlay) = self.overlay.take() else {
            return;
        };
        match overlay {
            Overlay::Help => {
                self.overlay = Some(Overlay::Help);
                self.handle_info_key(key, true);
            }
            Overlay::Info {
                title,
                body,
                scroll,
            } => {
                self.overlay = Some(Overlay::Info {
                    title,
                    body,
                    scroll,
                });
                self.handle_info_key(key, false);
            }
            Overlay::Models {
                choices,
                mut selected,
                mut filter,
            } => {
                let visible = filtered_model_indices(&choices, &filter);
                match key.code {
                    KeyCode::Esc => {
                        if !filter.is_empty() {
                            filter.clear();
                            selected = 0;
                            self.overlay = Some(Overlay::Models {
                                choices,
                                selected,
                                filter,
                            });
                        }
                    }
                    KeyCode::Up => {
                        selected = selected.saturating_sub(1);
                        self.overlay = Some(Overlay::Models {
                            choices,
                            selected,
                            filter,
                        });
                    }
                    KeyCode::Down => {
                        if selected + 1 < visible.len() {
                            selected += 1;
                        }
                        self.overlay = Some(Overlay::Models {
                            choices,
                            selected,
                            filter,
                        });
                    }
                    KeyCode::PageUp => {
                        selected = selected.saturating_sub(5);
                        self.overlay = Some(Overlay::Models {
                            choices,
                            selected,
                            filter,
                        });
                    }
                    KeyCode::PageDown => {
                        selected = (selected + 5).min(visible.len().saturating_sub(1));
                        self.overlay = Some(Overlay::Models {
                            choices,
                            selected,
                            filter,
                        });
                    }
                    KeyCode::Enter => {
                        if let Some(&index) = visible.get(selected) {
                            let choice = choices[index].clone();
                            self.apply_model_choice(choice);
                        } else {
                            self.overlay = Some(Overlay::Models {
                                choices,
                                selected,
                                filter,
                            });
                        }
                    }
                    KeyCode::Backspace => {
                        filter.pop();
                        selected = 0;
                        self.overlay = Some(Overlay::Models {
                            choices,
                            selected,
                            filter,
                        });
                    }
                    KeyCode::Char(ch) if !ctrl => {
                        filter.push(ch);
                        selected = 0;
                        self.overlay = Some(Overlay::Models {
                            choices,
                            selected,
                            filter,
                        });
                    }
                    _ => {
                        self.overlay = Some(Overlay::Models {
                            choices,
                            selected,
                            filter,
                        });
                    }
                }
            }
            Overlay::Themes {
                mut selected,
                original,
            } => match key.code {
                KeyCode::Esc => {
                    self.theme = Theme::for_config(self.config.truecolor, &original);
                }
                KeyCode::Up => {
                    selected = selected.saturating_sub(1);
                    let id = theme::THEMES[selected].id;
                    self.theme = Theme::for_config(self.config.truecolor, id);
                    self.overlay = Some(Overlay::Themes { selected, original });
                }
                KeyCode::Down => {
                    selected = (selected + 1).min(theme::THEMES.len() - 1);
                    let id = theme::THEMES[selected].id;
                    self.theme = Theme::for_config(self.config.truecolor, id);
                    self.overlay = Some(Overlay::Themes { selected, original });
                }
                KeyCode::Enter => {
                    let id = theme::THEMES[selected].id;
                    self.config.theme = id.to_owned();
                    self.theme = Theme::for_config(self.config.truecolor, id);
                    self.persist_config();
                    self.update_context_estimate();
                    self.toast(
                        ToastLevel::Info,
                        format!("Theme: {}", self.theme.display_name),
                    );
                }
                _ => {
                    self.overlay = Some(Overlay::Themes { selected, original });
                }
            },
            Overlay::Sessions {
                sessions,
                mut selected,
            } => match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {}
                KeyCode::Up => {
                    selected = selected.saturating_sub(1);
                    self.overlay = Some(Overlay::Sessions { sessions, selected });
                }
                KeyCode::Down => {
                    if selected + 1 < sessions.len() {
                        selected += 1;
                    }
                    self.overlay = Some(Overlay::Sessions { sessions, selected });
                }
                KeyCode::Enter => {
                    if let Some(summary) = sessions.get(selected) {
                        self.resume_session(&summary.id);
                    }
                }
                _ => {
                    self.overlay = Some(Overlay::Sessions { sessions, selected });
                }
            },
            Overlay::KeyInput {
                provider,
                mut value,
                error,
            } => match key.code {
                KeyCode::Esc => {
                    self.pending_submit = None;
                }
                KeyCode::Enter => {
                    let store = AuthStore::new(&self.paths.auth_file);
                    match store.set(provider, &value) {
                        Ok(()) => {
                            self.toast(
                                ToastLevel::Info,
                                format!(
                                    "Saved {provider} key to {} (mode 0600).",
                                    self.paths.auth_file.display()
                                ),
                            );
                            if let Some(text) = self.pending_submit.take() {
                                self.input.set_text(&text);
                                self.start_turn();
                            }
                        }
                        Err(problem) => {
                            self.overlay = Some(Overlay::KeyInput {
                                provider,
                                value,
                                error: Some(problem.to_string()),
                            });
                        }
                    }
                }
                KeyCode::Backspace => {
                    value.pop();
                    self.overlay = Some(Overlay::KeyInput {
                        provider,
                        value,
                        error,
                    });
                }
                KeyCode::Char('u') | KeyCode::Char('U') if ctrl => {
                    value.clear();
                    self.overlay = Some(Overlay::KeyInput {
                        provider,
                        value,
                        error,
                    });
                }
                KeyCode::Char(ch) if !ctrl && !ch.is_control() => {
                    if value.chars().count() < 512 {
                        value.push(ch);
                    }
                    self.overlay = Some(Overlay::KeyInput {
                        provider,
                        value,
                        error: None,
                    });
                }
                _ => {
                    self.overlay = Some(Overlay::KeyInput {
                        provider,
                        value,
                        error,
                    });
                }
            },
        }
    }

    fn handle_info_key(&mut self, key: KeyEvent, is_help: bool) {
        let Some(overlay) = self.overlay.take() else {
            return;
        };
        let (title, body, mut scroll) = match overlay {
            Overlay::Help => ("Help".to_owned(), help_markdown().to_owned(), 0),
            Overlay::Info {
                title,
                body,
                scroll,
            } => (title, body, scroll),
            other => {
                self.overlay = Some(other);
                return;
            }
        };
        let _ = is_help;
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter => return,
            KeyCode::Up | KeyCode::Char('k') => scroll = scroll.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => scroll = scroll.saturating_add(1),
            KeyCode::PageUp => scroll = scroll.saturating_sub(12),
            KeyCode::PageDown => scroll = scroll.saturating_add(12),
            KeyCode::Home => scroll = 0,
            KeyCode::End => scroll = 100_000,
            _ => {}
        }
        self.overlay = Some(Overlay::Info {
            title,
            body,
            scroll,
        });
    }

    // -----------------------------------------------------------------------
    // Overlay openers and slash commands
    // -----------------------------------------------------------------------

    fn handle_slash(&mut self, raw: &str) {
        let without = raw.trim().trim_start_matches('/');
        let (command, argument) = match without.split_once(char::is_whitespace) {
            Some((command, rest)) => (command.to_ascii_lowercase(), rest.trim()),
            None => (without.to_ascii_lowercase(), ""),
        };
        self.reset_command_popup();
        match command.as_str() {
            "help" | "?" => self.overlay = Some(Overlay::Help),
            "model" | "models" => {
                if argument.is_empty() {
                    self.open_model_picker();
                } else {
                    self.set_model_direct(argument);
                }
            }
            "theme" => {
                if argument.is_empty() {
                    self.open_theme_picker();
                } else {
                    self.set_theme(argument);
                }
            }
            "provider" => {
                if argument.is_empty() {
                    self.open_model_picker();
                } else {
                    self.set_provider_command(argument);
                }
            }
            "mode" => {
                if argument.is_empty() {
                    self.toast(
                        ToastLevel::Info,
                        format!(
                            "Mode: {} — {}. Use /mode build|plan|ask, or press Tab to toggle BUILD/PLAN.",
                            self.config.mode.label(),
                            self.config.mode.description()
                        ),
                    );
                } else {
                    match Mode::parse(argument) {
                        Ok(mode) => self.set_mode(mode),
                        Err(error) => self.toast(ToastLevel::Error, error.to_string()),
                    }
                }
            }
            "plan" => self.set_mode(Mode::Plan),
            "build" => self.set_mode(Mode::Build),
            "profile" | "tokens" | "spend" => self.handle_profile_command(argument),
            "think" | "thinking" | "effort" => self.handle_think_command(argument),
            "compact" => self.start_compact(),
            "context" => self.open_context_overlay(),
            "free" => {
                let body = free_models_markdown();
                self.open_info_overlay("OpenCode free models", body);
            }
            "new" | "clear" => {
                let title = (!argument.is_empty()).then_some(argument);
                self.new_tab(title);
            }
            "fork" => {
                let title = (!argument.is_empty()).then_some(argument);
                self.fork_session(title);
            }
            "close" => self.close_tab(self.active_tab),
            "tab" => self.handle_tab_command(argument),
            "rename" => {
                if argument.is_empty() {
                    self.toast(ToastLevel::Warn, "Usage: /rename <new title>");
                } else {
                    self.rename_session(argument);
                }
            }
            "export" => self.export_session(argument),
            "sessions" => self.open_session_picker(),
            "resume" => {
                if argument.is_empty() {
                    self.open_session_picker();
                } else {
                    self.resume_session(argument);
                }
            }
            "retry" => self.retry_last(),
            "reasoning" => {
                self.config.show_reasoning = !self.config.show_reasoning;
                self.persist_config();
                self.toast(
                    ToastLevel::Info,
                    if self.config.show_reasoning {
                        "Reasoning display on."
                    } else {
                        "Reasoning display hidden."
                    },
                );
            }
            "init" => {
                if self.config.mode == Mode::Plan {
                    self.toast(
                        ToastLevel::Warn,
                        "Switch to BUILD (Tab) before /init so Aster can write AGENTS.md.",
                    );
                } else if self.active.is_some() {
                    self.toast(
                        ToastLevel::Warn,
                        "Agent is running — wait or press Esc to cancel.",
                    );
                } else {
                    self.input.set_text(INIT_PROMPT);
                    self.history_index = None;
                    self.start_turn();
                }
            }
            "diff" => self.open_diff_overlay(),
            "status" => self.open_status_overlay(),
            "connect" | "auth" | "login" => {
                self.pending_submit = None;
                self.open_key_input(self.config.provider, None);
            }
            "quit" | "exit" | "q" => {
                if self.active.is_some() {
                    self.cancel_active();
                }
                self.should_quit = true;
            }
            other => {
                self.blocks.push(Block::Error {
                    text: format!(
                        "Unknown command /{other}. Type / for suggestions or /help for all commands."
                    ),
                });
            }
        }
    }

    /// Markdown shown by `/profile`: explains the three token profiles and
    /// the effective settings right now.
    pub fn profile_markdown(&self) -> String {
        let profile = self.config.profile;
        let window = self.context_window();
        let budget = self.config.context_budget();
        let threshold = self.config.compaction_threshold();
        let mut out = String::from("# Token profile\n\n");
        out.push_str(&format!(
            "Current: **{}** — {}\n\n",
            profile.as_str(),
            profile.description()
        ));
        out.push_str("## Options\n\n");
        out.push_str("- **normal** (default) — current behaviour. Uses configured thinking/effort, the full context budget, configured tool-output cap, and configured step limit. No profile badge is shown in the UI.\n");
        out.push_str("- **economy** — saves tokens, accepts lower quality: automatic thinking becomes `off` or the lowest supported level; the auto-compaction budget is halved (e.g. 500k budget / 450k trigger for a 1M window); tool output is capped at 12k characters; per-turn steps are halved (maximum 16).\n");
        out.push_str("- **quality** — higher quality, accepts more tokens: automatic thinking becomes the highest supported level; the full model context budget is kept (950k trigger for a 1M window); tool output is raised to at least 48k characters; per-turn steps are doubled (up to 100).\n\n");
        out.push_str("Explicit `/think <level>` settings override the profile's automatic thinking choice. The other profile limits still apply. The profile badge (`SAVE TOKENS` / `HIGH QUALITY`) appears in the input title only when a non-normal profile is active.\n\n");
        out.push_str("## Effective now\n\n");
        out.push_str(&format!(
            "- Model: `{}` · think **{}** (configured {}, supported: {})\n",
            self.config.model,
            self.config.think_display_label(),
            self.config.configured_think_label(),
            self.config.think_supported_summary()
        ));
        out.push_str(&format!(
            "- Context window: {} · effective budget: {} · auto-compaction trigger: {}\n",
            format_context_amount(window),
            format_context_amount(budget),
            format_context_amount(threshold)
        ));
        out.push_str(&format!(
            "- Tool output limit: {} chars · max steps per turn: {}\n\n",
            self.config.effective_max_tool_output(),
            self.config.effective_max_steps()
        ));
        out.push_str("Set it with `/profile normal|economy|quality` or `aster config set profile <profile>`.");
        out
    }

    /// Markdown shown by `/think`: current setting, effective level, and the
    /// strengths supported by the active model.
    pub fn thinking_markdown(&self) -> String {
        let effective = self.config.effective_think();
        let mut out = String::from("# Thinking strength\n\n");
        out.push_str(&format!(
            "- Provider / model: {} · `{}`\n",
            provider_label(self.config.provider, self.config.opencode_plan),
            self.config.model
        ));
        out.push_str(&format!(
            "- Configured: `{}` · effective: `{}`\n",
            self.config.configured_think_label(),
            effective.label
        ));
        if let Some(note) = self.config.think_default_note() {
            out.push_str(&format!("- Model note: {note}\n"));
        }
        out.push_str(&format!(
            "- Supported levels for this model: `{}`\n",
            self.config.think_supported_summary()
        ));
        out.push_str(&format!(
            "- Token profile: `{}` — profile defaults only apply while configured thinking is `auto`\n\n",
            self.config.profile.as_str()
        ));
        out.push_str("## Set it\n\n");
        out.push_str("- `/think auto` — use the provider default (economy/quality may pick the lowest/highest supported effort automatically)\n");
        out.push_str("- `/think off` — disable thinking where the model supports it\n");
        out.push_str("- `/think <level>` — one of the supported levels listed above (`minimal`, `low`, `medium`, `high`, `xhigh`, `max`)\n\n");
        out.push_str("DeepSeek accepts `minimal`/`low` as `low`, `medium`/`high`/`xhigh` as `high`, and `max` as `max`. OpenCode sends `reasoning_effort` only when the model supports the chosen level; if you switch to a model with a different range, unsupported settings map to the nearest supported level. On models with fixed reasoning (no adjustable levels) or toggle-only models, only the levels shown above apply.\n\n");
        out.push_str("The setting is saved to `config.toml` (`thinking`/`effort`) and can also be changed with `/profile` or `aster config set`.");
        out
    }

    /// Markdown shown by `/context`: a transparent monitor of context usage.
    pub fn context_markdown(&self) -> String {
        let window = self.context_window();
        let budget = self.context_budget();
        let used = self.context_estimate;
        let local = self.context_local_estimate;
        let actual = self.session.last_prompt_tokens as usize;
        let label = self.context_percent_label();
        let budget_percent = self.context_budget_percent();
        let remaining = window.saturating_sub(used);
        let threshold = self.config.compaction_threshold();
        let bar = context_bar_permille(self.context_permille(), 26, false);
        let workspace = Workspace::new(&self.workspace).ok();
        let instructions = workspace.as_ref().and_then(load_project_instructions);
        let (system_tokens, tools_tokens, instruction_tokens, tool_count) =
            if let Some(ws) = &workspace {
                let base = build_system_prompt(ws, self.config.mode, None);
                let full = build_system_prompt(ws, self.config.mode, instructions.as_ref());
                let base_tokens = estimate_prompt_tokens(&base);
                let full_tokens = estimate_prompt_tokens(&full);
                let tools = tool_specs(self.config.mode);
                let count = tools.len();
                let tools_tokens = serde_json::to_string(&tools)
                    .map_or(0, |text| text.chars().count().div_ceil(4));
                (
                    base_tokens,
                    tools_tokens,
                    full_tokens.saturating_sub(base_tokens),
                    count,
                )
            } else {
                (1_200, 1_500, 0, 0)
            };
        let messages_tokens: usize = self
            .session
            .messages
            .iter()
            .map(crate::api::ChatMessage::estimated_tokens)
            .sum();
        let summary_tokens = self
            .session
            .summary
            .as_ref()
            .map_or(0, |text| text.chars().count().div_ceil(3) + 16);
        let plan_tokens: usize = self
            .session
            .plan
            .iter()
            .map(|step| step.step.chars().count().div_ceil(3) + 4)
            .sum();
        let user_count = self.session.messages.iter().filter(|m| m.is_user()).count();
        let assistant_count = self
            .session
            .messages
            .iter()
            .filter(|m| m.is_assistant())
            .count();
        let tool_results = self.session.messages.iter().filter(|m| m.is_tool()).count();

        let baseline = self.session.context_baseline_tokens as usize;
        let baseline_messages = self.session.context_baseline_messages;
        let appended_since = if baseline > 0 && baseline_messages <= self.session.messages.len() {
            let tokens: usize = self.session.messages[baseline_messages..]
                .iter()
                .map(crate::api::ChatMessage::estimated_tokens)
                .sum();
            Some((self.session.messages.len() - baseline_messages, tokens))
        } else {
            None
        };

        let mut out = String::from("# Context monitor\n\n");
        out.push_str(&format!(
            "`{bar}` **{label}** of the {} context window used\n\n- **Effective usage**: {} / {} tokens (context window) · {} free\n",
            format_context_amount(window),
            format_context_amount(used),
            format_context_amount(window),
            format_context_amount(remaining)
        ));
        out.push_str(&format!(
            "- **Provider-reported last reply**: {}\n",
            if actual > 0 {
                format!("{} prompt tokens", format_context_amount(actual))
            } else {
                "not available yet".to_owned()
            }
        ));
        let baseline_line = match appended_since {
            Some((count, tokens)) if baseline > 0 => format!(
                "{} tokens measured + {} token(s) from {} newer message(s)",
                format_context_amount(used.saturating_sub(tokens)),
                format_context_amount(tokens),
                count
            ),
            _ => "none — using the local heuristic until the first provider reply".to_owned(),
        };
        out.push_str(&format!("- **Measured baseline**: {baseline_line}\n"));
        out.push_str(&format!(
            "- **Local next-request estimate**: {} tokens (system + tools + messages + summary + plan)\n",
            format_context_amount(local)
        ));
        out.push_str(&format!(
            "- **Effective source**: {}\n",
            if baseline > 0 && appended_since.is_some() {
                "provider-reported prompt tokens + estimated tokens appended since that reply"
            } else {
                "local heuristic until the first provider reply"
            }
        ));
        out.push_str(&format!(
            "- **Token profile**: {} · **Think**: {} (supported: {})\n",
            self.config.profile.as_str(),
            self.config.think_display_label(),
            self.config.think_supported_summary()
        ));
        out.push_str("\n## Local breakdown\n\n");
        out.push_str(&format!(
            "- System prompt (without project notes): ~{} tokens\n",
            format_context_amount(system_tokens)
        ));
        out.push_str(&format!(
            "- Project instructions: ~{} tokens ({})\n",
            format_context_amount(instruction_tokens),
            instructions
                .as_ref()
                .map_or("none — add AGENTS.md or run /init", |item| item
                    .file_name
                    .as_str())
        ));
        out.push_str(&format!(
            "- Tool schemas: ~{} tokens ({tool_count} tools in {} mode)\n",
            format_context_amount(tools_tokens),
            self.config.mode.label()
        ));
        out.push_str(&format!(
            "- Conversation: ~{} tokens ({user_count} user · {assistant_count} assistant · {tool_results} tool results)\n",
            format_context_amount(messages_tokens)
        ));
        out.push_str(&format!(
            "- Compacted summary: ~{} tokens{}\n",
            format_context_amount(summary_tokens),
            if self.session.summary.is_some() {
                ""
            } else {
                " (none yet)"
            }
        ));
        out.push_str(&format!(
            "- Plan: ~{} tokens ({} steps)\n",
            format_context_amount(plan_tokens),
            self.session.plan.len()
        ));
        out.push_str("\n## Auto-compaction\n\n");
        out.push_str(&format!(
            "- Triggers at {} tokens (effective budget {}; profile `{}`); current budget usage is {budget_percent}%, window usage is {label}.\n",
            format_context_amount(threshold),
            format_context_amount(budget),
            self.config.profile.as_str()
        ));
        out.push_str("- When the limit is reached, older complete turns are summarised and the current request continues automatically on the compacted history. If summarising fails, old tool outputs and old turns are trimmed safely so the request can still proceed.\n");
        let budget_note = if self.config.context_tokens == 0 {
            let headroom = self.config.automatic_headroom();
            if self.config.profile == TokenProfile::Economy {
                format!(
                    " (economy profile: 50% of the {} window; budget {} minus {} headroom = {} trigger)",
                    format_context_amount(window),
                    format_context_amount(budget),
                    format_context_amount(headroom),
                    format_context_amount(threshold)
                )
            } else {
                format!(
                    " (automatic: {} window minus {} headroom = {} trigger)",
                    format_context_amount(window),
                    format_context_amount(headroom),
                    format_context_amount(threshold)
                )
            }
        } else {
            format!(
                " (explicit `context_tokens` override; trigger at 95% of budget = {})",
                format_context_amount(threshold)
            )
        };
        out.push_str(&format!(
            "- Context window: {} tokens ({} / `{}`). Auto-compaction budget: {} tokens{}.\n",
            format_context_amount(window),
            provider_label(self.config.provider, self.config.opencode_plan),
            self.config.model,
            format_context_amount(budget),
            budget_note
        ));
        out.push_str("- Change an explicit budget with `aster config set context_tokens <n>`; set it to `0` to return to automatic model-window context. `/profile economy` halves the effective budget and `/profile quality` restores the full window.\n");
        out.push_str("\n## Largest messages\n\n");
        let mut ranked: Vec<(usize, usize)> = self
            .session
            .messages
            .iter()
            .enumerate()
            .map(|(index, message)| (message.estimated_tokens(), index))
            .collect();
        ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        if ranked.is_empty() {
            out.push_str("(no messages yet)\n");
        } else {
            for (tokens, index) in ranked.into_iter().take(5) {
                let message = &self.session.messages[index];
                let role = match message.role.as_str() {
                    "user" => "user",
                    "assistant" => "assistant",
                    "tool" => "tool result",
                    other => other,
                };
                let preview_source = message
                    .content
                    .as_deref()
                    .filter(|text| !text.trim().is_empty())
                    .or(message.reasoning_content.as_deref())
                    .unwrap_or("");
                let preview = if preview_source.is_empty() {
                    message
                        .tool_calls
                        .first()
                        .map(|call| format!("{} {}", call.name, call.arguments))
                        .unwrap_or_default()
                } else {
                    preview_source.to_owned()
                };
                out.push_str(&format!(
                    "- **{role} #{index}** · ~{} tokens · {}\n",
                    format_context_amount(tokens),
                    short_inline(&preview, 90)
                ));
            }
        }
        out.push_str("\nTip: `/compact` summarises earlier turns now; `/status` shows usage, cost, plan, and changed files.\n");
        out
    }

    pub fn open_model_picker(&mut self) {
        let choices = bundled_choices();
        let selected = choices
            .iter()
            .position(|choice| {
                choice.provider == self.config.provider
                    && choice.id == self.config.model
                    && (choice.provider == ProviderKind::DeepSeek
                        || choice.plan == self.config.opencode_plan)
            })
            .unwrap_or(0);
        self.overlay = Some(Overlay::Models {
            choices,
            selected,
            filter: String::new(),
        });
    }

    fn apply_model_choice(&mut self, choice: ModelChoice) {
        self.config.provider = choice.provider;
        self.config.opencode_plan = choice.plan;
        self.config.model = choice.id.clone();
        self.session.provider = choice.provider;
        self.session.opencode_plan = choice.plan;
        self.session.model = choice.id.clone();
        self.persist_config();
        let message = if choice.group == "OpenCode Free" {
            format!(
                "Model: {} · {} (limited-time free promo; OpenCode app/region limits & data policy apply)",
                choice.name, choice.group
            )
        } else {
            format!("Model: {} · {}", choice.name, choice.group)
        };
        self.toast(ToastLevel::Info, message);
    }

    fn set_model_direct(&mut self, id: &str) {
        match self.config.set("model", id) {
            Ok(_) => {
                let free = crate::models::is_free_model(&self.config.model);
                let mut switched_plan = false;
                if free
                    && self.config.provider == ProviderKind::OpenCode
                    && self.config.opencode_plan != OpenCodePlan::Payg
                {
                    self.config.opencode_plan = OpenCodePlan::Payg;
                    switched_plan = true;
                }
                self.session.provider = self.config.provider;
                self.session.opencode_plan = self.config.opencode_plan;
                self.session.model = self.config.model.clone();
                self.persist_config();
                let message = if self.config.provider != ProviderKind::OpenCode && free {
                    format!(
                        "Model set to {} (free OpenCode models need `/provider opencode payg`)",
                        self.config.model
                    )
                } else if switched_plan {
                    format!(
                        "Model set to {} · OpenCode plan switched to pay-as-you-go for free models (limited promo; see /free)",
                        self.config.model
                    )
                } else if free {
                    format!(
                        "Model set to {} (limited-time free promo; OpenCode app/region limits & data policy apply)",
                        self.config.model
                    )
                } else {
                    format!("Model set to {}", self.config.model)
                };
                self.toast(ToastLevel::Info, message);
            }
            Err(error) => self.toast(ToastLevel::Error, error.to_string()),
        }
    }

    fn set_provider_command(&mut self, argument: &str) {
        let mut parts = argument.split_whitespace();
        let Some(provider_raw) = parts.next() else {
            return;
        };
        let provider = match ProviderKind::parse(provider_raw) {
            Ok(provider) => provider,
            Err(error) => {
                self.toast(ToastLevel::Error, error.to_string());
                return;
            }
        };
        let mut plan = self.config.opencode_plan;
        if let Some(plan_raw) = parts.next() {
            match OpenCodePlan::parse(plan_raw) {
                Ok(parsed) => plan = parsed,
                Err(error) => {
                    self.toast(ToastLevel::Error, error.to_string());
                    return;
                }
            }
        }
        let provider_changed = provider != self.config.provider;
        self.config.provider = provider;
        if provider == ProviderKind::OpenCode {
            self.config.opencode_plan = plan;
        }
        if provider_changed {
            self.config.model = provider.default_model().to_owned();
        }
        self.session.provider = self.config.provider;
        self.session.opencode_plan = self.config.opencode_plan;
        self.session.model = self.config.model.clone();
        self.persist_config();
        self.toast(
            ToastLevel::Info,
            format!(
                "Provider: {} · {}",
                provider_label(self.config.provider, self.config.opencode_plan),
                self.config.model
            ),
        );
    }

    fn open_session_picker(&mut self) {
        let store = SessionStore::new(&self.paths.sessions_dir);
        match store.list() {
            Ok(sessions) => {
                let selected = 0;
                self.overlay = Some(Overlay::Sessions { sessions, selected });
            }
            Err(error) => self.toast(ToastLevel::Error, error.to_string()),
        }
    }

    pub fn resume_session(&mut self, spec: &str) {
        let store = SessionStore::new(&self.paths.sessions_dir);
        match store.resolve(spec) {
            Ok(session) => {
                let id = session.id.clone();
                if let Some(existing) = self.tabs.iter().position(|tab| tab.session.id == id) {
                    if existing != self.active_tab {
                        self.switch_tab(existing);
                    } else {
                        self.overlay = None;
                    }
                    self.overlay = None;
                    self.toast(
                        ToastLevel::Info,
                        format!("Resumed {id} · tab {}", existing + 1),
                    );
                } else if self.is_pristine_tab() {
                    self.replace_active_session(session, true);
                    self.toast(ToastLevel::Info, format!("Resumed {id}."));
                } else if self.open_tab(session, true) {
                    self.toast(
                        ToastLevel::Info,
                        format!("Resumed {id} · tab {}", self.active_tab + 1),
                    );
                }
            }
            Err(error) => self.toast(ToastLevel::Error, error.to_string()),
        }
    }

    fn open_key_input(&mut self, provider: ProviderKind, error: Option<String>) {
        self.overlay = Some(Overlay::KeyInput {
            provider,
            value: String::new(),
            error,
        });
    }

    fn status_markdown(&self) -> String {
        let mut out = String::from("# Session status\n\n");
        out.push_str(&format!(
            "- **Provider** {}\n- **Model** `{}`\n",
            provider_label(self.config.provider, self.config.opencode_plan),
            self.config.model
        ));
        let base = self
            .config
            .base_url_for(self.config.provider, self.config.opencode_plan);
        match resolve_endpoint(self.config.provider, self.config.opencode_plan, base) {
            Ok(endpoint) => out.push_str(&format!("- **Endpoint** `{}`\n", endpoint.chat_url)),
            Err(error) => out.push_str(&format!("- **Endpoint** invalid: {error}\n")),
        }
        out.push_str(&format!(
            "- **Mode** {} ({}) · **Thinking** {} · **Effort** {} (effective `{}`; supported: {})\n",
            self.config.mode.label(),
            self.config.mode.description(),
            self.config.thinking,
            self.config.effort,
            self.config.think_display_label(),
            self.config.think_supported_summary()
        ));
        out.push_str(&format!(
            "- **Token profile** {} — {}; effective limits: context budget {}, tool output {} chars, max steps {}\n",
            self.config.profile.as_str(),
            self.config.profile.description(),
            format_context_amount(self.config.context_budget()),
            self.config.effective_max_tool_output(),
            self.config.effective_max_steps()
        ));
        out.push_str(&format!(
            "- **Theme** {} (`{}`)\n",
            self.theme.display_name, self.theme.id
        ));
        out.push_str(&format!(
            "- **Workspace** `{}`\n- **Session** `{}`\n",
            self.workspace.display(),
            self.session.id
        ));
        if let Some(parent) = &self.session.parent_id {
            out.push_str(&format!("- **Forked from** `{parent}`\n"));
        }
        out.push_str(&format!(
            "- **Context** {} · {} / {} tokens in the {} window (last prompt {}, local estimate {}, auto-compact at {}) — see `/context`\n",
            self.context_percent_label(),
            format_context_amount(self.context_estimate),
            format_context_amount(self.context_window()),
            format_context_amount(self.context_window()),
            if self.session.last_prompt_tokens > 0 {
                format_context_amount(self.session.last_prompt_tokens as usize)
            } else {
                "n/a".to_owned()
            },
            format_context_amount(self.context_local_estimate),
            format_context_amount(self.config.compaction_threshold()),
        ));
        let usage = &self.session.usage;
        out.push_str(&format!(
            "- **Usage** {} request(s) · input {} · output {} · cached {} · reasoning {}\n",
            usage.requests,
            format_tokens(usage.usage.input_tokens),
            format_tokens(usage.usage.output_tokens),
            format_tokens(usage.usage.cached_tokens),
            format_tokens(usage.usage.reasoning_tokens)
        ));
        if let Some(cost) = usage.usage.cost_usd {
            out.push_str(&format!(
                "- **Cost** ${cost:.4}{}\n",
                usage
                    .usage
                    .billing_source
                    .as_ref()
                    .map_or(String::new(), |source| format!(" ({source})"))
            ));
        }
        if self.session.summary.is_some() {
            out.push_str("\n## Compacted summary\n\n");
            out.push_str(self.session.summary.as_deref().unwrap_or(""));
            out.push('\n');
        }
        if !self.session.plan.is_empty() {
            out.push_str("\n## Plan\n\n");
            for step in &self.session.plan {
                let mark = match step.status {
                    PlanStatus::Pending => "[ ]",
                    PlanStatus::InProgress => "[~]",
                    PlanStatus::Completed => "[x]",
                };
                out.push_str(&format!("- {mark} {}\n", step.step));
            }
        }
        out.push_str("\n## Changes\n\n");
        out.push_str(&diff_markdown(&self.session));
        out
    }
}

// ---------------------------------------------------------------------------
// Pure helpers (also used by the renderer and tests)
// ---------------------------------------------------------------------------

/// Draw a compact context-usage bar from permille (0..=1000). Filled cells
/// use ceiling rounding so any non-zero usage is visible.
pub fn context_bar_permille(permille: usize, width: usize, ascii: bool) -> String {
    let width = width.max(1);
    let clamped = permille.min(1000);
    let filled = if clamped == 0 {
        0
    } else {
        (clamped * width).div_ceil(1000).min(width)
    };
    let (full, empty) = if ascii { ('#', '-') } else { ('█', '░') };
    let mut out = String::new();
    for index in 0..width {
        out.push(if index < filled { full } else { empty });
    }
    out
}

/// Draw a context-usage bar from a whole percentage.
pub fn context_bar_text(percent: usize, width: usize, ascii: bool) -> String {
    context_bar_permille(percent.saturating_mul(10), width, ascii)
}

/// Percentage label for a token count relative to a context window. Small
/// values keep precision (0.21%, <0.01%) instead of rounding to 0%.
pub fn format_context_percent(used: usize, window: usize) -> String {
    let window = window.max(1);
    if used == 0 {
        return "0%".to_owned();
    }
    let ratio = used as f64 * 100.0 / window as f64;
    if ratio < 0.01 {
        "<0.01%".to_owned()
    } else if ratio < 1.0 {
        format!("{ratio:.2}%")
    } else if ratio < 10.0 {
        format!("{ratio:.1}%")
    } else {
        format!("{ratio:.0}%")
    }
}

/// Compact token count for context meters, e.g. `1M`, `460k`, `12k`, `1.5k`.
pub fn format_context_amount(tokens: usize) -> String {
    if tokens >= 1_000_000 {
        if tokens.is_multiple_of(1_000_000) {
            format!("{}M", tokens / 1_000_000)
        } else {
            format!("{:.2}M", tokens as f64 / 1_000_000.0)
        }
    } else if tokens >= 10_000 {
        format!("{:.0}k", tokens as f64 / 1_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}k", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

pub fn compact_workspace_label(workspace: &Path) -> String {
    let text = workspace.to_string_lossy();
    if let Some(home) = std::env::var_os("HOME").and_then(|home| home.into_string().ok()) {
        if let Some(rest) = text.strip_prefix(&home) {
            if rest.is_empty() {
                return "~".to_owned();
            }
            if rest.starts_with('/') {
                return format!("~{rest}");
            }
        }
    }
    text.into_owned()
}

pub fn provider_label(provider: ProviderKind, plan: OpenCodePlan) -> String {
    match (provider, plan) {
        (ProviderKind::DeepSeek, _) => "DeepSeek".to_owned(),
        (ProviderKind::OpenCode, OpenCodePlan::Go) => "OpenCode Go".to_owned(),
        (ProviderKind::OpenCode, OpenCodePlan::Payg) => "OpenCode PAYG".to_owned(),
    }
}

pub fn format_tokens(count: u64) -> String {
    if count >= 1_000_000 {
        format!("{:.1}M", count as f64 / 1_000_000.0)
    } else if count >= 10_000 {
        format!("{:.0}k", count as f64 / 1_000.0)
    } else if count >= 1_000 {
        format!("{:.1}k", count as f64 / 1_000.0)
    } else {
        count.to_string()
    }
}

/// Build the initial transcript for a session, including a short notice when
/// the session carries a compacted summary.
pub fn initial_blocks_for(session: &Session) -> Vec<Block> {
    let mut blocks = blocks_from_session(session);
    if session.summary.is_some() {
        blocks.insert(
            0,
            Block::Notice {
                level: NoticeLevel::Info,
                text: "Earlier turns were compacted into a summary for the model. Use /status or /context to inspect it."
                    .to_owned(),
            },
        );
    }
    blocks
}

/// Map persisted messages to display blocks.
pub fn blocks_from_session(session: &Session) -> Vec<Block> {
    use std::collections::HashMap;
    let mut blocks: Vec<Block> = Vec::new();
    let mut tool_positions: HashMap<String, (usize, usize)> = HashMap::new();
    for (message_index, message) in session.messages.iter().enumerate() {
        match message.role.as_str() {
            "user" => {
                blocks.push(Block::User {
                    text: message.content.clone().unwrap_or_default(),
                });
            }
            "assistant" => {
                let content = message.content.clone().unwrap_or_default();
                let reasoning = message.reasoning_content.clone().unwrap_or_default();
                let tool_calls: Vec<ToolCallView> = message
                    .tool_calls
                    .iter()
                    .enumerate()
                    .map(|(index, call)| {
                        tool_positions.insert(call.id.clone(), (blocks.len(), index));
                        ToolCallView {
                            id: call.id.clone(),
                            name: call.name.clone(),
                            summary: call_summary(call),
                            status: ToolStatus::Pending,
                            detail: None,
                            duration_ms: 0,
                            change: None,
                        }
                    })
                    .collect();
                if content.trim().is_empty() && reasoning.trim().is_empty() && tool_calls.is_empty()
                {
                    continue;
                }
                blocks.push(Block::Assistant(AssistantBlock {
                    key: format!("{}:msg:{}", session.id, message_index),
                    content,
                    reasoning,
                    tool_calls,
                    streaming: false,
                }));
            }
            "tool" => {
                let Some(call_id) = message.tool_call_id.as_deref() else {
                    continue;
                };
                let Some((block_index, call_index)) = tool_positions.remove(call_id) else {
                    continue;
                };
                let output = message.content.clone().unwrap_or_default();
                if let Some(Block::Assistant(assistant)) = blocks.get_mut(block_index) {
                    if let Some(view) = assistant.tool_calls.get_mut(call_index) {
                        view.status = infer_tool_status(&view.name, &output);
                        view.detail = Some(truncate_chars(&output, 4000));
                    }
                }
            }
            _ => {}
        }
    }
    blocks
}

fn infer_tool_status(tool_name: &str, output: &str) -> ToolStatus {
    if output.starts_with("The user denied this tool call") {
        return ToolStatus::Denied;
    }
    if output.contains("cancelled by the user") {
        return ToolStatus::Cancelled;
    }
    if tool_name == "run_command" {
        if let Some(line) = output.lines().find(|line| line.starts_with("exit_code:")) {
            let code = line.trim_start_matches("exit_code:").trim();
            return if code == "0" && !output.contains("timed out") && !output.contains("was killed")
            {
                ToolStatus::Ok
            } else {
                ToolStatus::Error
            };
        }
    }
    if output.starts_with("Error:") || output.starts_with("Blocked by command safety policy") {
        ToolStatus::Error
    } else {
        ToolStatus::Ok
    }
}

/// Indices into `choices` matching a case-insensitive filter.
pub fn filtered_model_indices(choices: &[ModelChoice], filter: &str) -> Vec<usize> {
    let needle = filter.trim().to_ascii_lowercase();
    choices
        .iter()
        .enumerate()
        .filter(|(_, choice)| {
            needle.is_empty()
                || choice.id.to_ascii_lowercase().contains(&needle)
                || choice.name.to_ascii_lowercase().contains(&needle)
                || choice.group.to_ascii_lowercase().contains(&needle)
                || choice.note.to_ascii_lowercase().contains(&needle)
        })
        .map(|(index, _)| index)
        .collect()
}

pub fn diff_markdown(session: &Session) -> String {
    if session.changes.is_empty() {
        return "No files changed in this session yet.".to_owned();
    }
    let mut out = String::new();
    for change in &session.changes {
        out.push_str(&format!(
            "- `{}` — +{} -{} ({})\n",
            change.path, change.added, change.removed, change.kind
        ));
    }
    out
}

/// Build the `/free` listing from the bundled snapshot plus a clear note
/// about OpenCode's free-tier access and privacy caveats.
pub fn free_models_markdown() -> String {
    let mut out = String::from("# OpenCode free models\n\n");
    out.push_str("Snapshot of the public OpenCode catalogue (2026-12-19). Free promotions are limited-time offers: models, regions, daily limits, and data policies change. Run `aster models --refresh` to see today's live catalogue.\n\n");
    out.push_str("**Access caveat:** OpenCode's documentation says free-tier chat models are served only inside the official OpenCode client; other clients (including Aster) normally receive HTTP 403 or 429 even with an API key. The ids below are listed and selectable with `/model` in case your account or key is accepted; if the gateway refuses them, choose a paid OpenCode model or a Go model.\n\n");
    out.push_str("## Chat models\n\n");
    for preset in crate::models::OPENCODE_FREE_MODELS {
        out.push_str(&format!(
            "- **{}** (`{}`) — {} context · think: {} · {}\n",
            preset.name,
            preset.id,
            format_context_amount(preset.context as usize),
            preset.reasoning.think_details(),
            preset.note
        ));
    }
    out.push_str("\n## Not usable for chat\n\n");
    for preset in crate::models::OPENCODE_FREE_NON_CHAT {
        out.push_str(&format!(
            "- **{}** (`{}`) — {}\n",
            preset.name, preset.id, preset.note
        ));
    }
    out.push_str("\n## Configure\n\n");
    out.push_str("- Select one with `/model` (group **OpenCode Free**) or `/model <id>`; choosing a free id switches OpenCode to the pay-as-you-go endpoint where free models are listed.\n");
    out.push_str("- Show or change the thinking strength with `/think` and `/think <auto|off|low|high|max|...>`; only levels listed for the current model are accepted.\n");
    out.push_str(
        "- Token profile (`/profile economy|normal|quality`) works with these models too.\n",
    );
    out.push_str("\n**Privacy:** some free promotions explicitly log or use requests to improve the model (see each note). Do not send confidential data to those models.\n");
    out
}

pub fn help_markdown() -> &'static str {
    "# Aster help\n\n\
## Keys\n\
- `Tab` toggle **BUILD** (auto tools) and **PLAN** (read-only) · in the slash popup, `Tab` completes the highlighted command\n\
- `/` opens slash-command guidance · `↑`/`↓` select · `Enter` run the highlighted command · `Esc` dismiss\n\
- `Enter` send · `Ctrl+J` or `Alt+Enter` newline · `Ctrl+C` clear input, cancel, or quit\n\
- `Esc` cancel the running turn · in legacy ASK mode: `y` allow once · `a` allow that tool for this turn · `n`/`Esc` deny\n\
- `PgUp` / `PgDn` scroll the transcript · `Ctrl+Home` / `Ctrl+End` jump to top / live tail · `Ctrl+B` toggle the sidebar\n\
- While the agent streams output, scrolling up pins the viewport to the same lines; new output never pushes it down. Scroll back to the bottom, press `Ctrl+End`, or click the floating `↓ Jump to latest` button to resume following the live output\n\
- `Ctrl+T` new session tab · `Ctrl+N` / `Ctrl+P` next / previous tab · clicking tabs and `+ New` works too\n\
- `↑` / `↓` browse input history for single-line input\n\
- `Ctrl+U` delete to line start · `Ctrl+K` delete to line end · `Ctrl+W` delete previous word\n\
- **Mouse** — wheel scrolls history or overlays (scrolling up during a live stream anchors the view; click `↓ Jump to latest` in the transcript to jump to the current output and resume auto-follow); click thinking labels, tool rows, the mode badge, sidebar section headers, tabs, and overlay rows; in macOS Terminal hold Option while dragging to select text\n\n\
## Commands\n\
- `/model [id]` pick a model (DeepSeek, OpenCode Go, OpenCode pay-as-you-go, OpenCode Free) or set an id\n\
- `/provider <deepseek|opencode> [go|payg]` switch provider or OpenCode plan\n\
- `/theme [name]` preview and switch built-in themes (One Atom Dark, One Light, GitHub, Catppuccin, Tokyo Night, Dracula, Nord, Gruvbox, Rosé Pine, Monokai)\n\
- `/mode [build|plan|ask]` show or set the mode; `/plan` and `/build` switch directly\n\
- `/profile [normal|economy|quality]` show or set the token profile: **normal** (default, no badge), **economy** (save tokens, lower quality), **quality** (higher quality, more tokens); non-normal profiles show a badge in the input title\n\
- `/think [auto|off|minimal|low|medium|high|xhigh|max]` show the current thinking strength and supported levels for the active model, or set it (model-aware; DeepSeek aliases map to low/high/max)\n\
- `/free` list OpenCode free models with their supported thinking strengths and caveats\n\
- `/context` monitor context usage, provider-reported tokens, local breakdown, auto-compaction threshold, and largest messages\n\
- `/compact` summarise earlier turns to free context\n\
- `/new [title]` open a fresh session in a new tab · `/fork [title]` branch this conversation into a new tab\n\
- `/tab [n|next|prev]` list or switch tabs · `/close` close the current tab (saved sessions stay on disk)\n\
- `/rename <title>` rename this session · `/sessions` resume a saved session in a tab · `/resume <id|latest>`\n\
- `/export [path]` export this session as Markdown inside the workspace\n\
- `/init` ask Aster to analyse the project and write AGENTS.md (BUILD mode)\n\
- `/status` session, mode, theme, usage, plan, and changes · `/diff` changed files\n\
- `/retry` retry the last request · `/reasoning` show or hide reasoning\n\
- `/connect` enter and store an API key (masked, mode 0600)\n\
- `/help` this page · `/quit` exit\n\n\
## Modes\n\
- **BUILD** (default) — every tool is approved automatically so Aster can edit files and run commands without interrupting you. Tools stay confined to the workspace, `.git` is off-limits, and shell commands run in the macOS Seatbelt sandbox.\n\
- **PLAN** — read-only planning; mutation tools are neither offered nor executed.\n\
- **ASK** (optional, `--ask` or `mode = \"ask\"`) — edits and shell commands ask for approval first.\n\n\
## Safety\n\
- File tools are confined to the workspace; `.git` internals are off-limits and symlink escapes are blocked\n\
- Shell commands lose secret environment variables, run in their own process group with a timeout, and are sandboxed on macOS\n\
- API keys live in environment variables or `auth.toml` (mode 0600) and are never written to sessions"
}

/// Human-friendly status line while a turn is running.
pub fn active_status_text(app: &App) -> String {
    let Some(active) = &app.active else {
        return String::new();
    };
    let elapsed = active.started.elapsed().as_secs_f64();
    if active.cancelling {
        return format!("Cancelling… {elapsed:.1}s");
    }
    let waiting = active.last_activity.elapsed() >= Duration::from_millis(350);
    match active.kind {
        TurnKind::Compact => format!("Compacting context… {elapsed:.1}s"),
        TurnKind::Chat => {
            if app.pending_approval.is_some() {
                "Waiting for your approval…".to_owned()
            } else if waiting {
                let step = if active.step > 0 {
                    format!(" · step {}", active.step)
                } else {
                    String::new()
                };
                format!("Working… {elapsed:.1}s{step}")
            } else {
                let step = if active.step > 0 {
                    format!(" · step {}", active.step)
                } else {
                    String::new()
                };
                format!("Receiving… {elapsed:.1}s{step}")
            }
        }
    }
}

/// Approximate age label for tests and pickers.
pub fn age_label(updated_at: u64) -> String {
    format_age(updated_at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{ChatMessage, ToolCall};
    use crate::config::{Effort, ThinkingMode};

    #[test]
    fn formats_tokens_and_labels() {
        assert_eq!(format_tokens(999), "999");
        assert_eq!(format_tokens(1_500), "1.5k");
        assert_eq!(format_tokens(12_300), "12k");
        assert_eq!(format_tokens(1_200_000), "1.2M");
        assert_eq!(
            provider_label(ProviderKind::DeepSeek, OpenCodePlan::Go),
            "DeepSeek"
        );
        assert_eq!(
            provider_label(ProviderKind::OpenCode, OpenCodePlan::Go),
            "OpenCode Go"
        );
        assert_eq!(
            provider_label(ProviderKind::OpenCode, OpenCodePlan::Payg),
            "OpenCode PAYG"
        );
    }

    #[test]
    fn model_filter_matches_id_name_group_and_note() {
        let choices = bundled_choices();
        let by_id = filtered_model_indices(&choices, "deepseek-v4-pro");
        assert!(by_id
            .iter()
            .all(|&i| choices[i].id.contains("deepseek-v4-pro")));
        let by_group = filtered_model_indices(&choices, "pay-as-you-go");
        assert!(by_group.len() >= 5);
        assert!(by_group
            .iter()
            .all(|&i| choices[i].plan == OpenCodePlan::Payg));
        let all = filtered_model_indices(&choices, "");
        assert_eq!(all.len(), choices.len());
        assert_eq!(
            filtered_model_indices(&choices, "zzzz-no-such-model"),
            Vec::<usize>::new()
        );
    }

    #[test]
    fn blocks_roundtrip_from_persisted_messages() {
        let mut session = Session::new(
            Path::new("/tmp/ws"),
            ProviderKind::DeepSeek,
            OpenCodePlan::Go,
            "deepseek-flash",
        );
        session.add_user("read the file");
        let call = ToolCall {
            id: "c1".to_owned(),
            name: "read_file".to_owned(),
            arguments: r#"{"path":"src/lib.rs"}"#.to_owned(),
        };
        session.add_assistant(ChatMessage::assistant(
            Some(String::new()),
            Some("thinking".to_owned()),
            vec![call],
        ));
        session
            .messages
            .push(ChatMessage::tool("c1", "1: pub fn main() {}"));
        session.add_assistant(ChatMessage::assistant(
            Some("Done.".to_owned()),
            Some("done thinking".to_owned()),
            vec![],
        ));
        let blocks = blocks_from_session(&session);
        assert_eq!(blocks.len(), 3);
        match &blocks[0] {
            Block::User { text } => assert_eq!(text, "read the file"),
            other => panic!("expected user, got {other:?}"),
        }
        match &blocks[1] {
            Block::Assistant(assistant) => {
                assert_eq!(assistant.tool_calls.len(), 1);
                assert_eq!(assistant.tool_calls[0].status, ToolStatus::Ok);
                assert_eq!(assistant.tool_calls[0].summary, "src/lib.rs");
                assert!(assistant.tool_calls[0]
                    .detail
                    .as_deref()
                    .unwrap()
                    .contains("pub fn main"));
            }
            other => panic!("expected assistant, got {other:?}"),
        }
        match &blocks[2] {
            Block::Assistant(assistant) => assert_eq!(assistant.content, "Done."),
            other => panic!("expected assistant, got {other:?}"),
        }
    }

    #[test]
    fn infers_tool_statuses_from_persisted_output() {
        assert_eq!(
            infer_tool_status("run_command", "$ ls\nexit_code: 0\nduration_ms: 2"),
            ToolStatus::Ok
        );
        assert_eq!(
            infer_tool_status("run_command", "$ ls\nexit_code: 2\nduration_ms: 2"),
            ToolStatus::Error
        );
        assert_eq!(
            infer_tool_status("read_file", "Error: missing"),
            ToolStatus::Error
        );
        assert_eq!(
            infer_tool_status("write_file", "The user denied this tool call."),
            ToolStatus::Denied
        );
        assert_eq!(infer_tool_status("read_file", "1: hi"), ToolStatus::Ok);
    }

    #[test]
    fn help_and_diff_markdown_are_stable() {
        assert!(help_markdown().contains("/model"));
        let session = Session::new(
            Path::new("/tmp/ws"),
            ProviderKind::OpenCode,
            OpenCodePlan::Go,
            "glm-5.3",
        );
        assert!(diff_markdown(&session).contains("No files changed"));
    }

    #[test]
    fn app_starts_with_welcome_state_and_handles_slash_commands() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::default();
        let paths = Paths::from_root(dir.path().join("home"));
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();
        let ws = std::fs::canonicalize(&ws_dir).unwrap();
        let mut app = App::new(config, paths, ws, None);
        assert!(app.blocks.is_empty());
        app.input.set_text("/help");
        app.start_turn();
        assert!(matches!(app.overlay, Some(Overlay::Help)));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.overlay.is_none());
        app.input.set_text("/mode readonly");
        app.start_turn();
        assert_eq!(app.config.mode, Mode::Plan);
        app.input.set_text("/unknown");
        app.start_turn();
        assert!(matches!(app.blocks.last(), Some(Block::Error { .. })));
    }

    #[test]
    fn model_picker_selection_updates_config_and_session() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::from_root(dir.path().join("home"));
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();
        let ws = std::fs::canonicalize(&ws_dir).unwrap();
        let mut app = App::new(Config::default(), paths, ws, None);
        app.open_model_picker();
        let Some(Overlay::Models {
            filter, selected, ..
        }) = &mut app.overlay
        else {
            panic!("expected model picker");
        };
        *filter = "deepseek-flash".to_owned();
        *selected = 0;
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.config.provider, ProviderKind::DeepSeek);
        assert_eq!(app.config.model, "deepseek-flash");
        assert_eq!(app.session.model, "deepseek-flash");
    }

    #[test]
    fn missing_key_opens_key_input_and_restores_pending_prompt_on_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::from_root(dir.path().join("home"));
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();
        let ws = std::fs::canonicalize(&ws_dir).unwrap();
        let config = Config {
            provider: ProviderKind::DeepSeek,
            model: "deepseek-flash".to_owned(),
            ..Config::default()
        };
        // Ensure the environment key is absent for this test.
        let previous = std::env::var_os("DEEPSEEK_API_KEY");
        std::env::remove_var("DEEPSEEK_API_KEY");
        let mut app = App::new(config, paths, ws, None);
        app.input.set_text("hello");
        app.start_turn();
        assert!(matches!(app.overlay, Some(Overlay::KeyInput { .. })));
        assert!(app.pending_submit.is_some());
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.overlay.is_none());
        assert!(app.pending_submit.is_none());
        if let Some(previous) = previous {
            std::env::set_var("DEEPSEEK_API_KEY", previous);
        }
    }
    fn new_test_app() -> (tempfile::TempDir, App) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::from_root(dir.path().join("home"));
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();
        let ws = std::fs::canonicalize(&ws_dir).unwrap();
        let app = App::new(Config::default(), paths, ws, None);
        (dir, app)
    }

    #[test]
    fn slash_guidance_filters_completes_and_executes_commands() {
        let (_dir, mut app) = new_test_app();
        app.input.set_text("/");
        let popup = app.slash_popup().unwrap();
        assert!(popup.matches.len() >= 20);
        assert_eq!(popup.selected, 0);

        // Down selects the second command; Enter runs it (model picker).
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(app.overlay, Some(Overlay::Models { .. })));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.overlay.is_none());

        // Filter by prefix and complete with Tab without executing.
        app.input.set_text("/he");
        let popup = app.slash_popup().unwrap();
        assert_eq!(popup.matches.len(), 1);
        assert_eq!(popup.matches[0].name, "help");
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.input.text(), "/help");
        assert!(app.slash_popup().is_none());
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(app.overlay, Some(Overlay::Help)));

        // Info commands run with a single Enter from the popup.
        app.overlay = None;
        app.input.set_text("/sta");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        match &app.overlay {
            Some(Overlay::Info { title, .. }) => assert_eq!(title, "Session status"),
            other => panic!("expected status overlay, got {}", other.is_some()),
        }
        app.overlay = None;

        // Esc dismisses the evidence-free popup first, then clears input.
        app.input.set_text("/th");
        assert!(app.slash_popup().is_some());
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.slash_popup().is_none());
        assert_eq!(app.input.text(), "/th");
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.input.is_empty());

        // Commands that need arguments are completed with a trailing space.
        app.input.set_text("/ren");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.input.text(), "/rename ");
        assert!(app.overlay.is_none());
        app.input.set_text("/rename My branch");
        app.start_turn();
        assert_eq!(app.session.title.as_deref(), Some("My branch"));
    }

    #[test]
    fn tab_toggles_build_and_plan_and_persists_the_mode() {
        let (_dir, mut app) = new_test_app();
        assert_eq!(app.config.mode, Mode::Build);
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.config.mode, Mode::Plan);
        let saved = std::fs::read_to_string(&app.paths.config_file).unwrap();
        assert!(saved.contains("mode = \"plan\""), "{saved}");
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.config.mode, Mode::Build);

        // Tab is ignored (with a warning) while a turn is running.
        let cancel = Arc::new(AtomicBool::new(false));
        let (_tx, rx) = mpsc::channel();
        app.active = Some(ActiveTurn {
            rx,
            cancel,
            started: Instant::now(),
            last_activity: Instant::now(),
            step: 0,
            kind: TurnKind::Chat,
            cancelling: false,
            worker: None,
            notices: Vec::new(),
            input_backup: None,
        });
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.config.mode, Mode::Build);
        app.active = None;
    }

    #[test]
    fn theme_picker_previews_live_commits_on_enter_and_reverts_on_escape() {
        let (_dir, mut app) = new_test_app();
        assert_eq!(app.config.theme, "one-atom-dark");
        assert_eq!(app.theme.id, "one-atom-dark");
        app.input.set_text("/theme");
        app.start_turn();
        assert!(matches!(
            app.overlay,
            Some(Overlay::Themes { selected: 0, .. })
        ));
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.theme.id, crate::theme::THEMES[1].id);
        assert_eq!(
            app.config.theme, "one-atom-dark",
            "preview must not persist yet"
        );
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.overlay.is_none());
        assert_eq!(app.config.theme, crate::theme::THEMES[1].id);
        assert_eq!(app.theme.id, crate::theme::THEMES[1].id);
        let saved = std::fs::read_to_string(&app.paths.config_file).unwrap();
        assert!(saved.contains(crate::theme::THEMES[1].id), "{saved}");

        // Reopen, preview another theme, then cancel: previous theme restored.
        app.input.set_text("/theme");
        app.start_turn();
        let before = app.theme.id;
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_ne!(app.theme.id, before);
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.overlay.is_none());
        assert_eq!(app.theme.id, before);
        assert_eq!(app.config.theme, before);

        // Direct command accepts display names.
        app.input.set_text("/theme Dracula");
        app.start_turn();
        assert_eq!(app.config.theme, "dracula");
        app.input.set_text("/theme no-such-theme");
        app.start_turn();
        assert_eq!(app.config.theme, "dracula");
        assert!(app.toast.as_ref().unwrap().text.contains("Unknown theme"));
    }

    #[test]
    fn fork_rename_export_and_context_commands_work() {
        use crate::api::ChatMessage;
        let (_dir, mut app) = new_test_app();
        app.session.add_user("explain the project");
        app.session.add_assistant(ChatMessage::assistant(
            Some("It is a small demo.".to_owned()),
            Some("looking at files".to_owned()),
            vec![],
        ));
        app.session.record_response_context(500_000, 0);
        app.blocks = blocks_from_session(&app.session);
        app.update_context_estimate();
        assert_eq!(
            app.config.context_tokens, 0,
            "automatic 1M context by default"
        );
        assert_eq!(app.context_window(), 1_000_000);
        assert_eq!(app.config.compaction_threshold(), 950_000);
        assert_eq!(app.context_percent(), 50);
        assert_eq!(app.context_percent_label(), "50%");
        assert_eq!(app.context_estimate, 500_000);
        let original_id = app.session.id.clone();

        app.input.set_text("/fork Branch B");
        app.start_turn();
        assert_ne!(app.session.id, original_id);
        assert_eq!(app.session.parent_id.as_deref(), Some(original_id.as_str()));
        assert_eq!(app.session.title.as_deref(), Some("Branch B"));
        assert_eq!(app.session.messages.len(), 2);
        assert_eq!(app.blocks.len(), 2);
        assert_eq!(app.session.last_prompt_tokens, 0);
        let store = SessionStore::new(&app.paths.sessions_dir);
        assert_eq!(
            store.load(&app.session.id).unwrap().title.as_deref(),
            Some("Branch B")
        );

        app.input.set_text("/rename Renamed branch");
        app.start_turn();
        assert_eq!(
            store.load(&app.session.id).unwrap().title.as_deref(),
            Some("Renamed branch")
        );

        app.input.set_text("/export notes/session.md");
        app.start_turn();
        let exported = app.workspace.join("notes/session.md");
        let text = std::fs::read_to_string(&exported).unwrap();
        assert!(text.starts_with("# Renamed branch"));
        assert!(text.contains("explain the project"));
        assert!(text.contains("It is a small demo."));

        app.session.record_response_context(500_000, 0);
        app.update_context_estimate();
        app.input.set_text("/context");
        app.start_turn();
        match &app.overlay {
            Some(Overlay::Info { title, body, .. }) => {
                assert_eq!(title, "Context monitor");
                assert!(body.contains("Context monitor"));
                assert!(body.contains("Provider-reported last reply"));
                assert!(body.contains("500k"));
                assert!(body.contains("Largest messages"));
                assert!(body.contains("Auto-compaction"));
                assert!(body.contains("Triggers at 950k tokens"));
                assert!(body.contains("Context window: 1M tokens (OpenCode Go"));
                assert!(body.contains("automatic: 1M window minus 50k headroom = 950k trigger"));
            }
            _ => panic!("expected context overlay"),
        }
        app.overlay = None;

        // /plan and /build switch modes; /new clears the transcript.
        app.input.set_text("/plan");
        app.start_turn();
        assert_eq!(app.config.mode, Mode::Plan);
        app.input.set_text("/build");
        app.start_turn();
        assert_eq!(app.config.mode, Mode::Build);
        app.input.set_text("/new Fresh start");
        app.start_turn();
        assert_eq!(app.session.messages, Vec::new());
        assert!(app.blocks.is_empty());
        assert_eq!(app.session.title.as_deref(), Some("Fresh start"));
    }

    #[test]
    fn context_helpers_render_bars_and_amounts() {
        assert_eq!(context_bar_text(0, 8, false), "░░░░░░░░");
        assert_eq!(context_bar_text(100, 8, false), "████████");
        assert_eq!(context_bar_text(50, 8, false), "████░░░░");
        assert_eq!(context_bar_text(1, 8, false), "█░░░░░░░");
        assert_eq!(context_bar_text(50, 4, true), "##--");
        assert_eq!(format_context_amount(0), "0");
        assert_eq!(format_context_amount(950), "950");
        assert_eq!(format_context_amount(1_500), "1.5k");
        assert_eq!(format_context_amount(12_000), "12k");
        assert_eq!(format_context_amount(1_000_000), "1M");
        assert_eq!(format_context_amount(1_050_000), "1.05M");
        assert_eq!(format_context_percent(0, 1_000_000), "0%");
        assert_eq!(format_context_percent(50, 1_000_000), "<0.01%");
        assert_eq!(format_context_percent(2_100, 1_000_000), "0.21%");
        assert_eq!(format_context_percent(500_000, 1_000_000), "50%");
        assert_eq!(format_context_percent(950_000, 1_000_000), "95%");
    }

    #[test]
    fn measured_context_baseline_stays_precise_on_the_1m_window() {
        let (_dir, mut app) = new_test_app();
        app.session.add_user("hello");
        app.session
            .add_assistant(ChatMessage::assistant(Some("hi".to_owned()), None, vec![]));
        app.session.record_response_context(2_100, 0);
        app.update_context_estimate();
        assert_eq!(app.context_estimate, 2_100);
        assert_eq!(app.context_window(), 1_000_000);
        assert_eq!(app.context_percent(), 0);
        assert_eq!(app.context_percent_label(), "0.21%");
        assert_eq!(app.context_budget_percent(), 0);

        // Appending a new user message adds its estimate on top of the
        // provider-reported baseline instead of discarding it.
        app.session.add_user("second question with some words");
        app.update_context_estimate();
        let appended = app.session.messages.last().unwrap().estimated_tokens();
        assert_eq!(app.context_estimate, 2_100 + appended);
        assert!(app.context_percent_label().ends_with('%'));
    }

    #[test]
    fn session_tabs_preserve_drafts_and_handle_new_switch_close_shortcuts() {
        let (_dir, mut app) = new_test_app();
        app.session.add_user("first question");
        app.session.add_assistant(ChatMessage::assistant(
            Some("first answer".to_owned()),
            None,
            vec![],
        ));
        app.blocks = blocks_from_session(&app.session);
        app.input.set_text("draft one");

        app.new_tab(Some("Second"));
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.active_tab, 1);
        assert_eq!(app.session.title.as_deref(), Some("Second"));
        assert!(app.input.is_empty());
        app.session.add_user("second question");
        app.input.set_text("draft two");

        // Switching tabs swaps sessions, transcripts, and input drafts.
        app.switch_tab(0);
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.input.text(), "draft one");
        assert_eq!(app.session.messages.len(), 2);
        assert!(matches!(
            app.blocks.first(),
            Some(Block::User { text }) if text == "first question"
        ));
        app.switch_tab(1);
        assert_eq!(app.active_tab, 1);
        assert_eq!(app.input.text(), "draft two");
        assert_eq!(app.session.messages.len(), 1);
        assert_eq!(
            app.session.messages[0].content.as_deref(),
            Some("second question")
        );

        // /tab switches by number and by relative direction.
        app.input.set_text("/tab 1");
        app.start_turn();
        assert_eq!(app.active_tab, 0);
        app.input.set_text("/tab next");
        app.start_turn();
        assert_eq!(app.active_tab, 1);
        app.input.set_text("/tab prev");
        app.start_turn();
        assert_eq!(app.active_tab, 0);
        app.input.set_text("/tab 9");
        app.start_turn();
        assert!(app.toast.as_ref().unwrap().text.contains("No tab 9"));
        app.input.set_text("/tab");
        app.start_turn();
        assert!(app.toast.as_ref().unwrap().text.contains("Tab 1 of 2"));

        // Keyboard shortcuts: Ctrl+N / Ctrl+P cycle, Ctrl+T opens a new tab.
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL));
        assert_eq!(app.active_tab, 1);
        app.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL));
        assert_eq!(app.active_tab, 0);
        app.handle_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL));
        assert_eq!(app.tabs.len(), 3);
        assert_eq!(app.active_tab, 2);

        // /close closes the active tab and returns to the previous one.
        app.input.set_text("/close");
        app.start_turn();
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.active_tab, 1);
        assert_eq!(app.session.title.as_deref(), Some("Second"));

        // Closing an inactive tab keeps the active tab intact.
        app.close_tab(0);
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.session.title.as_deref(), Some("Second"));

        // Closing the last tab starts a fresh session in its place.
        app.close_tab(0);
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.session.messages, Vec::new());
        assert!(app.input.is_empty());
    }

    #[test]
    fn tabs_are_protected_while_an_agent_turn_is_running() {
        let (_dir, mut app) = new_test_app();
        app.new_tab(Some("Second"));
        let (_tx, rx) = mpsc::channel();
        app.active = Some(ActiveTurn {
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
            started: Instant::now(),
            last_activity: Instant::now(),
            step: 1,
            kind: TurnKind::Chat,
            cancelling: false,
            worker: None,
            notices: Vec::new(),
            input_backup: None,
        });
        let before_ids: Vec<String> = app.tabs.iter().map(|tab| tab.session.id.clone()).collect();
        app.new_tab(None);
        app.switch_tab(0);
        app.switch_relative(-1);
        app.close_tab(1);
        app.close_tab(0);
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.active_tab, 1);
        let after_ids: Vec<String> = app.tabs.iter().map(|tab| tab.session.id.clone()).collect();
        assert_eq!(before_ids, after_ids);
        assert!(app
            .toast
            .as_ref()
            .unwrap()
            .text
            .contains("Agent is running"));
        app.active = None;
    }

    #[test]
    fn resume_reuses_pristine_tab_opens_tabs_and_switches_existing_tabs() {
        let (_dir, mut app) = new_test_app();
        let store = SessionStore::new(&app.paths.sessions_dir);
        let workspace = app.workspace.clone();
        let mut a = Session::new(
            &workspace,
            ProviderKind::DeepSeek,
            OpenCodePlan::Go,
            "deepseek-flash",
        );
        a.add_user("alpha question");
        a.add_assistant(ChatMessage::assistant(
            Some("alpha answer".to_owned()),
            None,
            vec![],
        ));
        store.save(&mut a).unwrap();
        let mut b = Session::new(
            &workspace,
            ProviderKind::DeepSeek,
            OpenCodePlan::Go,
            "deepseek-flash",
        );
        b.add_user("beta question");
        store.save(&mut b).unwrap();

        // A pristine tab is replaced in place rather than duplicated.
        app.resume_session(&a.id);
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.session.id, a.id);
        assert_eq!(app.blocks.len(), 2);

        // Resuming another saved session from a non-empty tab opens a new tab.
        app.resume_session(&b.id);
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.active_tab, 1);
        assert_eq!(app.session.id, b.id);

        // Resuming a session already open in a tab switches to that tab.
        app.resume_session(&a.id);
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.session.id, a.id);

        // Forking keeps the original tab open and adds a new active tab.
        app.input.set_text("/fork Forked branch");
        app.start_turn();
        assert_eq!(app.tabs.len(), 3);
        assert_eq!(app.active_tab, 2);
        assert_ne!(app.session.id, a.id);
        assert_eq!(app.session.parent_id.as_deref(), Some(a.id.as_str()));
        assert_eq!(app.session.title.as_deref(), Some("Forked branch"));
        assert_eq!(app.tabs[0].session.id, a.id);
    }

    #[test]
    fn profile_slash_command_sets_profile_and_effective_limits() {
        let (_dir, mut app) = new_test_app();
        assert_eq!(app.config.profile, TokenProfile::Normal);

        app.input.set_text("/profile");
        app.start_turn();
        match &app.overlay {
            Some(Overlay::Info { title, body, .. }) => {
                assert_eq!(title, "Token profile");
                assert!(body.contains("normal"));
                assert!(body.contains("economy"));
                assert!(body.contains("quality"));
                assert!(body.contains("SAVE TOKENS"));
                assert!(body.contains("HIGH QUALITY"));
                assert!(body.contains("450k"));
            }
            _ => panic!("expected token profile overlay"),
        }
        app.overlay = None;

        app.input.set_text("/profile economy");
        app.start_turn();
        assert_eq!(app.config.profile, TokenProfile::Economy);
        assert!(app
            .toast
            .as_ref()
            .unwrap()
            .text
            .contains("Token profile: economy"));
        assert!(std::fs::read_to_string(&app.paths.config_file)
            .unwrap()
            .contains("profile = \"economy\""));
        let body = app.context_markdown();
        assert!(body.contains("Triggers at 450k tokens"), "{body}");
        assert!(
            body.contains("Auto-compaction budget: 500k tokens"),
            "{body}"
        );
        assert!(
            body.contains("economy profile: 50% of the 1M window"),
            "{body}"
        );
        assert!(body.contains("Token profile**: economy"), "{body}");

        app.input.set_text("/tokens quality");
        app.start_turn();
        assert_eq!(app.config.profile, TokenProfile::Quality);
        let body = app.context_markdown();
        assert!(body.contains("Triggers at 950k tokens"), "{body}");
        assert!(body.contains("Auto-compaction budget: 1M tokens"), "{body}");
        assert!(
            body.contains("automatic: 1M window minus 50k headroom = 950k trigger"),
            "{body}"
        );

        app.input.set_text("/spend normal");
        app.start_turn();
        assert_eq!(app.config.profile, TokenProfile::Normal);
        assert!(app.toast.as_ref().unwrap().text.contains("badge hidden"));

        app.input.set_text("/profile nonsense");
        app.start_turn();
        assert_eq!(app.config.profile, TokenProfile::Normal);
        assert!(app.toast.as_ref().unwrap().text.contains("invalid profile"));
    }

    #[test]
    fn think_slash_command_shows_and_sets_model_aware_levels() {
        let (_dir, mut app) = new_test_app();
        app.input.set_text("/think");
        app.start_turn();
        match &app.overlay {
            Some(Overlay::Info { title, body, .. }) => {
                assert_eq!(title, "Thinking strength");
                assert!(
                    body.contains("Configured: `auto` · effective: `auto`"),
                    "{body}"
                );
                assert!(
                    body.contains("Supported levels for this model: `auto/low/high/max`"),
                    "{body}"
                );
                assert!(body.contains("Token profile: `normal`"), "{body}");
            }
            _ => panic!("expected thinking overlay"),
        }
        app.overlay = None;

        app.input.set_text("/think high");
        app.start_turn();
        assert_eq!(app.config.thinking, ThinkingMode::On);
        assert_eq!(app.config.effort, Effort::High);
        assert!(app.toast.as_ref().unwrap().text.contains("Thinking: high"));
        let saved = std::fs::read_to_string(&app.paths.config_file).unwrap();
        assert!(saved.contains("thinking = \"on\""), "{saved}");
        assert!(saved.contains("effort = \"high\""), "{saved}");

        // Unsupported level is rejected and does not alter the setting.
        app.input.set_text("/think medium");
        app.start_turn();
        assert_eq!(app.config.effort, Effort::High);
        let toast = &app.toast.as_ref().unwrap().text;
        assert!(toast.contains("cannot set think 'medium'"), "{toast}");
        assert!(toast.contains("auto/low/high/max"), "{toast}");

        app.input.set_text("/think off");
        app.start_turn();
        assert_eq!(app.config.thinking, ThinkingMode::On);
        assert!(app
            .toast
            .as_ref()
            .unwrap()
            .text
            .contains("thinking off is not available"));

        app.input.set_text("/think auto");
        app.start_turn();
        assert_eq!(app.config.thinking, ThinkingMode::Auto);
        assert_eq!(app.config.effort, Effort::Auto);
        assert!(app.toast.as_ref().unwrap().text.contains("Thinking: auto"));

        // Directly selecting a free model switches to the pay-as-you-go plan
        // and exposes that model's supported levels.
        app.input.set_text("/model deepseek-v4.1-flash-free");
        app.start_turn();
        assert_eq!(app.config.provider, ProviderKind::OpenCode);
        assert_eq!(app.config.opencode_plan, OpenCodePlan::Payg);
        assert_eq!(app.config.model, "deepseek-v4.1-flash-free");
        assert_eq!(app.config.thinking, ThinkingMode::Auto);
        assert!(app
            .toast
            .as_ref()
            .unwrap()
            .text
            .contains("pay-as-you-go for free models"));

        app.input.set_text("/think");
        app.start_turn();
        match &app.overlay {
            Some(Overlay::Info { body, .. }) => {
                assert!(body.contains("auto/off/low/high/max"), "{body}");
                assert!(body.contains("Model note:"), "{body}");
            }
            _ => panic!("expected thinking overlay"),
        }
        app.overlay = None;

        app.input.set_text("/think off");
        app.start_turn();
        assert_eq!(app.config.thinking, ThinkingMode::Off);
        assert!(app.toast.as_ref().unwrap().text.contains("Thinking: off"));
        app.input.set_text("/think medium");
        app.start_turn();
        assert!(app
            .toast
            .as_ref()
            .unwrap()
            .text
            .contains("auto/off/low/high/max"));
        app.input.set_text("/think max");
        app.start_turn();
        assert_eq!(app.config.effort, Effort::Max);
        assert_eq!(app.config.thinking, ThinkingMode::On);
        assert!(app.toast.as_ref().unwrap().text.contains("Thinking: max"));
    }

    #[test]
    fn free_slash_command_lists_free_models_and_picker_includes_them() {
        let (_dir, mut app) = new_test_app();
        app.input.set_text("/free");
        app.start_turn();
        let body = match &app.overlay {
            Some(Overlay::Info { title, body, .. }) => {
                assert_eq!(title, "OpenCode free models");
                body.clone()
            }
            _ => panic!("expected free models overlay"),
        };
        for expected in [
            "Big Pickle",
            "`big-pickle`",
            "DeepSeek V4.1 Flash Free",
            "`deepseek-v4.1-flash-free`",
            "auto/off/low/high/max",
            "auto (fixed on)",
            "Jev 1.13 Free",
            "HTTP 403 or 429",
            "Privacy",
        ] {
            assert!(body.contains(expected), "missing {expected:?} in:\n{body}");
        }
        app.overlay = None;

        let choices = bundled_choices();
        let free_indices = filtered_model_indices(&choices, "free");
        assert_eq!(free_indices.len(), 10);
        assert!(free_indices
            .iter()
            .all(|&index| choices[index].group == "OpenCode Free"));
        let free_choice = choices[free_indices[0]].clone();
        assert!(free_choice.note.contains("think "));

        app.apply_model_choice(free_choice);
        assert_eq!(app.config.provider, ProviderKind::OpenCode);
        assert_eq!(app.config.opencode_plan, OpenCodePlan::Payg);
        assert!(app.config.model == "big-pickle" || app.config.model.ends_with("-free"));
        let toast = &app.toast.as_ref().unwrap().text;
        assert!(toast.contains("OpenCode Free"), "{toast}");
        assert!(toast.contains("free promo"), "{toast}");
        assert_eq!(app.session.model, app.config.model);

        // A free id on a non-OpenCode provider gets a targeted warning, and a
        // free id on OpenCode Go switches to the pay-as-you-go plan.
        app.config.provider = ProviderKind::DeepSeek;
        app.config.opencode_plan = OpenCodePlan::Go;
        app.set_model_direct("deepseek-v4.1-flash-free");
        assert!(app
            .toast
            .as_ref()
            .unwrap()
            .text
            .contains("need `/provider opencode payg`"));
        app.config.provider = ProviderKind::OpenCode;
        app.config.opencode_plan = OpenCodePlan::Go;
        app.set_model_direct("hy4-flash-free");
        assert_eq!(app.config.opencode_plan, OpenCodePlan::Payg);
        assert!(app.toast.as_ref().unwrap().text.contains("pay-as-you-go"));
    }

    #[test]
    fn scroll_anchor_stays_put_while_streaming_and_finish_preserves_position() {
        let (_dir, mut app) = new_test_app();
        app.chat_view_height = 20;
        app.chat_total_lines = 100;
        app.follow_bottom = true;
        app.scroll_up(5);
        assert!(!app.follow_bottom);
        assert_eq!(app.scroll_top, 75);

        // New output below grows total lines but leaves the anchored top fixed.
        app.chat_total_lines = 140;
        app.scroll_down(5);
        assert_eq!(app.scroll_top, 80);
        assert!(!app.follow_bottom, "still above the new bottom");

        // Reaching the bottom resumes follow; jump_to_bottom does it directly.
        app.scroll_down(40);
        assert!(app.follow_bottom);
        assert_eq!(app.scroll_top, 120);
        app.jump_to_top();
        assert!(!app.follow_bottom);
        assert_eq!(app.scroll_top, 0);
        app.jump_to_bottom();
        assert!(app.follow_bottom);

        // Finishing an active turn must not yank a scrolled-up viewport to the
        // bottom.
        app.follow_bottom = false;
        app.scroll_top = 12;
        let (_tx, rx) = mpsc::channel();
        app.active = Some(ActiveTurn {
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
            started: Instant::now(),
            last_activity: Instant::now(),
            step: 1,
            kind: TurnKind::Chat,
            cancelling: false,
            worker: None,
            notices: Vec::new(),
            input_backup: None,
        });
        app.handle_finished(None, TurnOutcome::Completed, None);
        assert!(!app.follow_bottom);
        assert_eq!(app.scroll_top, 12);
    }
}
