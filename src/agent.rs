//! The agent loop: streaming model calls, tool execution with approvals,
//! context compaction, cancellation, and session persistence.
//!
//! A turn runs on a worker thread. It owns a snapshot of the session, emits
//! [`AgentEvent`]s to the UI or CLI, and returns the updated session in the
//! final `Finished` event. Every path that exits early keeps the conversation
//! valid for the next API request: an assistant message with tool calls always
//! gets exactly one tool result per call, even when cancelled or denied.

use std::collections::HashSet;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::api::{
    ApiClient, ApiError, ApiErrorKind, ChatMessage, CompletionResult, Delta, ToolCall,
};
use crate::auth::AuthStore;
use crate::config::{Config, Mode, Paths};
use crate::prompt::{build_system_prompt, estimate_prompt_tokens, load_project_instructions};
use crate::provider::{resolve_endpoint, ProviderKind};
use crate::sanitize::{
    one_line, sanitize_keep_tabs, short_inline, truncate_chars, truncate_middle,
};
use crate::session::{Session, SessionStore, UsageTotals};
use crate::tools::workspace::Workspace;
use crate::tools::{
    bound_tool_output, execute, prepare, tool_specs, ApprovalRequest, FileChange, PlanStep,
    ToolKind, ToolOutcome,
};

pub type Approver = Arc<dyn Fn(ApprovalRequest) -> ApprovalDecision + Send + Sync>;

/// User's answer to an approval prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalDecision {
    AllowOnce,
    AllowSession,
    Deny,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnKind {
    Chat,
    Compact,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnOutcome {
    Completed,
    Cancelled,
    Error,
    MaxSteps,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeLevel {
    Info,
    Warn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolViewStatus {
    Ok,
    Error,
    Denied,
    Cancelled,
}

/// A tool call as shown in the transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCallView {
    pub id: String,
    pub name: String,
    pub summary: String,
}

/// Events emitted by a running turn.
pub enum AgentEvent {
    StepStarted {
        step: usize,
    },
    ReasoningDelta(String),
    TextDelta(String),
    AssistantDone {
        content: String,
        has_reasoning: bool,
        tool_calls: Vec<ToolCallView>,
    },
    ToolStarted {
        call_id: String,
        name: String,
        summary: String,
    },
    ToolFinished {
        call_id: String,
        name: String,
        status: ToolViewStatus,
        summary: String,
        detail: Option<String>,
        duration_ms: u64,
        change: Option<FileChange>,
    },
    PlanUpdated(Vec<PlanStep>),
    ApprovalRequest {
        request: ApprovalRequest,
        responder: SyncSender<ApprovalDecision>,
    },
    Notice {
        level: NoticeLevel,
        text: String,
    },
    UsageUpdated(UsageTotals),
    Finished {
        session: Option<Box<Session>>,
        outcome: TurnOutcome,
        error: Option<String>,
    },
}

/// Everything a worker needs for one turn.
#[derive(Clone)]
pub struct TurnRequest {
    pub config: Config,
    pub paths: Paths,
    pub workspace: PathBuf,
    pub session: Session,
    pub kind: TurnKind,
    /// New user message for `TurnKind::Chat`.
    pub input: Option<String>,
}

/// Spawn a worker thread for one turn. The final event is always `Finished`
/// (unless the receiver was dropped), including after an unexpected panic.
pub fn spawn_turn(
    request: TurnRequest,
    tx: Sender<AgentEvent>,
    cancel: Arc<AtomicBool>,
    approver: Approver,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("aster-agent".to_owned())
        .spawn(move || {
            let tx_for_panic = tx.clone();
            let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
                run_turn(request, &tx, &cancel, &approver);
            }));
            if result.is_err() {
                let _ = tx_for_panic.send(AgentEvent::Finished {
                    session: None,
                    outcome: TurnOutcome::Error,
                    error: Some(
                        "Internal agent error. Your files are untouched by the crash; the conversation was not advanced."
                            .to_owned(),
                    ),
                });
            }
        })
        .expect("spawn agent worker")
}

fn send(tx: &Sender<AgentEvent>, event: AgentEvent) {
    let _ = tx.send(event);
}

fn finish(tx: &Sender<AgentEvent>, session: Session, outcome: TurnOutcome, error: Option<String>) {
    send(
        tx,
        AgentEvent::Finished {
            session: Some(Box::new(session)),
            outcome,
            error,
        },
    );
}

fn notice(tx: &Sender<AgentEvent>, level: NoticeLevel, text: impl Into<String>) {
    send(
        tx,
        AgentEvent::Notice {
            level,
            text: text.into(),
        },
    );
}

/// Synthesise a compact summary for a tool call before it is prepared.
pub fn call_summary(call: &ToolCall) -> String {
    let args: Option<serde_json::Value> =
        serde_json::from_str(if call.arguments.trim().is_empty() {
            "{}"
        } else {
            &call.arguments
        })
        .ok();
    let Some(args) = args else {
        return short_inline(&call.arguments, 80);
    };
    let text = |key: &str| args.get(key).and_then(serde_json::Value::as_str);
    match call.name.as_str() {
        "read_file" | "write_file" | "edit_file" | "list_dir" => {
            text("path").unwrap_or(".").to_owned()
        }
        "find_files" => text("pattern").unwrap_or("?").to_owned(),
        "search_text" => format!("\"{}\"", short_inline(text("pattern").unwrap_or("?"), 48)),
        "run_command" => format!("{}", short_inline(text("command").unwrap_or("?"), 72)),
        "update_plan" => "update plan".to_owned(),
        _ => short_inline(&call.arguments, 80),
    }
}

fn tool_view(call: &ToolCall) -> ToolCallView {
    ToolCallView {
        id: call.id.clone(),
        name: call.name.clone(),
        summary: call_summary(call),
    }
}

fn run_turn(
    request: TurnRequest,
    tx: &Sender<AgentEvent>,
    cancel: &AtomicBool,
    approver: &Approver,
) {
    let mut session = request.session;
    let config = request.config;
    session.provider = config.provider;
    session.opencode_plan = config.opencode_plan;
    session.model = config.model.clone();

    // Resolve credentials and endpoint before mutating the session.
    let key_status = AuthStore::new(&request.paths.auth_file).resolve(config.provider);
    let Some(api_key) = key_status.key else {
        let mut problem = format!(
            "No API key configured for {}. Run `aster auth set {}` or export {}.",
            config.provider,
            config.provider.as_str(),
            config.provider.env_var()
        );
        if let Some(detail) = key_status.problem {
            problem.push_str(&format!(" ({detail})"));
        }
        finish(tx, session, TurnOutcome::Error, Some(problem));
        return;
    };
    let endpoint = match resolve_endpoint(
        config.provider,
        config.opencode_plan,
        config.base_url_for(config.provider, config.opencode_plan),
    ) {
        Ok(endpoint) => endpoint,
        Err(error) => {
            finish(
                tx,
                session,
                TurnOutcome::Error,
                Some(format!("Invalid API endpoint: {error}")),
            );
            return;
        }
    };
    let effective_think = config.effective_think();
    let api = match ApiClient::new(
        endpoint,
        api_key,
        config.model.clone(),
        session.id.clone(),
        effective_think.thinking,
        effective_think.effort,
        config.max_tokens,
        config.max_retries,
    ) {
        Ok(api) => api,
        Err(error) => {
            finish(
                tx,
                session,
                TurnOutcome::Error,
                Some(format!("Cannot create API client: {error}")),
            );
            return;
        }
    };
    let workspace = match Workspace::new(&request.workspace) {
        Ok(workspace) => workspace,
        Err(error) => {
            finish(tx, session, TurnOutcome::Error, Some(error));
            return;
        }
    };
    let instructions = load_project_instructions(&workspace);
    let system = build_system_prompt(&workspace, config.mode, instructions.as_ref());
    let store = SessionStore::new(&request.paths.sessions_dir);
    let tools = tool_specs(config.mode);
    let tools_tokens =
        serde_json::to_string(&tools).map_or(0, |text| text.chars().count().div_ceil(4));

    let result = match request.kind {
        TurnKind::Chat => {
            let input = request.input.unwrap_or_default();
            if input.trim().is_empty() {
                finish(
                    tx,
                    session,
                    TurnOutcome::Error,
                    Some("Message is empty.".to_owned()),
                );
                return;
            }
            session.add_user(&input);
            let _ = store.save(&mut session);
            run_chat(
                &api,
                &config,
                &request.paths,
                &workspace,
                &system,
                tools,
                tools_tokens,
                &store,
                &mut session,
                tx,
                cancel,
                approver,
            )
        }
        TurnKind::Compact => run_compact(
            &api,
            &config,
            &system,
            tools_tokens,
            &store,
            &mut session,
            tx,
            cancel,
        ),
    };

    match result {
        TurnResult::Completed => {
            let _ = store.save(&mut session);
            finish(tx, session, TurnOutcome::Completed, None);
        }
        TurnResult::MaxSteps => {
            let _ = store.save(&mut session);
            notice(
                tx,
                NoticeLevel::Warn,
                format!(
                    "Reached the maximum of {} steps. Send “continue” to keep going, or raise max_steps.",
                    config.effective_max_steps()
                ),
            );
            finish(tx, session, TurnOutcome::MaxSteps, None);
        }
        TurnResult::Cancelled => {
            let _ = store.save(&mut session);
            finish(tx, session, TurnOutcome::Cancelled, None);
        }
        TurnResult::Failed(message) => {
            let _ = store.save(&mut session);
            finish(tx, session, TurnOutcome::Error, Some(message));
        }
    }
}

enum TurnResult {
    Completed,
    MaxSteps,
    Cancelled,
    Failed(String),
}

fn system_message(content: &str) -> ChatMessage {
    ChatMessage {
        role: "system".to_owned(),
        content: Some(content.to_owned()),
        reasoning_content: None,
        tool_calls: Vec::new(),
        tool_call_id: None,
    }
}

/// Build the wire message list: base system prompt, optional compaction
/// summary, then the stored conversation.
pub fn build_wire_messages(
    system: &str,
    summary: Option<&str>,
    messages: &[ChatMessage],
) -> Vec<ChatMessage> {
    let mut wire = Vec::with_capacity(messages.len() + 2);
    wire.push(system_message(system));
    if let Some(summary) = summary.map(str::trim).filter(|text| !text.is_empty()) {
        wire.push(system_message(&format!(
            "Summary of earlier conversation (compacted to save context):\n{summary}"
        )));
    }
    wire.extend(messages.iter().cloned());
    wire
}

fn context_estimate(session: &Session, system: &str, tools_tokens: usize) -> usize {
    estimate_prompt_tokens(system) + tools_tokens + session.estimated_tokens() + 32
}

/// Best available estimate of the next request's prompt size: the provider
/// baseline from the last response plus estimated tokens appended since then,
/// or the local heuristic before the first provider reply.
fn effective_context_estimate(session: &Session, system: &str, tools_tokens: usize) -> usize {
    let local = context_estimate(session, system, tools_tokens);
    session.effective_context_tokens(local)
}

/// Append an assistant reply and, when the provider reported usage, record the
/// measured context baseline (prompt tokens + the assistant reply just added).
fn append_assistant_with_context(
    session: &mut Session,
    assistant: ChatMessage,
    prompt_tokens: Option<u64>,
) {
    let assistant_tokens = assistant.estimated_tokens();
    session.add_assistant(assistant);
    if let Some(prompt_tokens) = prompt_tokens {
        session.record_response_context(prompt_tokens, assistant_tokens);
    }
}

fn api_error_to_result(error: ApiError, cancel: &AtomicBool) -> TurnResult {
    if error.kind == ApiErrorKind::Cancelled || cancel.load(Ordering::Relaxed) {
        TurnResult::Cancelled
    } else {
        TurnResult::Failed(error.message)
    }
}

#[allow(clippy::too_many_arguments)]
fn run_chat(
    api: &ApiClient,
    config: &Config,
    paths: &Paths,
    workspace: &Workspace,
    system: &str,
    tools: Vec<serde_json::Value>,
    tools_tokens: usize,
    store: &SessionStore,
    session: &mut Session,
    tx: &Sender<AgentEvent>,
    cancel: &AtomicBool,
    approver: &Approver,
) -> TurnResult {
    let budget = config.context_budget();
    let threshold = config.compaction_threshold();
    let max_steps = config.effective_max_steps();
    let tool_output_limit = config.effective_max_tool_output();
    let mut allowed_session: HashSet<ToolKind> = HashSet::new();

    for step in 1..=max_steps {
        if cancel.load(Ordering::Relaxed) {
            return TurnResult::Cancelled;
        }

        // Automatic context management before each request.
        let mut estimate = effective_context_estimate(session, system, tools_tokens);
        if estimate > threshold {
            notice(
                tx,
                NoticeLevel::Info,
                format!(
                    "Context is getting large (~{}k of {}k estimated tokens); compacting earlier turns…",
                    estimate / 1000,
                    budget / 1000
                ),
            );
            match compact_session(api, session, budget, false, tx, cancel) {
                Ok(Some(report)) => {
                    notice(
                        tx,
                        NoticeLevel::Info,
                        format!(
                            "Context compacted: {} earlier message(s) summarised, {} tool output(s) trimmed.",
                            report.dropped_messages, report.trimmed_tool_outputs
                        ),
                    );
                }
                Ok(None) => {}
                Err(error) => return api_error_to_result(error, cancel),
            }
            estimate = effective_context_estimate(session, system, tools_tokens);
            if estimate > threshold {
                // Compaction could not get far enough (for example one huge
                // recent turn). Trim deterministically so the next request is
                // safe to send and the turn can continue.
                let trimmed = trim_to_budget(session, budget * 3 / 5);
                if trimmed > 0 {
                    session.touch();
                    let _ = store.save(session);
                    notice(
                        tx,
                        NoticeLevel::Warn,
                        format!(
                            "Context was still above the safe limit after compaction; trimmed {trimmed} older item(s) to continue safely."
                        ),
                    );
                }
            }
        }

        send(
            tx,
            AgentEvent::StepStarted {
                step: step as usize,
            },
        );
        let wire = build_wire_messages(system, session.summary.as_deref(), &session.messages);
        let mut on_delta = |delta: Delta| match delta {
            Delta::Text(text) => send(tx, AgentEvent::TextDelta(text)),
            Delta::Reasoning(text) => send(tx, AgentEvent::ReasoningDelta(text)),
        };
        let mut on_notice = |text: String| notice(tx, NoticeLevel::Warn, text);
        let result = api.stream_chat(&wire, &tools, &mut on_delta, &mut on_notice, cancel);
        let result: CompletionResult = match result {
            Ok(result) => result,
            Err(error) => return api_error_to_result(error, cancel),
        };
        if cancel.load(Ordering::Relaxed) {
            return TurnResult::Cancelled;
        }

        let prompt_tokens = result
            .usage
            .as_ref()
            .map(|usage| usage.input_tokens)
            .filter(|tokens| *tokens > 0);
        if let Some(usage) = &result.usage {
            session.usage.add(usage);
            send(tx, AgentEvent::UsageUpdated(session.usage.clone()));
        }

        let finish_reason = result.finish_reason.as_deref();
        if finish_reason == Some("content_filter") {
            return TurnResult::Failed(
                "The provider blocked this response (content_filter). Rephrase the request or adjust the task."
                    .to_owned(),
            );
        }
        if finish_reason == Some("insufficient_system_resource") {
            return TurnResult::Failed(
                "The provider could not finish the response because of insufficient resources. Wait a moment and use /retry."
                    .to_owned(),
            );
        }
        if finish_reason == Some("length") {
            if !result.tool_calls.is_empty() {
                // Never execute a tool call whose arguments may be truncated.
                if result.content.trim().is_empty() {
                    return TurnResult::Failed(
                        "The response hit the output limit while generating a tool call, so the call was discarded for safety. Raise max_tokens, or ask for a smaller step."
                            .to_owned(),
                    );
                }
                let reasoning = if config.provider == ProviderKind::DeepSeek {
                    Some(result.reasoning.clone().unwrap_or_default())
                } else {
                    result.reasoning.clone()
                };
                let assistant =
                    ChatMessage::assistant(Some(result.content.clone()), reasoning, Vec::new());
                append_assistant_with_context(session, assistant, prompt_tokens);
                let _ = store.save(session);
                send(
                    tx,
                    AgentEvent::AssistantDone {
                        content: result.content,
                        has_reasoning: result.reasoning.is_some(),
                        tool_calls: Vec::new(),
                    },
                );
                notice(
                    tx,
                    NoticeLevel::Warn,
                    "The response reached the output limit and may be incomplete. Ask to continue if more is needed.",
                );
                return TurnResult::Completed;
            }
            let reasoning = if config.provider == ProviderKind::DeepSeek {
                Some(result.reasoning.clone().unwrap_or_default())
            } else {
                result.reasoning.clone()
            };
            let assistant =
                ChatMessage::assistant(Some(result.content.clone()), reasoning, Vec::new());
            append_assistant_with_context(session, assistant, prompt_tokens);
            let _ = store.save(session);
            send(
                tx,
                AgentEvent::AssistantDone {
                    content: result.content,
                    has_reasoning: result.reasoning.is_some(),
                    tool_calls: Vec::new(),
                },
            );
            notice(
                tx,
                NoticeLevel::Warn,
                "The response reached the output limit and may be incomplete. Ask to continue if more is needed.",
            );
            return TurnResult::Completed;
        }

        if result.tool_calls.is_empty() && result.content.trim().is_empty() {
            return TurnResult::Failed(
                "The model returned an empty response. Use /retry, or try another model with /model."
                    .to_owned(),
            );
        }

        let reasoning_for_history = if config.provider == ProviderKind::DeepSeek {
            // DeepSeek requires reasoning_content to be replayed on every
            // assistant message when tools are present; an empty string is
            // valid for non-thinking responses.
            Some(result.reasoning.clone().unwrap_or_default())
        } else {
            result.reasoning.clone()
        };
        let content_for_history = if result.content.is_empty() && !result.tool_calls.is_empty() {
            None
        } else {
            Some(result.content.clone())
        };
        let assistant = ChatMessage::assistant(
            content_for_history,
            reasoning_for_history,
            result.tool_calls.clone(),
        );
        append_assistant_with_context(session, assistant, prompt_tokens);
        let _ = store.save(session);
        send(
            tx,
            AgentEvent::AssistantDone {
                content: result.content.clone(),
                has_reasoning: result
                    .reasoning
                    .as_ref()
                    .is_some_and(|text| !text.is_empty()),
                tool_calls: result.tool_calls.iter().map(tool_view).collect(),
            },
        );

        if result.tool_calls.is_empty() {
            return TurnResult::Completed;
        }

        let mut cancelled_during_tools = false;
        for call in &result.tool_calls {
            if cancelled_during_tools || cancel.load(Ordering::Relaxed) {
                cancelled_during_tools = true;
                send(
                    tx,
                    AgentEvent::ToolFinished {
                        call_id: call.id.clone(),
                        name: call.name.clone(),
                        status: ToolViewStatus::Cancelled,
                        summary: "Cancelled".to_owned(),
                        detail: None,
                        duration_ms: 0,
                        change: None,
                    },
                );
                session.messages.push(ChatMessage::tool(
                    call.id.clone(),
                    "Error: tool call cancelled by the user.",
                ));
                continue;
            }

            let started = Instant::now();
            let prepared = match prepare(call, workspace, config) {
                Ok(prepared) => prepared,
                Err(error) => {
                    let label = short_inline(&call.name, 40);
                    let output = format!("Error: {}", sanitize_keep_tabs(&error));
                    let summary = format!("{label} failed");
                    send(
                        tx,
                        AgentEvent::ToolStarted {
                            call_id: call.id.clone(),
                            name: call.name.clone(),
                            summary: call_summary(call),
                        },
                    );
                    send(
                        tx,
                        AgentEvent::ToolFinished {
                            call_id: call.id.clone(),
                            name: call.name.clone(),
                            status: ToolViewStatus::Error,
                            summary,
                            detail: Some(truncate_chars(&output, 2000)),
                            duration_ms: started.elapsed().as_millis() as u64,
                            change: None,
                        },
                    );
                    session.messages.push(ChatMessage::tool(
                        call.id.clone(),
                        bound_tool_output(&output, tool_output_limit),
                    ));
                    let _ = store.save(session);
                    continue;
                }
            };
            let kind = prepared.tool;
            send(
                tx,
                AgentEvent::ToolStarted {
                    call_id: call.id.clone(),
                    name: call.name.clone(),
                    summary: prepared.summary.clone(),
                },
            );

            // Never execute mutation tools in PLAN mode, even if a model
            // hallucinates a tool call that was not offered in the schema.
            if !kind.available_in(config.mode) {
                let outcome = ToolOutcome::failure(
                    format!("{} blocked", kind.name()),
                    format!(
                        "Error: {} is disabled in PLAN (read-only) mode. Switch to BUILD with Tab (or /build) before editing files or running commands.",
                        kind.name()
                    ),
                );
                send(
                    tx,
                    AgentEvent::ToolFinished {
                        call_id: call.id.clone(),
                        name: call.name.clone(),
                        status: ToolViewStatus::Error,
                        summary: outcome.summary.clone(),
                        detail: Some(outcome.output.clone()),
                        duration_ms: started.elapsed().as_millis() as u64,
                        change: None,
                    },
                );
                session.messages.push(ChatMessage::tool(
                    call.id.clone(),
                    bound_tool_output(&outcome.output, tool_output_limit),
                ));
                let _ = store.save(session);
                continue;
            }

            let mut denied = false;
            if config.mode == Mode::Ask
                && prepared.needs_approval()
                && !allowed_session.contains(&kind)
            {
                if let Some(request) = prepared.approval_request() {
                    let decision = approver(request);
                    if cancel.load(Ordering::Relaxed) {
                        cancelled_during_tools = true;
                        send(
                            tx,
                            AgentEvent::ToolFinished {
                                call_id: call.id.clone(),
                                name: call.name.clone(),
                                status: ToolViewStatus::Cancelled,
                                summary: "Cancelled".to_owned(),
                                detail: None,
                                duration_ms: started.elapsed().as_millis() as u64,
                                change: None,
                            },
                        );
                        session.messages.push(ChatMessage::tool(
                            call.id.clone(),
                            "Error: tool call cancelled by the user.",
                        ));
                        let _ = store.save(session);
                        continue;
                    }
                    match decision {
                        ApprovalDecision::Deny => denied = true,
                        ApprovalDecision::AllowOnce => {}
                        ApprovalDecision::AllowSession => {
                            allowed_session.insert(kind);
                        }
                    }
                }
            }

            if denied {
                let outcome = ToolOutcome::denied(kind);
                send(
                    tx,
                    AgentEvent::ToolFinished {
                        call_id: call.id.clone(),
                        name: call.name.clone(),
                        status: ToolViewStatus::Denied,
                        summary: outcome.summary.clone(),
                        detail: Some(outcome.output.clone()),
                        duration_ms: started.elapsed().as_millis() as u64,
                        change: None,
                    },
                );
                session.messages.push(ChatMessage::tool(
                    call.id.clone(),
                    bound_tool_output(&outcome.output, tool_output_limit),
                ));
                let _ = store.save(session);
                continue;
            }

            let outcome = match execute(prepared, workspace, paths, config, cancel) {
                Ok(outcome) => outcome,
                Err(error) => ToolOutcome::error(kind, &error),
            };
            let duration_ms = started.elapsed().as_millis() as u64;
            let status = if outcome.denied {
                ToolViewStatus::Denied
            } else if outcome.ok {
                ToolViewStatus::Ok
            } else if outcome.summary == "Cancelled" || cancel.load(Ordering::Relaxed) {
                cancelled_during_tools = true;
                ToolViewStatus::Cancelled
            } else {
                ToolViewStatus::Error
            };
            if let Some(change) = &outcome.change {
                session.record_change(change);
            }
            if let Some(plan) = &outcome.plan {
                session.plan = plan.clone();
                send(tx, AgentEvent::PlanUpdated(plan.clone()));
            }
            let bounded = bound_tool_output(&outcome.output, tool_output_limit);
            send(
                tx,
                AgentEvent::ToolFinished {
                    call_id: call.id.clone(),
                    name: call.name.clone(),
                    status,
                    summary: outcome.summary.clone(),
                    detail: Some(truncate_chars(&bounded, 4000)),
                    duration_ms,
                    change: outcome.change.clone(),
                },
            );
            session
                .messages
                .push(ChatMessage::tool(call.id.clone(), bounded));
            let _ = store.save(session);
            if cancel.load(Ordering::Relaxed) {
                cancelled_during_tools = true;
            }
        }
        if cancelled_during_tools {
            return TurnResult::Cancelled;
        }
        let _ = step;
    }
    TurnResult::MaxSteps
}

// ---------------------------------------------------------------------------
// Context compaction
// ---------------------------------------------------------------------------

struct CompactReport {
    dropped_messages: usize,
    trimmed_tool_outputs: usize,
}

fn run_compact(
    api: &ApiClient,
    config: &Config,
    system: &str,
    tools_tokens: usize,
    store: &SessionStore,
    session: &mut Session,
    tx: &Sender<AgentEvent>,
    cancel: &AtomicBool,
) -> TurnResult {
    if cancel.load(Ordering::Relaxed) {
        return TurnResult::Cancelled;
    }
    let budget = config.context_budget();
    let before = effective_context_estimate(session, system, tools_tokens);
    let report = match compact_session(api, session, budget, true, tx, cancel) {
        Ok(report) => report,
        Err(error) => return api_error_to_result(error, cancel),
    };
    let after = effective_context_estimate(session, system, tools_tokens);
    match report {
        Some(report) => {
            let _ = store.save(session);
            notice(
                tx,
                NoticeLevel::Info,
                format!(
                    "Compacted ~{}k → ~{}k estimated tokens ({} message(s) summarised, {} tool output(s) trimmed).",
                    before / 1000,
                    after / 1000,
                    report.dropped_messages,
                    report.trimmed_tool_outputs
                ),
            );
        }
        None => {
            notice(
                tx,
                NoticeLevel::Info,
                "Nothing to compact yet — the conversation is already short.",
            );
        }
    }
    TurnResult::Completed
}

/// Choose a user-message boundary that keeps the most recent turns within
/// roughly one third of the context budget.
fn choose_split(messages: &[ChatMessage], budget: usize) -> Option<usize> {
    let user_indices: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter(|(_, message)| message.is_user())
        .map(|(index, _)| index)
        .collect();
    if user_indices.len() < 2 {
        return None;
    }
    let recent_target = (budget / 3).max(4_000);
    let mut fallback = *user_indices.last().unwrap_or(&1);
    for &index in user_indices.iter().skip(1) {
        let suffix_tokens: usize = messages[index..]
            .iter()
            .map(ChatMessage::estimated_tokens)
            .sum();
        if suffix_tokens <= recent_target {
            return Some(index);
        }
        fallback = index;
    }
    // Even the last user turn is larger than the target; keep it intact.
    let split = fallback.max(1);
    if split < messages.len() {
        Some(split)
    } else {
        None
    }
}

fn render_transcript(summary: Option<&str>, messages: &[ChatMessage], max_chars: usize) -> String {
    let mut out = String::new();
    if let Some(summary) = summary {
        out.push_str("PREVIOUS SUMMARY:\n");
        out.push_str(summary);
        out.push_str("\n\n");
    }
    for message in messages {
        match message.role.as_str() {
            "user" => {
                out.push_str("USER:\n");
                out.push_str(message.content.as_deref().unwrap_or(""));
                out.push_str("\n\n");
            }
            "assistant" => {
                out.push_str("ASSISTANT:\n");
                let content = message.content.as_deref().unwrap_or("").trim();
                if !content.is_empty() {
                    out.push_str(content);
                    out.push('\n');
                }
                if !message.tool_calls.is_empty() {
                    out.push_str("Tool calls:\n");
                    for call in &message.tool_calls {
                        out.push_str(&format!(
                            "- {}({})\n",
                            call.name,
                            truncate_chars(&one_line(&call.arguments), 300)
                        ));
                    }
                }
                out.push('\n');
            }
            "tool" => {
                let content = message.content.as_deref().unwrap_or("");
                let (bounded, omitted) = truncate_middle(content, 1_800);
                out.push_str("TOOL RESULT:\n");
                out.push_str(&bounded);
                if omitted > 0 {
                    out.push_str(&format!("\n[{omitted} characters omitted]"));
                }
                out.push_str("\n\n");
            }
            _ => {}
        }
    }
    let sanitised = sanitize_keep_tabs(&out);
    let (bounded, _) = truncate_middle(&sanitised, max_chars);
    bounded
}

fn summary_request(
    previous_summary: Option<&str>,
    older: &[ChatMessage],
    budget: usize,
) -> Vec<ChatMessage> {
    let max_chars = (budget / 2).clamp(24_000, 500_000);
    let transcript = render_transcript(previous_summary, older, max_chars);
    let system = "You compact conversations for a coding agent. Write a dense, faithful summary of the earlier conversation so work can continue without the original messages. Preserve: the user's goals and constraints, decisions and rationale, files inspected or changed with paths, important code and API details, commands run and their outcomes (tests, builds, errors), the current plan and progress, and open questions or next steps. Do not invent facts. Use short plain-text bullets under the headings Goals, Changes, Findings, Verification, and Open items.";
    let user = format!("Earlier conversation to compact:\n\n{transcript}");
    vec![system_message(system), ChatMessage::user(user)]
}

/// Trim oversized tool outputs and drop the oldest user turns until the session
/// estimate is within `target_tokens` (or only one turn remains).
fn trim_to_budget(session: &mut Session, target_tokens: usize) -> usize {
    let mut trimmed = 0usize;
    // 1. Replace the oldest large tool outputs with a short marker.
    loop {
        if session.estimated_tokens() <= target_tokens {
            if trimmed > 0 {
                session.reset_context_measurement();
            }
            return trimmed;
        }
        let candidate = session.messages.iter().position(|message| {
            message.is_tool()
                && message
                    .content
                    .as_deref()
                    .is_some_and(|text| text.chars().count() > 400)
        });
        let Some(index) = candidate else {
            break;
        };
        if let Some(content) = session.messages[index].content.as_mut() {
            *content = "[earlier tool output omitted to fit the context window]".to_owned();
        }
        trimmed += 1;
        if trimmed > 10_000 {
            break;
        }
    }
    // 2. Drop the oldest complete user turns while more than one remains.
    loop {
        if session.estimated_tokens() <= target_tokens {
            break;
        }
        let user_indices: Vec<usize> = session
            .messages
            .iter()
            .enumerate()
            .filter(|(_, message)| message.is_user())
            .map(|(index, _)| index)
            .collect();
        if user_indices.len() < 2 {
            break;
        }
        let drop_until = user_indices[1];
        session.messages.drain(..drop_until);
        session.touch();
        trimmed += 1;
    }
    // 3. Still too large with one turn: drop reasoning from assistant
    //    messages so the next request has more room.
    if session.estimated_tokens() > target_tokens {
        for message in &mut session.messages {
            if message.is_assistant() && message.reasoning_content.take().is_some() {
                trimmed += 1;
            }
        }
    }
    if trimmed > 0 {
        session.reset_context_measurement();
    }
    trimmed
}

/// Compact the conversation. Returns `Ok(None)` when there is nothing to
/// summarise. API failures fall back to deterministic trimming and still
/// return `Ok(Some(report))`; only cancellation returns `Err`.
fn compact_session(
    api: &ApiClient,
    session: &mut Session,
    budget: usize,
    force: bool,
    tx: &Sender<AgentEvent>,
    cancel: &AtomicBool,
) -> Result<Option<CompactReport>, ApiError> {
    let Some(split) = choose_split(&session.messages, budget) else {
        // Single turn: only trim if we are actually over the budget.
        let trimmed = if session.estimated_tokens() > budget * 9 / 10 {
            trim_to_budget(session, budget * 2 / 3)
        } else {
            0
        };
        if trimmed == 0 && !force {
            return Ok(None);
        }
        if trimmed == 0 {
            return Ok(None);
        }
        return Ok(Some(CompactReport {
            dropped_messages: 0,
            trimmed_tool_outputs: trimmed,
        }));
    };
    let _ = force;

    let older: Vec<ChatMessage> = session.messages[..split].to_vec();
    let recent: Vec<ChatMessage> = session.messages[split..].to_vec();
    notice(tx, NoticeLevel::Info, "Summarising earlier conversation…");
    let request = summary_request(session.summary.as_deref(), &older, budget);
    let summary_client = api.for_summary();
    let mut on_notice = |text: String| notice(tx, NoticeLevel::Warn, text);
    match summary_client.complete(&request, &[], cancel, &mut on_notice) {
        Ok(completion) => {
            let summary = truncate_chars(completion.content.trim(), 12_000);
            if summary.is_empty() {
                notice(
                    tx,
                    NoticeLevel::Warn,
                    "Compaction returned an empty summary; trimming older tool outputs instead.",
                );
                let trimmed = trim_to_budget(session, budget * 2 / 3);
                return Ok(Some(CompactReport {
                    dropped_messages: 0,
                    trimmed_tool_outputs: trimmed,
                }));
            }
            let dropped = older.len();
            session.messages = recent;
            session.summary = Some(summary);
            session.reset_context_measurement();
            session.touch();
            let mut trimmed = 0usize;
            if session.estimated_tokens() > budget * 9 / 10 {
                trimmed = trim_to_budget(session, budget * 2 / 3);
            }
            Ok(Some(CompactReport {
                dropped_messages: dropped,
                trimmed_tool_outputs: trimmed,
            }))
        }
        Err(error) if error.kind == ApiErrorKind::Cancelled || cancel.load(Ordering::Relaxed) => {
            Err(ApiError::cancelled())
        }
        Err(error) => {
            notice(
                tx,
                NoticeLevel::Warn,
                format!(
                    "Could not summarise the conversation ({}). Trimming older tool outputs instead.",
                    error.message
                ),
            );
            let trimmed = trim_to_budget(session, budget * 2 / 3);
            Ok(Some(CompactReport {
                dropped_messages: 0,
                trimmed_tool_outputs: trimmed,
            }))
        }
    }
}

/// Approve every mutating call immediately. Used by `--auto` and tests.
pub fn auto_approver() -> Approver {
    Arc::new(|_request| ApprovalDecision::AllowOnce)
}

/// Deny every mutating call. Used by read-only non-interactive runs.
pub fn deny_approver() -> Approver {
    Arc::new(|_request| ApprovalDecision::Deny)
}

/// Build a helper that blocks until a decision arrives on `rx` or the turn is
/// cancelled.
pub fn wait_for_decision(rx: &Receiver<ApprovalDecision>, cancel: &AtomicBool) -> ApprovalDecision {
    loop {
        if cancel.load(Ordering::Relaxed) {
            return ApprovalDecision::Deny;
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(decision) => return decision,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return ApprovalDecision::Deny,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{resolve_endpoint, OpenCodePlan};
    use serde_json::json;

    fn message_pair(turn: usize, tool_chars: usize) -> Vec<ChatMessage> {
        vec![
            ChatMessage::user(format!("request {turn} {}", "x".repeat(200))),
            ChatMessage::assistant(
                None,
                Some("reasoning".to_owned()),
                vec![ToolCall {
                    id: format!("call_{turn}"),
                    name: "read_file".to_owned(),
                    arguments: json!({"path": format!("file{turn}.rs")}).to_string(),
                }],
            ),
            ChatMessage::tool(format!("call_{turn}"), "y".repeat(tool_chars)),
            ChatMessage::assistant(
                Some(format!("answer {turn}")),
                Some("more reasoning".to_owned()),
                vec![],
            ),
        ]
    }

    #[test]
    fn wire_messages_prepend_system_and_summary() {
        let messages = vec![ChatMessage::user("hi")];
        let wire = build_wire_messages("BASE", Some("SUMMARY"), &messages);
        assert_eq!(wire.len(), 3);
        assert_eq!(wire[0].role, "system");
        assert_eq!(
            wire[1].content.as_deref(),
            Some("Summary of earlier conversation (compacted to save context):\nSUMMARY")
        );
        assert_eq!(wire[2].content.as_deref(), Some("hi"));
        let plain = build_wire_messages("BASE", None, &messages);
        assert_eq!(plain.len(), 2);
    }

    #[test]
    fn split_chooses_user_boundary_and_keeps_recent_turns() {
        let mut messages = Vec::new();
        for turn in 1..=4 {
            messages.extend(message_pair(turn, 800));
        }
        let split = choose_split(&messages, 12_000).unwrap();
        assert!(messages[split].is_user());
        assert!(split > 0 && split < messages.len());
        // Single turn cannot be split.
        assert!(choose_split(&message_pair(1, 100), 12_000).is_none());
    }

    #[test]
    fn trim_replaces_tool_outputs_and_drops_old_turns_keeping_pairs() {
        let mut session = Session::new(
            std::path::Path::new("/tmp/x"),
            ProviderKind::OpenCode,
            OpenCodePlan::Go,
            "glm-5.3",
        );
        for turn in 1..=3 {
            session.messages.extend(message_pair(turn, 4000));
        }
        session.last_prompt_tokens = 50_000;
        let before = session.estimated_tokens();
        let trimmed = trim_to_budget(&mut session, before / 3);
        assert!(trimmed > 0);
        assert_eq!(session.last_prompt_tokens, 0);
        assert!(session.estimated_tokens() < before);
        // Validate structural tool pairing after trimming.
        session.validate().unwrap();
        assert!(session.messages.iter().any(|message| message.is_user()));
        // First surviving message must be a user message at a group boundary.
        assert!(session.messages[0].is_user());
    }

    #[test]
    fn transcript_includes_previous_summary_and_bounds_size() {
        let messages = message_pair(1, 50_000);
        let transcript = render_transcript(Some("old summary"), &messages, 20_000);
        assert!(transcript.contains("PREVIOUS SUMMARY"));
        assert!(transcript.contains("old summary"));
        assert!(transcript.chars().count() <= 20_000);
        assert!(transcript.contains("characters omitted"));
    }

    #[test]
    fn summary_request_has_system_and_user_turns() {
        let request = summary_request(None, &message_pair(1, 10), 96_000);
        assert_eq!(request.len(), 2);
        assert_eq!(request[0].role, "system");
        assert_eq!(request[1].role, "user");
        assert!(request[1].content.as_deref().unwrap().contains("USER:"));
    }

    #[test]
    fn call_summary_is_readable_for_common_tools() {
        let call = |name: &str, args: serde_json::Value| ToolCall {
            id: "c".to_owned(),
            name: name.to_owned(),
            arguments: args.to_string(),
        };
        assert_eq!(
            call_summary(&call("read_file", json!({"path":"src/main.rs"}))),
            "src/main.rs"
        );
        assert_eq!(
            call_summary(&call("run_command", json!({"command":"cargo test"}))),
            "cargo test"
        );
        assert_eq!(
            call_summary(&call("find_files", json!({"pattern":"*.rs"}))),
            "*.rs"
        );
        assert_eq!(
            call_summary(&call("search_text", json!({"pattern":"needle"}))),
            "\"needle\""
        );
    }

    #[test]
    fn approver_helpers() {
        assert_eq!(
            auto_approver()(ApprovalRequest {
                tool: ToolKind::RunCommand,
                summary: String::new(),
                detail: String::new(),
                warning: None
            }),
            ApprovalDecision::AllowOnce
        );
        assert_eq!(
            deny_approver()(ApprovalRequest {
                tool: ToolKind::RunCommand,
                summary: String::new(),
                detail: String::new(),
                warning: None
            }),
            ApprovalDecision::Deny
        );
        let (approval_tx, approval_rx) = std::sync::mpsc::channel();
        drop(approval_tx);
        assert_eq!(
            wait_for_decision(&approval_rx, &AtomicBool::new(false)),
            ApprovalDecision::Deny
        );
        let (approval_tx, approval_rx) = std::sync::mpsc::channel();
        approval_tx.send(ApprovalDecision::AllowOnce).unwrap();
        assert_eq!(
            wait_for_decision(&approval_rx, &AtomicBool::new(false)),
            ApprovalDecision::AllowOnce
        );
    }

    #[test]
    fn endpoint_helper_is_available_for_debugging() {
        // Ensures provider helpers stay linked in tests.
        assert!(resolve_endpoint(ProviderKind::DeepSeek, OpenCodePlan::Go, "").is_ok());
    }
}
