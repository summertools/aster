//! Terminal UI application state and key handling.
//!
//! [`App`] is backend-independent: it owns the session, transcript blocks,
//! overlays, input editor, and the active worker thread. The [`crate::ui`]
//! module renders it and [`crate::tui`] drives the event loop, which keeps the
//! state machine straightforward to test.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::agent::{
    call_summary, spawn_turn, wait_for_decision, AgentEvent, ApprovalDecision, Approver,
    NoticeLevel, ToolViewStatus, TurnKind, TurnOutcome, TurnRequest,
};
use crate::auth::AuthStore;
use crate::config::{Config, Mode, Paths};
use crate::input::InputEditor;
use crate::models::{bundled_choices, display_name, ModelChoice};
use crate::provider::{resolve_endpoint, OpenCodePlan, ProviderKind};
use crate::sanitize::{one_line, short_inline, truncate_chars};
use crate::session::{format_age, Session, SessionStore, SessionSummary};
use crate::theme::Theme;
use crate::tools::{ApprovalRequest, FileChange, PlanStatus};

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
}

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
    pub scroll_from_bottom: usize,
    pub follow_bottom: bool,
    pub chat_view_height: usize,
    pub overlay: Option<Overlay>,
    pub pending_approval: Option<PendingApproval>,
    pub active: Option<ActiveTurn>,
    pub toast: Option<Toast>,
    pub input_history: Vec<String>,
    pub history_index: Option<usize>,
    pub should_quit: bool,
    pub spinner_tick: usize,
    pub context_estimate: usize,
    pub pending_submit: Option<String>,
}

impl App {
    /// Create the app from resolved configuration and an optional session to
    /// resume. If no session is supplied, a fresh one is created.
    pub fn new(config: Config, paths: Paths, workspace: PathBuf, session: Option<Session>) -> Self {
        let theme = Theme::detect(config.truecolor);
        let workspace_label = one_line(&compact_workspace_label(&workspace));
        let mut app = Self {
            session: Session::new(
                &workspace,
                config.provider,
                config.opencode_plan,
                &config.model,
            ),
            config,
            paths,
            workspace,
            workspace_label,
            blocks: Vec::new(),
            input: InputEditor::new(),
            theme,
            sidebar_enabled: true,
            scroll_from_bottom: 0,
            follow_bottom: true,
            chat_view_height: 20,
            overlay: None,
            pending_approval: None,
            active: None,
            toast: None,
            input_history: Vec::new(),
            history_index: None,
            should_quit: false,
            spinner_tick: 0,
            context_estimate: 0,
            pending_submit: None,
        };
        if let Some(session) = session {
            app.apply_session(session, false);
        } else {
            app.update_context_estimate();
        }
        app
    }

    pub fn is_busy(&self) -> bool {
        self.active.is_some()
    }

    pub fn context_percent(&self) -> usize {
        let budget = self.config.context_tokens.max(1) as usize;
        ((self.context_estimate.min(budget) * 100) / budget).min(100)
    }

    pub fn update_context_estimate(&mut self) {
        // System prompt and tool schemas add roughly 2k tokens.
        self.context_estimate = self.session.estimated_tokens().saturating_add(2_000);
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

    fn scroll_up(&mut self, lines: usize) {
        self.follow_bottom = false;
        self.scroll_from_bottom = self.scroll_from_bottom.saturating_add(lines);
        self.clamp_scroll();
    }

    fn scroll_down(&mut self, lines: usize) {
        self.scroll_from_bottom = self.scroll_from_bottom.saturating_sub(lines);
        if self.scroll_from_bottom == 0 {
            self.follow_bottom = true;
        }
    }

    fn clamp_scroll(&mut self) {
        let page = self.chat_view_height.max(1);
        let _ = page;
        // Precise clamping happens at draw time using the total line count; a
        // generous upper bound keeps PageUp from growing forever.
        self.scroll_from_bottom = self.scroll_from_bottom.min(200_000);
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
        self.launch_chat(trimmed);
    }

    fn launch_chat(&mut self, text: String) {
        self.blocks.push(Block::User { text: text.clone() });
        self.follow_bottom = true;
        self.scroll_from_bottom = 0;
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

    fn apply_session(&mut self, session: Session, save_config: bool) {
        self.config.provider = session.provider;
        self.config.opencode_plan = session.opencode_plan;
        self.config.model = session.model.clone();
        let summary_exists = session.summary.is_some();
        self.session = session;
        self.blocks = blocks_from_session(&self.session);
        if summary_exists {
            self.blocks.insert(
                0,
                Block::Notice {
                    level: NoticeLevel::Info,
                    text: "Earlier turns were compacted into a summary for the model. Use /status to inspect usage.".to_owned(),
                },
            );
        }
        self.follow_bottom = true;
        self.scroll_from_bottom = 0;
        self.overlay = None;
        self.update_context_estimate();
        if save_config {
            self.persist_config();
        }
    }

    fn new_session(&mut self) {
        self.session = Session::new(
            &self.workspace,
            self.config.provider,
            self.config.opencode_plan,
            &self.config.model,
        );
        self.blocks.clear();
        self.follow_bottom = true;
        self.scroll_from_bottom = 0;
        self.overlay = None;
        self.update_context_estimate();
        self.toast(ToastLevel::Info, "Started a new session.");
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
            self.blocks.push(Block::Assistant(AssistantBlock {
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
                        self.config.max_steps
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
        self.follow_bottom = true;
        self.scroll_from_bottom = 0;
        self.update_context_estimate();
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
                self.scroll_from_bottom = 200_000;
                self.follow_bottom = false;
                self.clamp_scroll();
                return;
            }
            KeyCode::End if ctrl || alt => {
                self.scroll_from_bottom = 0;
                self.follow_bottom = true;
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
            KeyCode::Tab => self.input.insert("  "),
            KeyCode::Char(ch) if !ctrl && !alt => self.input.insert(&ch.to_string()),
            _ => {}
        }
        self.history_index = None;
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
        match command.as_str() {
            "help" | "?" => self.overlay = Some(Overlay::Help),
            "model" | "models" => {
                if argument.is_empty() {
                    self.open_model_picker();
                } else {
                    self.set_model_direct(argument);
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
                            "Mode is {} — use /mode ask, /mode readonly, or /mode auto.",
                            self.config.mode.label()
                        ),
                    );
                } else {
                    match Mode::parse(argument) {
                        Ok(mode) => {
                            self.config.mode = mode;
                            self.persist_config();
                            self.toast(ToastLevel::Info, format!("Mode: {}", mode.label()));
                        }
                        Err(error) => self.toast(ToastLevel::Error, error.to_string()),
                    }
                }
            }
            "compact" => self.start_compact(),
            "new" | "clear" => self.new_session(),
            "sessions" | "resume" => {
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
            "diff" => {
                let body = diff_markdown(&self.session);
                self.overlay = Some(Overlay::Info {
                    title: "Changed files".to_owned(),
                    body,
                    scroll: 0,
                });
            }
            "status" => {
                let body = self.status_markdown();
                self.overlay = Some(Overlay::Info {
                    title: "Session status".to_owned(),
                    body,
                    scroll: 0,
                });
            }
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
                        "Unknown command /{other}. Type /help to see available commands."
                    ),
                });
            }
        }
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
        self.toast(
            ToastLevel::Info,
            format!("Model: {} · {}", choice.name, choice.group),
        );
    }

    fn set_model_direct(&mut self, id: &str) {
        match self.config.set("model", id) {
            Ok(_) => {
                self.session.model = self.config.model.clone();
                self.persist_config();
                self.toast(
                    ToastLevel::Info,
                    format!("Model set to {}", self.config.model),
                );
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
                self.apply_session(session, true);
                self.toast(ToastLevel::Info, format!("Resumed {id}."));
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
            "- **Mode** {} · **Thinking** {} · **Effort** {}\n",
            self.config.mode.label(),
            self.config.thinking,
            self.config.effort
        ));
        out.push_str(&format!(
            "- **Workspace** `{}`\n- **Session** `{}`\n",
            self.workspace.display(),
            self.session.id
        ));
        out.push_str(&format!(
            "- **Context** ~{}k / {}k estimated tokens ({}%)\n",
            self.context_estimate / 1000,
            self.config.context_tokens / 1000,
            self.context_percent()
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

/// Map persisted messages to display blocks.
pub fn blocks_from_session(session: &Session) -> Vec<Block> {
    use std::collections::HashMap;
    let mut blocks: Vec<Block> = Vec::new();
    let mut tool_positions: HashMap<String, (usize, usize)> = HashMap::new();
    for message in &session.messages {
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

pub fn help_markdown() -> &'static str {
    "# Aster help\n\n\
## Keys\n\
- `Enter` send · `Ctrl+J` or `Alt+Enter` newline · `Ctrl+C` clear input, cancel, or quit\n\
- `Esc` cancel the running turn · `Esc` / `n` deny an approval · `y` allow once · `a` allow that tool for this turn\n\
- `PgUp` / `PgDn` scroll the transcript · `Ctrl+Home` / `Ctrl+End` jump · `Ctrl+B` toggle the sidebar\n\
- `↑` / `↓` browse input history for single-line input\n\
- `Ctrl+U` delete to line start · `Ctrl+K` delete to line end · `Ctrl+W` delete previous word\n\n\
## Commands\n\
- `/model [id]` pick a model from DeepSeek, OpenCode Go, or OpenCode pay-as-you-go; with an id, set it directly\n\
- `/provider <deepseek|opencode> [go|payg]` switch provider or OpenCode plan\n\
- `/mode [ask|auto|readonly]` change the approval mode\n\
- `/compact` summarise earlier turns to free context\n\
- `/new` start a fresh session · `/sessions` resume a saved one\n\
- `/retry` retry the last request · `/reasoning` show or hide reasoning\n\
- `/status` session and usage details · `/diff` changed files\n\
- `/connect` enter and store an API key (mode 0600)\n\
- `/help` this page · `/quit` exit\n\n\
## Modes\n\
- **ask** — reads run freely; file edits and shell commands ask for approval\n\
- **readonly** — read-only planning; mutation tools are not offered\n\
- **auto** — every tool is approved automatically; commands still stay inside the workspace boundary and the macOS Seatbelt sandbox\n\n\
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

/// Display label for the selected model.
pub fn active_model_label(config: &Config) -> String {
    let name = display_name(config.provider, config.opencode_plan, &config.model);
    if name == config.model {
        config.model.clone()
    } else {
        format!("{name} ({})", config.model)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{ChatMessage, ToolCall};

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
        assert!(filtered_model_indices(&choices, "zzzz-no-such-model").is_empty());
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
        assert_eq!(app.config.mode, Mode::ReadOnly);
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
}
