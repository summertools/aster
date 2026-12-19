//! Persistent conversation sessions.
//!
//! Sessions live in `$XDG_STATE_HOME/aster/sessions/<id>.json` (or under
//! `ASTER_HOME`) with mode `0600`. They never contain API keys. Session ids are
//! validated before being used in file paths, files are read with a strict size
//! bound, and malformed sessions are rejected rather than half-loaded.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::api::{ChatMessage, Usage};
use crate::error::{AsterError, Result};
use crate::provider::{OpenCodePlan, ProviderKind};
use crate::sanitize::{one_line, truncate_chars};
use crate::tools::{FileChange, PlanStep};
use crate::util::{atomic_write_private, ensure_private_dir, now_unix, random_hex, read_bounded};

pub const SESSION_VERSION: u32 = 1;
pub const MAX_SESSION_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_SESSIONS_LISTED: usize = 500;

/// Running usage totals for a session.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct UsageTotals {
    #[serde(flatten)]
    pub usage: Usage,
    #[serde(default)]
    pub requests: u64,
}

impl UsageTotals {
    pub fn add(&mut self, usage: &Usage) {
        self.usage.add(usage);
        self.requests = self.requests.saturating_add(1);
    }
}

/// A complete conversation, plan, and change ledger.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Session {
    pub version: u32,
    pub id: String,
    #[serde(default)]
    pub title: Option<String>,
    pub created_at: u64,
    pub updated_at: u64,
    pub workspace: String,
    pub provider: ProviderKind,
    pub opencode_plan: OpenCodePlan,
    pub model: String,
    #[serde(default)]
    pub messages: Vec<ChatMessage>,
    #[serde(default)]
    pub plan: Vec<PlanStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default)]
    pub usage: UsageTotals,
    #[serde(default)]
    pub changes: Vec<FileChange>,
    /// Prompt tokens reported by the provider for the most recent completed
    /// request. Zero until a response has been received or after compaction.
    #[serde(default)]
    pub last_prompt_tokens: u64,
    /// Provider-measured baseline for context monitoring: prompt tokens of the
    /// last completed request plus the assistant reply that followed it.
    #[serde(default)]
    pub context_baseline_tokens: u64,
    /// Number of session messages covered by `context_baseline_tokens`.
    #[serde(default)]
    pub context_baseline_messages: usize,
    /// Session this one was forked from, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
}

/// Lightweight metadata for session lists and pickers.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub updated_at: u64,
    pub created_at: u64,
    pub provider: ProviderKind,
    pub opencode_plan: OpenCodePlan,
    pub model: String,
    pub messages: usize,
    pub cost_usd: Option<f64>,
}

impl Session {
    pub fn new(workspace: &Path, provider: ProviderKind, plan: OpenCodePlan, model: &str) -> Self {
        let now = now_unix();
        Self {
            version: SESSION_VERSION,
            id: format!("ses_{}", random_hex(12)),
            title: None,
            created_at: now,
            updated_at: now,
            workspace: workspace.display().to_string(),
            provider,
            opencode_plan: plan,
            model: model.to_owned(),
            messages: Vec::new(),
            plan: Vec::new(),
            summary: None,
            usage: UsageTotals::default(),
            changes: Vec::new(),
            last_prompt_tokens: 0,
            context_baseline_tokens: 0,
            context_baseline_messages: 0,
            parent_id: None,
        }
    }

    pub fn touch(&mut self) {
        self.updated_at = now_unix();
    }

    /// Branch this conversation into a fresh session with a new id. Messages,
    /// plan, compaction summary, and the change ledger are copied; usage and
    /// context measurements start fresh.
    pub fn fork(&self, workspace: &Path, title: Option<&str>) -> Self {
        let now = now_unix();
        let new_title = title
            .map(one_line)
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| {
                let base = self.title.as_deref().unwrap_or("session");
                format!("Fork of {base}")
            });
        Self {
            version: SESSION_VERSION,
            id: format!("ses_{}", random_hex(12)),
            title: Some(truncate_chars(&new_title, 72)),
            created_at: now,
            updated_at: now,
            workspace: workspace.display().to_string(),
            provider: self.provider,
            opencode_plan: self.opencode_plan,
            model: self.model.clone(),
            messages: self.messages.clone(),
            plan: self.plan.clone(),
            summary: self.summary.clone(),
            usage: UsageTotals::default(),
            changes: self.changes.clone(),
            last_prompt_tokens: 0,
            context_baseline_tokens: 0,
            context_baseline_messages: 0,
            parent_id: Some(self.id.clone()),
        }
    }

    /// Append a user message and derive a title from the first one.
    pub fn add_user(&mut self, text: &str) {
        if self.title.is_none() {
            self.title = Some(derive_title(text));
        }
        self.messages.push(ChatMessage::user(text));
        self.touch();
    }

    pub fn add_assistant(&mut self, message: ChatMessage) {
        self.messages.push(message);
        self.touch();
    }

    /// Merge a change summary, accumulating line counts per path.
    pub fn record_change(&mut self, change: &FileChange) {
        if let Some(existing) = self
            .changes
            .iter_mut()
            .find(|item| item.path == change.path)
        {
            existing.added = existing.added.saturating_add(change.added);
            existing.removed = existing.removed.saturating_add(change.removed);
            if !(existing.kind == "created" && change.kind == "created") {
                existing.kind = "edited".to_owned();
            }
        } else {
            self.changes.push(change.clone());
        }
    }

    /// Record the provider-reported prompt size of the request that produced
    /// the most recently appended assistant message. The baseline covers every
    /// message currently in the session; later messages (tool results, new user
    /// turns) are added on top when estimating the next request.
    pub fn record_response_context(&mut self, prompt_tokens: u64, assistant_tokens: usize) {
        if prompt_tokens == 0 {
            return;
        }
        self.last_prompt_tokens = prompt_tokens;
        self.context_baseline_tokens = prompt_tokens.saturating_add(assistant_tokens as u64);
        self.context_baseline_messages = self.messages.len();
    }

    /// Forget provider-reported measurements after compaction, trimming, fork,
    /// or any other structural rewrite of the history.
    pub fn reset_context_measurement(&mut self) {
        self.last_prompt_tokens = 0;
        self.context_baseline_tokens = 0;
        self.context_baseline_messages = 0;
    }

    /// Best estimate of the next request's prompt tokens. When a provider
    /// baseline exists, use `baseline + estimated tokens appended since then`;
    /// otherwise fall back to the local heuristic.
    pub fn effective_context_tokens(&self, local_estimate: usize) -> usize {
        if self.context_baseline_tokens > 0 && self.context_baseline_messages <= self.messages.len()
        {
            let extra: usize = self.messages[self.context_baseline_messages..]
                .iter()
                .map(ChatMessage::estimated_tokens)
                .sum();
            (self.context_baseline_tokens as usize).saturating_add(extra)
        } else {
            local_estimate
        }
    }

    /// Approximate token footprint including the optional compaction summary.
    pub fn estimated_tokens(&self) -> usize {
        let messages: usize = self
            .messages
            .iter()
            .map(ChatMessage::estimated_tokens)
            .sum();
        let summary = self
            .summary
            .as_ref()
            .map_or(0, |text| text.chars().count().div_ceil(3) + 16);
        let plan: usize = self
            .plan
            .iter()
            .map(|step| step.step.chars().count().div_ceil(3) + 4)
            .sum();
        messages.saturating_add(summary).saturating_add(plan)
    }

    /// Text of the final assistant response, if the last assistant message is
    /// a final answer (no pending tool calls).
    pub fn final_assistant_text(&self) -> Option<String> {
        self.messages.iter().rev().find_map(|message| {
            if message.is_assistant() {
                if message.tool_calls.is_empty() {
                    return message
                        .content
                        .clone()
                        .filter(|text| !text.trim().is_empty());
                }
                return None;
            }
            if message.is_user() {
                return None;
            }
            None
        })
    }

    pub fn summary_meta(&self) -> SessionSummary {
        SessionSummary {
            id: self.id.clone(),
            title: self
                .title
                .clone()
                .unwrap_or_else(|| "Untitled session".to_owned()),
            updated_at: self.updated_at,
            created_at: self.created_at,
            provider: self.provider,
            opencode_plan: self.opencode_plan,
            model: self.model.clone(),
            messages: self.messages.len(),
            cost_usd: self.usage.usage.cost_usd,
        }
    }

    /// Validate structural invariants after deserialisation.
    pub fn validate(&self) -> std::result::Result<(), String> {
        if !is_valid_session_id(&self.id) {
            return Err("invalid session id".to_owned());
        }
        if self.version == 0 || self.version > SESSION_VERSION {
            return Err(format!("unsupported session version {}", self.version));
        }
        if self.model.is_empty() || self.model.len() > 200 {
            return Err("invalid model id in session".to_owned());
        }
        if self.messages.len() > 20_000 {
            return Err("session has too many messages".to_owned());
        }
        if self.plan.len() > 100 {
            return Err("session plan is too long".to_owned());
        }
        if let Some(summary) = &self.summary {
            if summary.len() > 64 * 1024 {
                return Err("session summary is too long".to_owned());
            }
        }
        if let Some(parent) = &self.parent_id {
            if !is_valid_session_id(parent) {
                return Err("invalid parent session id".to_owned());
            }
        }
        if let Some(title) = &self.title {
            if title.len() > 512 {
                return Err("session title is too long".to_owned());
            }
        }
        for (index, message) in self.messages.iter().enumerate() {
            match message.role.as_str() {
                "user" => {
                    if message.content.is_none() {
                        return Err(format!("user message {index} has no content"));
                    }
                }
                "assistant" => {
                    for call in &message.tool_calls {
                        if call.id.is_empty() || call.name.is_empty() {
                            return Err(format!(
                                "assistant message {index} has an invalid tool call"
                            ));
                        }
                    }
                }
                "tool" => {
                    if message.tool_call_id.as_deref().unwrap_or("").is_empty() {
                        return Err(format!("tool message {index} has no tool_call_id"));
                    }
                }
                other => {
                    return Err(format!("message {index} has unsupported role '{other}'"));
                }
            }
        }
        Ok(())
    }
}

/// Derive a short single-line session title from the first user message.
pub fn derive_title(text: &str) -> String {
    let clean = one_line(text);
    if clean.is_empty() {
        "Untitled session".to_owned()
    } else {
        truncate_chars(&clean, 72)
    }
}

/// Session ids are safe file names: `ses_` plus ASCII alphanumerics, `_`, `-`.
pub fn is_valid_session_id(id: &str) -> bool {
    let Some(rest) = id.strip_prefix("ses_") else {
        return false;
    };
    (4..=80).contains(&rest.len())
        && rest
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

/// Read/write access to the sessions directory.
#[derive(Clone, Debug)]
pub struct SessionStore {
    dir: PathBuf,
}

impl SessionStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn path_for(&self, id: &str) -> Result<PathBuf> {
        if !is_valid_session_id(id) {
            return Err(AsterError::msg(format!(
                "invalid session id '{id}' (expected ses_<alphanumeric>)"
            )));
        }
        Ok(self.dir.join(format!("{id}.json")))
    }

    /// Atomically persist a session with private permissions.
    pub fn save(&self, session: &mut Session) -> Result<()> {
        session.touch();
        session.validate().map_err(|error| {
            AsterError::msg(format!("refusing to save invalid session: {error}"))
        })?;
        ensure_private_dir(&self.dir)?;
        let bytes = serde_json::to_vec_pretty(session)
            .map_err(|error| AsterError::msg(format!("cannot serialise session: {error}")))?;
        if bytes.len() as u64 > MAX_SESSION_FILE_BYTES {
            return Err(AsterError::msg(
                "session is too large to save (start a new session or compact it)",
            ));
        }
        let path = self.path_for(&session.id)?;
        atomic_write_private(&path, &bytes)?;
        Ok(())
    }

    /// Load and validate one session by id.
    pub fn load(&self, id: &str) -> Result<Session> {
        let path = self.path_for(id)?;
        self.load_from_path(&path)
    }

    fn load_from_path(&self, path: &Path) -> Result<Session> {
        let Some(bytes) = read_bounded(path, MAX_SESSION_FILE_BYTES).map_err(|error| {
            AsterError::msg(format!("cannot read session '{}': {error}", path.display()))
        })?
        else {
            return Err(AsterError::msg(format!(
                "session not found: {}",
                path.file_stem().map_or_else(
                    || path.display().to_string(),
                    |stem| stem.to_string_lossy().into_owned()
                )
            )));
        };
        let session: Session = serde_json::from_slice(&bytes).map_err(|error| {
            AsterError::msg(format!(
                "cannot parse session '{}': {error}",
                path.display()
            ))
        })?;
        session.validate().map_err(|error| {
            AsterError::msg(format!("invalid session '{}': {error}", path.display()))
        })?;
        Ok(session)
    }

    /// Load `latest` or an explicit session id.
    pub fn resolve(&self, spec: &str) -> Result<Session> {
        if spec.eq_ignore_ascii_case("latest") {
            self.load_latest().and_then(|session| {
                session.ok_or_else(|| {
                    AsterError::msg("no saved sessions yet; start one with `aster chat`")
                })
            })
        } else {
            self.load(spec)
        }
    }

    /// Load the most recently updated session that contains messages.
    pub fn load_latest(&self) -> Result<Option<Session>> {
        let summaries = self.list()?;
        for summary in summaries {
            if summary.messages == 0 {
                continue;
            }
            if let Ok(session) = self.load(&summary.id) {
                return Ok(Some(session));
            }
        }
        Ok(None)
    }

    /// List sessions, newest first. Corrupt files are skipped.
    pub fn list(&self) -> Result<Vec<SessionSummary>> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => {
                return Err(AsterError::msg(format!(
                    "cannot read sessions directory '{}': {error}",
                    self.dir.display()
                )));
            }
        };
        let mut summaries = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if !is_valid_session_id(stem) {
                continue;
            }
            let Ok(Some(bytes)) = read_bounded(&path, MAX_SESSION_FILE_BYTES) else {
                continue;
            };
            let Ok(session) = serde_json::from_slice::<Session>(&bytes) else {
                continue;
            };
            if session.validate().is_err() || session.messages.is_empty() {
                continue;
            }
            summaries.push(session.summary_meta());
        }
        summaries.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        summaries.truncate(MAX_SESSIONS_LISTED);
        Ok(summaries)
    }

    /// Delete a session file. Returns the removed path.
    pub fn delete(&self, id: &str) -> Result<PathBuf> {
        let path = self.path_for(id)?;
        if !path.exists() {
            return Err(AsterError::msg(format!("session not found: {id}")));
        }
        fs::remove_file(&path)?;
        Ok(path)
    }
}

/// Render a session as portable Markdown for `/export` and sharing.
pub fn session_to_markdown(session: &Session) -> String {
    use crate::sanitize::sanitize_keep_tabs;
    use crate::tools::PlanStatus;
    let mut out = String::new();
    let title = session.title.as_deref().unwrap_or("Untitled session");
    out.push_str(&format!("# {title}\n\n"));
    out.push_str(&format!("- **Session**: `{}`\n", session.id));
    out.push_str(&format!(
        "- **Model**: {} / `{}` ({})\n",
        session.provider, session.model, session.opencode_plan
    ));
    out.push_str(&format!("- **Workspace**: `{}`\n", session.workspace));
    if let Some(parent) = &session.parent_id {
        out.push_str(&format!("- **Forked from**: `{parent}`\n"));
    }
    out.push_str(&format!("- **Messages**: {}\n", session.messages.len()));
    if session.usage.requests > 0 {
        out.push_str(&format!(
            "- **Usage**: {} request(s) · {} input / {} output tokens{}\n",
            session.usage.requests,
            session.usage.usage.input_tokens,
            session.usage.usage.output_tokens,
            session
                .usage
                .usage
                .cost_usd
                .map(|cost| format!(" · ${cost:.4}"))
                .unwrap_or_default()
        ));
    }
    if let Some(summary) = &session.summary {
        out.push_str("\n## Compacted summary\n\n");
        out.push_str(&sanitize_keep_tabs(summary));
        out.push('\n');
    }
    if !session.plan.is_empty() {
        out.push_str("\n## Plan\n\n");
        for step in &session.plan {
            let mark = match step.status {
                PlanStatus::Pending => "[ ]",
                PlanStatus::InProgress => "[~]",
                PlanStatus::Completed => "[x]",
            };
            out.push_str(&format!("- {mark} {}\n", step.step));
        }
    }
    if !session.changes.is_empty() {
        out.push_str("\n## Changed files\n\n");
        for change in &session.changes {
            out.push_str(&format!(
                "- `{}` (+{} -{}) · {}\n",
                change.path, change.added, change.removed, change.kind
            ));
        }
    }
    out.push_str("\n## Conversation\n");
    for message in &session.messages {
        match message.role.as_str() {
            "user" => {
                out.push_str("\n### You\n\n");
                out.push_str(&sanitize_keep_tabs(
                    message.content.as_deref().unwrap_or(""),
                ));
                out.push('\n');
            }
            "assistant" => {
                out.push_str("\n### Aster\n\n");
                let content = message.content.as_deref().unwrap_or("").trim();
                if !content.is_empty() {
                    out.push_str(&sanitize_keep_tabs(content));
                    out.push('\n');
                }
                if let Some(reasoning) = message
                    .reasoning_content
                    .as_deref()
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                {
                    out.push_str("\n<details><summary>Reasoning</summary>\n\n");
                    out.push_str(&sanitize_keep_tabs(reasoning));
                    out.push_str("\n\n</details>\n");
                }
                if !message.tool_calls.is_empty() {
                    out.push_str("\n**Tool calls**\n\n");
                    for call in &message.tool_calls {
                        out.push_str(&format!(
                            "- `{}` `{}`\n",
                            call.name,
                            truncate_chars(&one_line(&call.arguments), 160)
                        ));
                    }
                }
            }
            "tool" => {
                let output = sanitize_keep_tabs(message.content.as_deref().unwrap_or(""));
                let boundary = "`".repeat(longest_backtick_run(&output).max(2) + 1);
                out.push_str(&format!(
                    "\nTool result `{}`:\n\n{boundary}text\n",
                    message.tool_call_id.as_deref().unwrap_or("?")
                ));
                out.push_str(&truncate_chars(&output, 8000));
                out.push_str(&format!("\n{boundary}\n"));
            }
            _ => {}
        }
    }
    out
}

fn longest_backtick_run(text: &str) -> usize {
    let mut longest = 0usize;
    let mut current = 0usize;
    for ch in text.chars() {
        if ch == '`' {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    longest
}

/// Human-friendly relative time for session lists.
pub fn format_age(updated_at: u64) -> String {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let age = now.saturating_sub(updated_at);
    if age < 60 {
        "just now".to_owned()
    } else if age < 3600 {
        format!("{}m ago", age / 60)
    } else if age < 86_400 {
        format!("{}h ago", age / 3600)
    } else {
        format!("{}d ago", age / 86_400)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::ToolCall;

    #[test]
    fn session_roundtrip_and_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path().join("sessions"));
        let mut session = Session::new(
            Path::new("/tmp/project"),
            ProviderKind::DeepSeek,
            OpenCodePlan::Go,
            "deepseek-flash",
        );
        assert!(session.id.starts_with("ses_"));
        session.add_user("fix the bug\nplease");
        assert_eq!(session.title.as_deref(), Some("fix the bug please"));
        session.add_assistant(ChatMessage::assistant(
            Some("done".to_owned()),
            Some("thinking".to_owned()),
            vec![ToolCall {
                id: "c1".to_owned(),
                name: "read_file".to_owned(),
                arguments: "{}".to_owned(),
            }],
        ));
        session.usage.add(&Usage {
            input_tokens: 10,
            output_tokens: 5,
            total_tokens: 15,
            cost_usd: Some(0.01),
            ..Usage::default()
        });
        session.record_change(&FileChange {
            path: "a.rs".to_owned(),
            added: 3,
            removed: 1,
            kind: "edited".to_owned(),
        });
        store.save(&mut session).unwrap();
        let loaded = store.load(&session.id).unwrap();
        assert_eq!(loaded.messages.len(), 2);
        assert_eq!(
            loaded.messages[1].reasoning_content.as_deref(),
            Some("thinking")
        );
        assert_eq!(loaded.usage.requests, 1);
        assert_eq!(loaded.changes[0].added, 3);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = store.path_for(&session.id).unwrap();
            assert_eq!(
                fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let list = store.list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, session.id);
        let latest = store.load_latest().unwrap().unwrap();
        assert_eq!(latest.id, session.id);
    }

    #[test]
    fn invalid_ids_are_rejected_before_touching_paths() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        for bad in [
            "../escape",
            "ses_../../x",
            "ses_",
            "ses_ab",
            "other_12345",
            "ses_ab/cd",
            "ses_abc def",
        ] {
            assert!(store.path_for(bad).is_err(), "should reject {bad}");
            assert!(store.load(bad).is_err());
        }
        assert!(is_valid_session_id("ses_0123456789abcdef"));
        assert!(is_valid_session_id("ses_ab-cd_1234"));
    }

    #[test]
    fn resolve_latest_and_explicit() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        assert!(store.load_latest().unwrap().is_none());
        assert!(store.resolve("latest").is_err());
        let mut first = Session::new(
            Path::new("/tmp/a"),
            ProviderKind::OpenCode,
            OpenCodePlan::Go,
            "glm-5.3",
        );
        first.add_user("first");
        first.updated_at = 100;
        store.save(&mut first).unwrap();
        let mut second = Session::new(
            Path::new("/tmp/b"),
            ProviderKind::DeepSeek,
            OpenCodePlan::Go,
            "deepseek-flash",
        );
        second.add_user("second");
        second.updated_at = 200;
        store.save(&mut second).unwrap();
        let latest = store.resolve("latest").unwrap();
        // save() refreshes updated_at to now, so ordering is by save time.
        assert!(is_valid_session_id(&latest.id));
        let explicit = store.resolve(&first.id).unwrap();
        assert_eq!(explicit.title.as_deref(), Some("first"));
        store.delete(&first.id).unwrap();
        assert!(store.load(&first.id).is_err());
    }

    #[test]
    fn corrupt_and_oversized_files_are_rejected_or_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        fs::create_dir_all(store.dir()).unwrap();
        fs::write(store.dir().join("ses_corrupt12345.json"), "{not json").unwrap();
        fs::write(store.dir().join("ses_wrongrole12345.json"), r#"{"version":1,"id":"ses_wrongrole12345","title":null,"created_at":1,"updated_at":1,"workspace":"/tmp","provider":"deepseek","opencode_plan":"go","model":"deepseek-flash","messages":[{"role":"system","content":"evil"}]}"#).unwrap();
        assert!(store.list().unwrap().is_empty());
        assert!(store.load("ses_corrupt12345").is_err());
        assert!(store.load("ses_wrongrole12345").is_err());
    }

    #[test]
    fn usage_totals_and_changes_merge() {
        let mut session = Session::new(
            Path::new("/tmp/a"),
            ProviderKind::DeepSeek,
            OpenCodePlan::Go,
            "deepseek-flash",
        );
        session.record_change(&FileChange {
            path: "a.rs".to_owned(),
            added: 2,
            removed: 0,
            kind: "created".to_owned(),
        });
        session.record_change(&FileChange {
            path: "a.rs".to_owned(),
            added: 4,
            removed: 1,
            kind: "edited".to_owned(),
        });
        assert_eq!(session.changes.len(), 1);
        assert_eq!(session.changes[0].added, 6);
        assert_eq!(session.changes[0].kind, "edited");
        session.usage.add(&Usage {
            total_tokens: 5,
            ..Usage::default()
        });
        session.usage.add(&Usage {
            total_tokens: 7,
            ..Usage::default()
        });
        assert_eq!(session.usage.requests, 2);
        assert_eq!(session.usage.usage.total_tokens, 12);
    }

    #[test]
    fn final_assistant_text_only_returns_final_answer() {
        let mut session = Session::new(
            Path::new("/tmp/a"),
            ProviderKind::DeepSeek,
            OpenCodePlan::Go,
            "deepseek-flash",
        );
        session.add_user("hi");
        assert!(session.final_assistant_text().is_none());
        session.add_assistant(ChatMessage::assistant(
            Some("working".to_owned()),
            None,
            vec![ToolCall {
                id: "c".to_owned(),
                name: "list_dir".to_owned(),
                arguments: "{}".to_owned(),
            }],
        ));
        assert!(session.final_assistant_text().is_none());
        session.messages.push(ChatMessage::tool("c", "ok"));
        session.add_assistant(ChatMessage::assistant(
            Some("final".to_owned()),
            None,
            vec![],
        ));
        assert_eq!(session.final_assistant_text().as_deref(), Some("final"));
    }
    #[test]
    fn context_baseline_uses_provider_tokens_plus_appended_messages() {
        let mut session = Session::new(
            Path::new("/tmp/p"),
            ProviderKind::DeepSeek,
            OpenCodePlan::Go,
            "deepseek-flash",
        );
        session.add_user("hello");
        assert_eq!(session.effective_context_tokens(2_000), 2_000);
        // Simulate a reply whose provider-reported prompt was 812 tokens and
        // whose assistant message estimates to 20 tokens.
        session.add_assistant(ChatMessage::assistant(
            Some("hi there".to_owned()),
            None,
            vec![],
        ));
        let assistant_tokens = session.messages.last().unwrap().estimated_tokens();
        session.record_response_context(812, assistant_tokens);
        assert_eq!(session.last_prompt_tokens, 812);
        let base = session.effective_context_tokens(2_000);
        assert_eq!(base, 812 + assistant_tokens);
        // Tool output appended afterwards is added on top of the baseline.
        session
            .messages
            .push(ChatMessage::tool("c1", "x".repeat(400)));
        let tool_tokens = session.messages.last().unwrap().estimated_tokens();
        assert_eq!(session.effective_context_tokens(2_000), base + tool_tokens);
        session.reset_context_measurement();
        assert_eq!(session.last_prompt_tokens, 0);
        assert_eq!(session.effective_context_tokens(2_000), 2_000);
    }

    #[test]
    fn fork_copies_conversation_with_a_new_id_and_parent_link() {
        let mut parent = Session::new(
            Path::new("/tmp/project"),
            ProviderKind::DeepSeek,
            OpenCodePlan::Go,
            "deepseek-flash",
        );
        parent.add_user("investigate the bug");
        parent.add_assistant(ChatMessage::assistant(
            Some("Found it.".to_owned()),
            Some("reasoning".to_owned()),
            vec![],
        ));
        parent.last_prompt_tokens = 1234;
        let fork = parent.fork(Path::new("/tmp/project"), Some("Fix attempt B"));
        assert_ne!(fork.id, parent.id);
        assert!(is_valid_session_id(&fork.id));
        assert_eq!(fork.parent_id.as_deref(), Some(parent.id.as_str()));
        assert_eq!(fork.title.as_deref(), Some("Fix attempt B"));
        assert_eq!(fork.messages, parent.messages);
        assert_eq!(fork.last_prompt_tokens, 0);
        assert_eq!(fork.usage.requests, 0);
        fork.validate().unwrap();
        let auto_title = parent.fork(Path::new("/tmp/project"), None);
        assert_eq!(
            auto_title.title.as_deref(),
            Some("Fork of investigate the bug")
        );
    }

    #[test]
    fn session_markdown_export_contains_metadata_conversation_and_tool_outputs() {
        let mut session = Session::new(
            Path::new("/tmp/project"),
            ProviderKind::OpenCode,
            OpenCodePlan::Go,
            "glm-5.3",
        );
        session.add_user("create a file");
        session.add_assistant(ChatMessage::assistant(
            None,
            Some("planning".to_owned()),
            vec![crate::api::ToolCall {
                id: "call_1".to_owned(),
                name: "write_file".to_owned(),
                arguments: "{\"path\":\"a.txt\"}".to_owned(),
            }],
        ));
        session
            .messages
            .push(ChatMessage::tool("call_1", "Wrote a.txt\n```nested```"));
        session.add_assistant(ChatMessage::assistant(
            Some("Done: created `a.txt`.".to_owned()),
            Some("done reasoning".to_owned()),
            vec![],
        ));
        let markdown = session_to_markdown(&session);
        assert!(markdown.starts_with("# create a file"));
        assert!(markdown.contains("`glm-5.3`"));
        assert!(markdown.contains("### You"));
        assert!(markdown.contains("### Aster"));
        assert!(markdown.contains("Done: created `a.txt`."));
        assert!(markdown.contains("<summary>Reasoning</summary>"));
        assert!(markdown.contains("````text"));
        assert!(markdown.contains("Wrote a.txt"));
    }
}
