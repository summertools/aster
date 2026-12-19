//! The tool layer: schemas, argument validation, approval previews, and safe
//! execution of filesystem, search, shell, and planning tools.

pub mod fs;
pub mod shell;
pub mod workspace;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use regex::RegexBuilder;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::api::ToolCall;
use crate::config::{Config, Mode, Paths};
use crate::sanitize::{one_line, sanitize_keep_tabs, short_inline, truncate_middle};
use crate::tools::fs::{DiffInfo, MAX_EDIT_FILE_BYTES, MAX_WRITE_BYTES};
use crate::tools::shell::{check_command_policy, run_shell, sandbox_status};
use crate::tools::workspace::Workspace;
use crate::util::atomic_write;

// ---------------------------------------------------------------------------
// Shared data types
// ---------------------------------------------------------------------------

/// Status of one step in the visible plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    Pending,
    InProgress,
    Completed,
}

impl PlanStatus {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "pending" | "todo" | "not_started" => Some(Self::Pending),
            "in_progress" | "doing" | "active" | "current" => Some(Self::InProgress),
            "completed" | "complete" | "done" | "finished" => Some(Self::Completed),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
        }
    }
}

/// One step of the plan maintained by the agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    pub step: String,
    pub status: PlanStatus,
}

/// Filesystem change summary tracked for the session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub added: u64,
    pub removed: u64,
    /// `created`, `written`, or `edited`.
    pub kind: String,
}

/// Tools available to the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolKind {
    ReadFile,
    WriteFile,
    EditFile,
    ListDir,
    FindFiles,
    SearchText,
    RunCommand,
    UpdatePlan,
}

pub const ALL_TOOLS: [ToolKind; 8] = [
    ToolKind::ReadFile,
    ToolKind::WriteFile,
    ToolKind::EditFile,
    ToolKind::ListDir,
    ToolKind::FindFiles,
    ToolKind::SearchText,
    ToolKind::RunCommand,
    ToolKind::UpdatePlan,
];

impl ToolKind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::ReadFile => "read_file",
            Self::WriteFile => "write_file",
            Self::EditFile => "edit_file",
            Self::ListDir => "list_dir",
            Self::FindFiles => "find_files",
            Self::SearchText => "search_text",
            Self::RunCommand => "run_command",
            Self::UpdatePlan => "update_plan",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        ALL_TOOLS.into_iter().find(|tool| tool.name() == name)
    }

    /// Tools that can modify the workspace or run shell commands.
    pub const fn is_mutating(self) -> bool {
        matches!(self, Self::WriteFile | Self::EditFile | Self::RunCommand)
    }

    /// Whether the tool is offered in `mode`.
    pub const fn available_in(self, mode: Mode) -> bool {
        match mode {
            Mode::ReadOnly => !self.is_mutating(),
            Mode::Ask | Mode::Auto => true,
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::ReadFile => {
                "Read a UTF-8 text file inside the workspace and return numbered lines. Always read a file before editing it. Use start_line and end_line (1-based, inclusive) to page through long files; each call shows at most 400 lines."
            }
            Self::WriteFile => {
                "Create or completely replace a UTF-8 text file inside the workspace (never inside .git). Parent directories are created automatically. Prefer edit_file for targeted changes to existing files; never rewrite a file you have not read."
            }
            Self::EditFile => {
                "Replace an exact string in an existing UTF-8 file inside the workspace. old_string must match the file exactly, including whitespace and tabs, and must be unique unless replace_all is true. Include enough surrounding context to make it unique."
            }
            Self::ListDir => {
                "List a bounded directory tree inside the workspace. Heavy directories such as .git, node_modules, target, dist, and build are shown but not descended into. depth defaults to 2 (max 4)."
            }
            Self::FindFiles => {
                "Find files by glob pattern inside the workspace, ignoring heavy directories. A pattern without '/' matches file names at any depth (for example '*.rs'); a pattern with '/' matches paths relative to the search directory (for example 'src/**/*.rs')."
            }
            Self::SearchText => {
                "Search UTF-8 text files inside the workspace and return matching lines as path:line: text. Use this to locate code before reading whole files. Supports literal strings (default) or regular expressions, an optional glob filter, and case sensitivity."
            }
            Self::RunCommand => {
                "Run a non-interactive shell command in the workspace root with /bin/sh -c. Returns exit code, stdout, and stderr. Use it for builds, tests, git, package managers, and other terminal work. Commands have a timeout, run in their own process group, lose sensitive environment variables, and are sandboxed on macOS. Do not use it for interactive programs or long-running servers."
            }
            Self::UpdatePlan => {
                "Update the visible task plan for multi-step work. Always send the complete plan; keep at most one step in_progress and mark steps completed as soon as they are done. Skip this tool for trivial single-step requests."
            }
        }
    }

    pub fn parameters(self) -> Value {
        match self {
            Self::ReadFile => json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "File path relative to the workspace root (or an absolute path inside it)."},
                    "start_line": {"type": "integer", "minimum": 1, "description": "First line to show (1-based). Defaults to 1."},
                    "end_line": {"type": "integer", "minimum": 1, "description": "Last line to show (inclusive). Defaults to start_line + 199."}
                },
                "required": ["path"],
                "additionalProperties": false
            }),
            Self::WriteFile => json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "File path inside the workspace."},
                    "content": {"type": "string", "description": "Complete new file content."}
                },
                "required": ["path", "content"],
                "additionalProperties": false
            }),
            Self::EditFile => json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "Existing file path inside the workspace."},
                    "old_string": {"type": "string", "description": "Exact text to replace."},
                    "new_string": {"type": "string", "description": "Replacement text."},
                    "replace_all": {"type": "boolean", "description": "Replace every occurrence instead of requiring uniqueness."}
                },
                "required": ["path", "old_string", "new_string"],
                "additionalProperties": false
            }),
            Self::ListDir => json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "Directory relative to the workspace root. Defaults to '.'."},
                    "depth": {"type": "integer", "minimum": 1, "maximum": 4, "description": "Recursion depth. Defaults to 2."},
                    "limit": {"type": "integer", "minimum": 10, "maximum": 400, "description": "Maximum entries to list. Defaults to 200."}
                },
                "additionalProperties": false
            }),
            Self::FindFiles => json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string", "description": "Glob pattern, for example '*.rs' or 'src/**/*.ts'."},
                    "path": {"type": "string", "description": "Directory to search, relative to the workspace root. Defaults to '.'."}
                },
                "required": ["pattern"],
                "additionalProperties": false
            }),
            Self::SearchText => json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string", "description": "Text or regular expression to search for."},
                    "path": {"type": "string", "description": "Directory to search, relative to the workspace root. Defaults to '.'."},
                    "glob": {"type": "string", "description": "Optional glob filter, for example '*.rs'."},
                    "regex": {"type": "boolean", "description": "Treat pattern as a regular expression. Defaults to false (literal)."},
                    "case_sensitive": {"type": "boolean", "description": "Defaults to true."},
                    "max_results": {"type": "integer", "minimum": 1, "maximum": 300, "description": "Maximum matching lines. Defaults to 100."}
                },
                "required": ["pattern"],
                "additionalProperties": false
            }),
            Self::RunCommand => json!({
                "type": "object",
                "properties": {
                    "command": {"type": "string", "description": "Shell command to run with /bin/sh -c."},
                    "timeout_secs": {"type": "integer", "minimum": 1, "maximum": 3600, "description": "Timeout in seconds. Defaults to the configured command timeout (120s)."}
                },
                "required": ["command"],
                "additionalProperties": false
            }),
            Self::UpdatePlan => json!({
                "type": "object",
                "properties": {
                    "explanation": {"type": "string", "description": "Optional short note about the change."},
                    "plan": {
                        "type": "array",
                        "description": "The complete plan, in order.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "step": {"type": "string", "description": "Short description of the step."},
                                "status": {"type": "string", "enum": ["pending", "in_progress", "completed"]}
                            },
                            "required": ["step", "status"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["plan"],
                "additionalProperties": false
            }),
        }
    }

    /// OpenAI function tool definition.
    pub fn spec(self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": self.description(),
                "parameters": self.parameters()
            }
        })
    }
}

/// Tool definitions offered in `mode`.
pub fn tool_specs(mode: Mode) -> Vec<Value> {
    ALL_TOOLS
        .into_iter()
        .filter(|tool| tool.available_in(mode))
        .map(ToolKind::spec)
        .collect()
}

// ---------------------------------------------------------------------------
// Prepared calls and approvals
// ---------------------------------------------------------------------------

/// A mutating tool call waiting for user approval.
#[derive(Clone, Debug)]
pub struct ApprovalRequest {
    pub tool: ToolKind,
    pub summary: String,
    /// Command, diff preview, or other details shown in the approval dialog.
    pub detail: String,
    pub warning: Option<String>,
}

/// A validated tool call ready to execute.
#[derive(Debug)]
pub struct PreparedTool {
    pub tool: ToolKind,
    pub summary: String,
    detail: Option<String>,
    warning: Option<String>,
    action: Action,
}

#[derive(Debug)]
enum Action {
    ReadFile {
        target: PathBuf,
        rel: String,
        start_line: usize,
        end_line: Option<usize>,
    },
    WriteFile {
        target: PathBuf,
        rel: String,
        content: String,
        existed: bool,
        added: usize,
        removed: usize,
    },
    EditFile {
        target: PathBuf,
        rel: String,
        new_content: String,
        added: usize,
        removed: usize,
    },
    ListDir {
        target: PathBuf,
        rel: String,
        depth: usize,
        limit: usize,
    },
    FindFiles {
        target: PathBuf,
        pattern: String,
        matcher: globset::GlobMatcher,
        name_only: bool,
    },
    SearchText {
        target: PathBuf,
        pattern: String,
        regex: regex::Regex,
        glob: Option<globset::GlobMatcher>,
        glob_name_only: bool,
        max_results: usize,
    },
    RunCommand {
        command: String,
        timeout_secs: u64,
    },
    UpdatePlan {
        steps: Vec<PlanStep>,
    },
    Noop {
        message: String,
    },
}

impl PreparedTool {
    /// Whether this call needs explicit user approval (mutating and not a no-op).
    pub fn needs_approval(&self) -> bool {
        self.tool.is_mutating() && !matches!(self.action, Action::Noop { .. })
    }

    /// Build the approval request shown before execution.
    pub fn approval_request(&self) -> Option<ApprovalRequest> {
        if !self.needs_approval() {
            return None;
        }
        Some(ApprovalRequest {
            tool: self.tool,
            summary: self.summary.clone(),
            detail: self.detail.clone().unwrap_or_default(),
            warning: self.warning.clone(),
        })
    }

    /// Short display detail for streaming/CLI output, if any.
    pub fn detail(&self) -> Option<&str> {
        self.detail.as_deref()
    }
}

/// Result of executing a tool call.
#[derive(Clone, Debug)]
pub struct ToolOutcome {
    pub ok: bool,
    pub denied: bool,
    pub summary: String,
    /// Text sent back to the model (already bounded per tool; the agent caps
    /// total size to `max_tool_output`).
    pub output: String,
    pub change: Option<FileChange>,
    pub plan: Option<Vec<PlanStep>>,
}

impl ToolOutcome {
    pub fn success(summary: impl Into<String>, output: impl Into<String>) -> Self {
        Self {
            ok: true,
            denied: false,
            summary: summary.into(),
            output: output.into(),
            change: None,
            plan: None,
        }
    }

    pub fn failure(summary: impl Into<String>, output: impl Into<String>) -> Self {
        Self {
            ok: false,
            denied: false,
            summary: summary.into(),
            output: output.into(),
            change: None,
            plan: None,
        }
    }

    pub fn error(tool: ToolKind, error: &str) -> Self {
        Self::failure(
            format!("{} failed", tool.name()),
            format!("Error: {}", sanitize_keep_tabs(error)),
        )
    }

    pub fn denied(tool: ToolKind) -> Self {
        Self {
            ok: false,
            denied: true,
            summary: format!("Denied · {}", tool.name()),
            output: "The user denied this tool call. Do not retry the same call unchanged; adjust your plan, ask the user, or choose a different approach.".to_owned(),
            change: None,
            plan: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Argument helpers
// ---------------------------------------------------------------------------

fn parse_args(arguments: &str) -> Result<Map<String, Value>, String> {
    let trimmed = arguments.trim();
    if trimmed.is_empty() {
        return Ok(Map::new());
    }
    let value: Value = serde_json::from_str(trimmed)
        .map_err(|error| format!("tool arguments are not valid JSON: {error}"))?;
    match value {
        Value::Object(map) => Ok(map),
        Value::Null => Ok(Map::new()),
        _ => Err("tool arguments must be a JSON object".to_owned()),
    }
}

fn required_str<'a>(map: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    match map.get(key) {
        Some(Value::String(value)) => Ok(value.as_str()),
        Some(Value::Null) | None => Err(format!("missing required argument '{key}'")),
        Some(_) => Err(format!("argument '{key}' must be a string")),
    }
}

fn optional_str<'a>(map: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, String> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.as_str())),
        Some(_) => Err(format!("argument '{key}' must be a string")),
    }
}

fn optional_bool(map: &Map<String, Value>, key: &str, default: bool) -> Result<bool, String> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(format!("argument '{key}' must be a boolean")),
    }
}

fn optional_u64(map: &Map<String, Value>, key: &str) -> Result<Option<u64>, String> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("argument '{key}' must be a non-negative integer")),
        Some(Value::String(text)) => text
            .trim()
            .parse::<u64>()
            .map(Some)
            .map_err(|_| format!("argument '{key}' must be a non-negative integer")),
        Some(_) => Err(format!("argument '{key}' must be a non-negative integer")),
    }
}

// ---------------------------------------------------------------------------
// Preparation
// ---------------------------------------------------------------------------

/// Validate tool arguments and resolve paths. For mutating tools this also
/// builds the exact content/diff that will be shown for approval and executed.
pub fn prepare(
    call: &ToolCall,
    workspace: &Workspace,
    config: &Config,
) -> Result<PreparedTool, String> {
    let tool = ToolKind::from_name(&call.name)
        .ok_or_else(|| format!("unknown tool '{}'", short_inline(&call.name, 60)))?;
    let args = parse_args(&call.arguments)?;
    match tool {
        ToolKind::ReadFile => prepare_read_file(tool, &args, workspace),
        ToolKind::WriteFile => prepare_write_file(tool, &args, workspace),
        ToolKind::EditFile => prepare_edit_file(tool, &args, workspace),
        ToolKind::ListDir => prepare_list_dir(tool, &args, workspace),
        ToolKind::FindFiles => prepare_find_files(tool, &args, workspace),
        ToolKind::SearchText => prepare_search_text(tool, &args, workspace),
        ToolKind::RunCommand => prepare_run_command(tool, &args, workspace, config),
        ToolKind::UpdatePlan => prepare_update_plan(tool, &args),
    }
}

fn prepare_read_file(
    tool: ToolKind,
    args: &Map<String, Value>,
    workspace: &Workspace,
) -> Result<PreparedTool, String> {
    let raw_path = required_str(args, "path")?;
    let target = workspace.resolve_existing(raw_path)?;
    if target.is_dir() {
        return Err(format!(
            "'{raw_path}' is a directory; use list_dir to inspect directories"
        ));
    }
    let start_line = match optional_u64(args, "start_line")? {
        Some(value) => usize::try_from(value).map_err(|_| "start_line is too large".to_owned())?,
        None => 1,
    };
    if start_line == 0 {
        return Err("start_line is 1-based and must be at least 1".to_owned());
    }
    let end_line = match optional_u64(args, "end_line")? {
        Some(value) => {
            Some(usize::try_from(value).map_err(|_| "end_line is too large".to_owned())?)
        }
        None => None,
    };
    if end_line == Some(0) {
        return Err("end_line is 1-based and must be at least 1".to_owned());
    }
    if let Some(end) = end_line {
        if end < start_line {
            return Err("end_line must be greater than or equal to start_line".to_owned());
        }
    }
    let rel = workspace.relative_display(&target);
    Ok(PreparedTool {
        tool,
        summary: format!("Read {rel}"),
        detail: None,
        warning: None,
        action: Action::ReadFile {
            target,
            rel,
            start_line,
            end_line,
        },
    })
}

fn prepare_write_file(
    tool: ToolKind,
    args: &Map<String, Value>,
    workspace: &Workspace,
) -> Result<PreparedTool, String> {
    let raw_path = required_str(args, "path")?;
    let content = required_str(args, "content")?;
    if content.len() > MAX_WRITE_BYTES {
        return Err(format!(
            "content is too large ({} bytes; limit {MAX_WRITE_BYTES} bytes). Write a smaller file or use run_command for generated artefacts.",
            content.len()
        ));
    }
    let target = workspace.resolve_for_write(raw_path)?;
    let rel = workspace.relative_display(&target);
    let existed = target.exists();
    let old = if existed {
        Some(fs::read_text_file(&target, MAX_EDIT_FILE_BYTES)?)
    } else {
        None
    };
    if old.as_deref() == Some(content) {
        return Ok(PreparedTool {
            tool,
            summary: format!("No changes · {rel}"),
            detail: None,
            warning: None,
            action: Action::Noop {
                message: format!("No changes: {rel} already has this content."),
            },
        });
    }
    let diff = fs::diff_text(old.as_deref().unwrap_or(""), content, &rel);
    let verb = if existed { "Write" } else { "Create" };
    let summary = format!("{verb} {rel} (+{} -{})", diff.added, diff.removed);
    let detail = format!(
        "Path: {rel}\nMode: {}\n\n{}",
        if existed {
            "overwrite"
        } else {
            "create new file"
        },
        diff.preview
    );
    Ok(PreparedTool {
        tool,
        summary,
        detail: Some(sanitize_keep_tabs(&detail)),
        warning: existed.then(|| "This replaces the entire existing file.".to_owned()),
        action: Action::WriteFile {
            target,
            rel,
            content: content.to_owned(),
            existed,
            added: diff.added,
            removed: diff.removed,
        },
    })
}

fn prepare_edit_file(
    tool: ToolKind,
    args: &Map<String, Value>,
    workspace: &Workspace,
) -> Result<PreparedTool, String> {
    let raw_path = required_str(args, "path")?;
    let old_string = required_str(args, "old_string")?;
    let new_string = required_str(args, "new_string")?;
    let replace_all = optional_bool(args, "replace_all", false)?;
    if old_string.is_empty() {
        return Err(
            "old_string must not be empty; use write_file to create or replace a file".to_owned(),
        );
    }
    if old_string == new_string {
        return Err("old_string and new_string are identical; nothing to change".to_owned());
    }
    let target = workspace.resolve_for_write(raw_path)?;
    if !target.exists() {
        return Err(format!(
            "file '{raw_path}' does not exist; use write_file to create it"
        ));
    }
    let rel = workspace.relative_display(&target);
    let old_content = fs::read_text_file(&target, MAX_EDIT_FILE_BYTES)?;
    let occurrences = old_content.matches(old_string).count();
    if occurrences == 0 {
        return Err(format!(
            "old_string was not found in {rel}. Read the file again and match whitespace and tabs exactly."
        ));
    }
    if occurrences > 1 && !replace_all {
        return Err(format!(
            "old_string occurs {occurrences} times in {rel}; add more surrounding context or set replace_all to true"
        ));
    }
    let new_content = if replace_all {
        old_content.replace(old_string, new_string)
    } else {
        old_content.replacen(old_string, new_string, 1)
    };
    if new_content.len() > MAX_EDIT_FILE_BYTES {
        return Err(format!(
            "resulting file is too large ({} bytes; limit {MAX_EDIT_FILE_BYTES})",
            new_content.len()
        ));
    }
    let diff: DiffInfo = fs::diff_text(&old_content, &new_content, &rel);
    let summary = format!("Edit {rel} (+{} -{})", diff.added, diff.removed);
    let detail = format!("Path: {rel}\n\n{}", diff.preview);
    Ok(PreparedTool {
        tool,
        summary,
        detail: Some(sanitize_keep_tabs(&detail)),
        warning: None,
        action: Action::EditFile {
            target,
            rel,
            new_content,
            added: diff.added,
            removed: diff.removed,
        },
    })
}

fn prepare_list_dir(
    tool: ToolKind,
    args: &Map<String, Value>,
    workspace: &Workspace,
) -> Result<PreparedTool, String> {
    let raw_path = optional_str(args, "path")?.unwrap_or(".");
    let target = workspace.resolve_existing_dir(raw_path)?;
    let depth = match optional_u64(args, "depth")? {
        Some(value) if (1..=4).contains(&value) => value as usize,
        Some(_) => return Err("depth must be between 1 and 4".to_owned()),
        None => 2,
    };
    let limit = match optional_u64(args, "limit")? {
        Some(value) if (10..=400).contains(&value) => value as usize,
        Some(_) => return Err("limit must be between 10 and 400".to_owned()),
        None => 200,
    };
    let rel = workspace.relative_display(&target);
    Ok(PreparedTool {
        tool,
        summary: if rel == "." {
            "List workspace".to_owned()
        } else {
            format!("List {rel}")
        },
        detail: None,
        warning: None,
        action: Action::ListDir {
            target,
            rel,
            depth,
            limit,
        },
    })
}

fn prepare_find_files(
    tool: ToolKind,
    args: &Map<String, Value>,
    workspace: &Workspace,
) -> Result<PreparedTool, String> {
    let pattern = required_str(args, "pattern")?.trim();
    let (matcher, name_only) = fs::compile_glob(pattern)?;
    let raw_path = optional_str(args, "path")?.unwrap_or(".");
    let target = workspace.resolve_existing_dir(raw_path)?;
    let rel = workspace.relative_display(&target);
    let base = if rel == "." {
        String::new()
    } else {
        format!(" in {rel}")
    };
    Ok(PreparedTool {
        tool,
        summary: format!("Find {pattern}{base}"),
        detail: None,
        warning: None,
        action: Action::FindFiles {
            target,
            pattern: pattern.to_owned(),
            matcher,
            name_only,
        },
    })
}

fn prepare_search_text(
    tool: ToolKind,
    args: &Map<String, Value>,
    workspace: &Workspace,
) -> Result<PreparedTool, String> {
    let pattern = required_str(args, "pattern")?;
    if pattern.is_empty() {
        return Err("pattern must not be empty".to_owned());
    }
    if pattern.len() > 512 {
        return Err("pattern is too long (max 512 bytes)".to_owned());
    }
    let use_regex = optional_bool(args, "regex", false)?;
    let case_sensitive = optional_bool(args, "case_sensitive", true)?;
    let max_results = match optional_u64(args, "max_results")? {
        Some(value) if (1..=300).contains(&value) => value as usize,
        Some(_) => return Err("max_results must be between 1 and 300".to_owned()),
        None => 100,
    };
    let expression = if use_regex {
        pattern.to_owned()
    } else {
        regex::escape(pattern)
    };
    let regex = RegexBuilder::new(&expression)
        .case_insensitive(!case_sensitive)
        .size_limit(2 * 1024 * 1024)
        .build()
        .map_err(|error| format!("invalid regular expression: {error}"))?;
    let (glob, glob_name_only) = match optional_str(args, "glob")? {
        Some(glob) if !glob.trim().is_empty() => {
            let (matcher, name_only) = fs::compile_glob(glob.trim())?;
            (Some(matcher), name_only)
        }
        _ => (None, false),
    };
    let raw_path = optional_str(args, "path")?.unwrap_or(".");
    let target = workspace.resolve_existing_dir(raw_path)?;
    Ok(PreparedTool {
        tool,
        summary: format!("Search \"{}\"", short_inline(pattern, 48)),
        detail: None,
        warning: None,
        action: Action::SearchText {
            target,
            pattern: pattern.to_owned(),
            regex,
            glob,
            glob_name_only,
            max_results,
        },
    })
}

fn command_warning(command: &str) -> Option<String> {
    let lower = command.to_ascii_lowercase();
    let risky = [
        "rm -rf",
        "rm -fr",
        "git reset --hard",
        "git clean -f",
        "git push --force",
        "git push -f",
        "chmod -r",
        "chown -r",
        "find . -delete",
        "truncate ",
    ];
    if risky.iter().any(|needle| lower.contains(needle)) {
        Some(
            "This command can delete or overwrite data. Review it carefully before approving."
                .to_owned(),
        )
    } else {
        None
    }
}

fn prepare_run_command(
    tool: ToolKind,
    args: &Map<String, Value>,
    workspace: &Workspace,
    config: &Config,
) -> Result<PreparedTool, String> {
    let command = required_str(args, "command")?.trim();
    if command.is_empty() {
        return Err("command must not be empty".to_owned());
    }
    if command.len() > 16 * 1024 {
        return Err("command is too long (max 16 KiB)".to_owned());
    }
    let timeout_secs = match optional_u64(args, "timeout_secs")? {
        Some(value) if (1..=3600).contains(&value) => value,
        Some(_) => return Err("timeout_secs must be between 1 and 3600".to_owned()),
        None => config.command_timeout_secs,
    };
    check_command_policy(command)?;
    let sandbox = match sandbox_status(config) {
        shell::SandboxStatus::Seatbelt => "Seatbelt active — writes are limited to the workspace, temp, and dev caches; credential stores are not readable",
        shell::SandboxStatus::Off => "disabled by configuration (approval-only)",
        shell::SandboxStatus::Unavailable => "not available on this platform (approval-only)",
    };
    let detail = format!(
        "$ {command}\n\ncwd: {}\ntimeout: {timeout_secs}s\nsandbox: {sandbox}\nenvironment: variables containing KEY, TOKEN, SECRET, PASSWORD, AUTH, COOKIE, or PRIVATE are removed",
        workspace.root().display()
    );
    let summary = format!("Run: {}", short_inline(command, 72));
    Ok(PreparedTool {
        tool,
        summary,
        detail: Some(sanitize_keep_tabs(&detail)),
        warning: command_warning(command),
        action: Action::RunCommand {
            command: command.to_owned(),
            timeout_secs,
        },
    })
}

fn prepare_update_plan(tool: ToolKind, args: &Map<String, Value>) -> Result<PreparedTool, String> {
    if let Some(explanation) = optional_str(args, "explanation")? {
        if explanation.chars().count() > 1000 {
            return Err("explanation is too long (max 1000 characters)".to_owned());
        }
    }
    let Some(items) = args.get("plan").and_then(Value::as_array) else {
        return Err("missing required argument 'plan' (an array of steps)".to_owned());
    };
    if items.is_empty() {
        return Err("plan must contain at least one step".to_owned());
    }
    if items.len() > 20 {
        return Err("plan may contain at most 20 steps".to_owned());
    }
    let mut steps = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let Some(object) = item.as_object() else {
            return Err(format!(
                "plan[{index}] must be an object with step and status"
            ));
        };
        let step = required_str(object, "step")?.trim();
        if step.is_empty() {
            return Err(format!("plan[{index}].step must not be empty"));
        }
        if step.chars().count() > 300 {
            return Err(format!(
                "plan[{index}].step is too long (max 300 characters)"
            ));
        }
        let status_raw = required_str(object, "status")?;
        let status = PlanStatus::parse(status_raw).ok_or_else(|| {
            format!("plan[{index}].status must be pending, in_progress, or completed")
        })?;
        steps.push(PlanStep {
            step: one_line(step),
            status,
        });
    }
    let done = steps
        .iter()
        .filter(|step| step.status == PlanStatus::Completed)
        .count();
    let summary = format!("Update plan · {done}/{} completed", steps.len());
    Ok(PreparedTool {
        tool,
        summary,
        detail: None,
        warning: None,
        action: Action::UpdatePlan { steps },
    })
}

// ---------------------------------------------------------------------------
// Execution
// ---------------------------------------------------------------------------

/// Execute a prepared tool call. Errors are returned as human-readable strings
/// so the agent can report them to the model and recover.
#[allow(clippy::unnecessary_wraps)]
pub fn execute(
    prepared: PreparedTool,
    workspace: &Workspace,
    paths: &Paths,
    config: &Config,
    cancel: &AtomicBool,
) -> Result<ToolOutcome, String> {
    if cancel.load(Ordering::Relaxed) {
        return Ok(ToolOutcome::failure(
            "Cancelled",
            "Error: command cancelled by user.",
        ));
    }
    match prepared.action {
        Action::Noop { message } => Ok(ToolOutcome::success(prepared.summary, message)),
        Action::ReadFile {
            target,
            rel,
            start_line,
            end_line,
        } => {
            let (output, summary) = fs::read_window(&target, &rel, start_line, end_line)?;
            Ok(ToolOutcome::success(summary, output))
        }
        Action::WriteFile {
            target,
            rel,
            content,
            existed,
            added,
            removed,
        } => {
            let mode = existing_mode(&target, 0o644);
            atomic_write(&target, content.as_bytes(), mode)
                .map_err(|error| format!("cannot write {rel}: {error}"))?;
            let summary = format!(
                "{} {rel} (+{added} -{removed})",
                if existed { "Wrote" } else { "Created" }
            );
            let output = format!(
                "{} {rel} ({} bytes, +{added} -{removed} lines).",
                if existed { "Wrote" } else { "Created" },
                content.len()
            );
            let mut outcome = ToolOutcome::success(summary, output);
            outcome.change = Some(FileChange {
                path: rel,
                added: added as u64,
                removed: removed as u64,
                kind: if existed {
                    "written".to_owned()
                } else {
                    "created".to_owned()
                },
            });
            Ok(outcome)
        }
        Action::EditFile {
            target,
            rel,
            new_content,
            added,
            removed,
        } => {
            let mode = existing_mode(&target, 0o644);
            atomic_write(&target, new_content.as_bytes(), mode)
                .map_err(|error| format!("cannot write {rel}: {error}"))?;
            let summary = format!("Edited {rel} (+{added} -{removed})");
            let output = format!("Edited {rel} (+{added} -{removed} lines).");
            let mut outcome = ToolOutcome::success(summary, output);
            outcome.change = Some(FileChange {
                path: rel,
                added: added as u64,
                removed: removed as u64,
                kind: "edited".to_owned(),
            });
            Ok(outcome)
        }
        Action::ListDir {
            target,
            rel,
            depth,
            limit,
        } => {
            let (output, count, _) = fs::list_directory(&target, depth, limit)?;
            let location = if rel == "." {
                "workspace".to_owned()
            } else {
                rel
            };
            Ok(ToolOutcome::success(
                format!("Listed {count} entries · {location}"),
                output,
            ))
        }
        Action::FindFiles {
            target,
            pattern,
            matcher,
            name_only,
        } => {
            let (output, count, _) =
                fs::find_files(workspace.root(), &target, &matcher, name_only)?;
            Ok(ToolOutcome::success(
                format!("Found {count} files · {pattern}"),
                output,
            ))
        }
        Action::SearchText {
            target,
            pattern,
            regex,
            glob,
            glob_name_only,
            max_results,
        } => {
            let (output, count, _) = fs::search_text(
                workspace.root(),
                &target,
                &regex,
                glob.as_ref(),
                glob_name_only,
                max_results,
            )?;
            Ok(ToolOutcome::success(
                format!("Found {count} matches · {}", short_inline(&pattern, 40)),
                output,
            ))
        }
        Action::RunCommand {
            command,
            timeout_secs,
        } => {
            let result = run_shell(
                workspace.root(),
                &command,
                Duration::from_secs(timeout_secs),
                config,
                paths,
                cancel,
            )?;
            Ok(run_command_outcome(&command, timeout_secs, &result))
        }
        Action::UpdatePlan { steps } => {
            let total = steps.len();
            let done = steps
                .iter()
                .filter(|step| step.status == PlanStatus::Completed)
                .count();
            let output = format_plan(&steps);
            let mut outcome =
                ToolOutcome::success(format!("Updated plan · {done}/{total} completed"), output);
            outcome.plan = Some(steps);
            Ok(outcome)
        }
    }
}

fn existing_mode(target: &std::path::Path, default: u32) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(target) {
            return meta.permissions().mode() & 0o777;
        }
    }
    let _ = target;
    default
}

fn run_command_outcome(
    command: &str,
    timeout_secs: u64,
    result: &shell::ShellResult,
) -> ToolOutcome {
    let mut sections = Vec::new();
    if !result.stdout.trim_end().is_empty() {
        sections.push(format!("stdout:\n{}", result.stdout.trim_end()));
    }
    if !result.stderr.trim_end().is_empty() {
        sections.push(format!("stderr:\n{}", result.stderr.trim_end()));
    }
    if sections.is_empty() {
        sections.push("(no output)".to_owned());
    }
    let exit_label = result
        .exit_code
        .map_or_else(|| "signal".to_owned(), |code| code.to_string());
    let mut notes = Vec::new();
    if result.timed_out {
        notes.push(format!(
            "command timed out after {timeout_secs}s and was killed"
        ));
    }
    if result.cancelled {
        notes.push("command was cancelled by the user and killed".to_owned());
    }
    if result.stdout_truncated {
        notes.push("stdout was truncated after 1 MiB".to_owned());
    }
    if result.stderr_truncated {
        notes.push("stderr was truncated after 1 MiB".to_owned());
    }
    let mut output = format!(
        "$ {command}\nexit_code: {exit_label}\nduration_ms: {}\nsandbox: {}\n\n{}",
        result.duration_ms,
        if result.sandboxed { "seatbelt" } else { "none" },
        sections.join("\n\n")
    );
    for note in &notes {
        output.push_str(&format!("\n[{note}]"));
    }
    let seconds = result.duration_ms as f64 / 1000.0;
    let summary = if result.cancelled {
        format!("Cancelled · {}", short_inline(command, 48))
    } else if result.timed_out {
        format!(
            "Timed out after {timeout_secs}s · {}",
            short_inline(command, 48)
        )
    } else {
        format!(
            "{} · exit {exit_label} · {seconds:.1}s",
            short_inline(command, 56)
        )
    };
    let mut outcome = if result.success() {
        ToolOutcome::success(summary, output)
    } else {
        ToolOutcome::failure(summary, output)
    };
    let _ = &mut outcome;
    outcome
}

/// Render a plan as a compact checklist for tool output.
pub fn format_plan(steps: &[PlanStep]) -> String {
    if steps.is_empty() {
        return "(plan cleared)".to_owned();
    }
    steps
        .iter()
        .map(|step| {
            let mark = match step.status {
                PlanStatus::Pending => "[ ]",
                PlanStatus::InProgress => "[~]",
                PlanStatus::Completed => "[x]",
            };
            format!("{mark} {}", step.step)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Bound tool output before sending it to the model.
pub fn bound_tool_output(output: &str, max_chars: usize) -> String {
    let (bounded, omitted) = truncate_middle(output, max_chars);
    if omitted == 0 {
        bounded
    } else {
        format!("{bounded}\n[output truncated: {omitted} characters omitted]")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SandboxMode;

    fn setup() -> (
        tempfile::TempDir,
        tempfile::TempDir,
        Workspace,
        Paths,
        Config,
    ) {
        let workspace_dir = tempfile::tempdir().unwrap();
        let home_dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(workspace_dir.path().join("src")).unwrap();
        std::fs::write(
            workspace_dir.path().join("src/lib.rs"),
            "pub fn one() -> i32 { 1 }\n",
        )
        .unwrap();
        let workspace = Workspace::new(workspace_dir.path()).unwrap();
        let paths = Paths::from_root(home_dir.path());
        let config = Config {
            sandbox: SandboxMode::Off,
            ..Config::default()
        };
        (workspace_dir, home_dir, workspace, paths, config)
    }

    fn call(name: &str, args: Value) -> ToolCall {
        ToolCall {
            id: "call_test".to_owned(),
            name: name.to_owned(),
            arguments: args.to_string(),
        }
    }

    #[test]
    fn schemas_exclude_mutating_tools_in_readonly_mode() {
        let all = tool_specs(Mode::Ask);
        assert_eq!(all.len(), 8);
        let readonly = tool_specs(Mode::ReadOnly);
        let names: Vec<String> = readonly
            .iter()
            .map(|spec| spec["function"]["name"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            names,
            vec![
                "read_file",
                "list_dir",
                "find_files",
                "search_text",
                "update_plan"
            ]
        );
    }

    #[test]
    fn read_then_edit_roundtrip_requires_approval_preview() {
        let (ws_dir, _home, workspace, paths, config) = setup();
        let cancel = AtomicBool::new(false);

        let read = prepare(
            &call("read_file", json!({"path": "src/lib.rs"})),
            &workspace,
            &config,
        )
        .unwrap();
        assert!(!read.needs_approval());
        let outcome = execute(read, &workspace, &paths, &config, &cancel).unwrap();
        assert!(outcome.ok);
        assert!(outcome.output.contains("1: pub fn one()"));

        let edit = prepare(
            &call(
                "edit_file",
                json!({"path": "src/lib.rs", "old_string": "one", "new_string": "two"}),
            ),
            &workspace,
            &config,
        )
        .unwrap();
        assert!(edit.needs_approval());
        let approval = edit.approval_request().unwrap();
        assert!(approval.detail.contains("-pub fn one()"));
        assert!(approval.detail.contains("+pub fn two()"));
        let outcome = execute(edit, &workspace, &paths, &config, &cancel).unwrap();
        assert!(outcome.ok);
        let change = outcome.change.unwrap();
        assert_eq!(change.kind, "edited");
        assert_eq!(change.path, "src/lib.rs");
        assert_eq!(
            std::fs::read_to_string(ws_dir.path().join("src/lib.rs")).unwrap(),
            "pub fn two() -> i32 { 1 }\n"
        );
    }

    #[test]
    fn edit_rejects_missing_ambiguous_and_identical_matches() {
        let (_ws_dir, _home, workspace, _paths, config) = setup();
        std::fs::write(workspace.root().join("dup.txt"), "x x x\n").unwrap();
        let ambiguous = prepare(
            &call(
                "edit_file",
                json!({"path":"dup.txt","old_string":"x","new_string":"y"}),
            ),
            &workspace,
            &config,
        )
        .unwrap_err();
        assert!(ambiguous.contains("occurs 3 times"));
        let missing = prepare(
            &call(
                "edit_file",
                json!({"path":"dup.txt","old_string":"zzz","new_string":"y"}),
            ),
            &workspace,
            &config,
        )
        .unwrap_err();
        assert!(missing.contains("not found"));
        let identical = prepare(
            &call(
                "edit_file",
                json!({"path":"dup.txt","old_string":"x","new_string":"x"}),
            ),
            &workspace,
            &config,
        )
        .unwrap_err();
        assert!(identical.contains("identical"));
        let all = prepare(
            &call(
                "edit_file",
                json!({"path":"dup.txt","old_string":"x","new_string":"y","replace_all":true}),
            ),
            &workspace,
            &config,
        )
        .unwrap();
        assert!(all.needs_approval());
    }

    #[test]
    fn write_file_creates_parents_and_noop_when_unchanged() {
        let (ws_dir, _home, workspace, paths, config) = setup();
        let cancel = AtomicBool::new(false);
        let write = prepare(
            &call(
                "write_file",
                json!({"path":"nested/dir/new.txt","content":"hello\n"}),
            ),
            &workspace,
            &config,
        )
        .unwrap();
        assert!(write.needs_approval());
        let approval = write.approval_request().unwrap();
        assert!(approval.detail.contains("create new file"));
        assert!(approval.detail.contains("+hello"));
        let outcome = execute(write, &workspace, &paths, &config, &cancel).unwrap();
        assert!(outcome.ok);
        assert_eq!(outcome.change.unwrap().kind, "created");
        assert_eq!(
            std::fs::read_to_string(ws_dir.path().join("nested/dir/new.txt")).unwrap(),
            "hello\n"
        );

        let noop = prepare(
            &call(
                "write_file",
                json!({"path":"nested/dir/new.txt","content":"hello\n"}),
            ),
            &workspace,
            &config,
        )
        .unwrap();
        assert!(!noop.needs_approval());
        let outcome = execute(noop, &workspace, &paths, &config, &cancel).unwrap();
        assert!(outcome.ok);
        assert!(outcome.output.contains("No changes"));
    }

    #[test]
    fn mutating_tools_refuse_paths_outside_workspace_and_dot_git() {
        let (_ws_dir, _home, workspace, _paths, config) = setup();
        for args in [
            json!({"path":"../escape.txt","content":"x"}),
            json!({"path":"/etc/evil","content":"x"}),
            json!({"path":".git/hooks/pre-commit","content":"x"}),
        ] {
            assert!(prepare(&call("write_file", args), &workspace, &config).is_err());
        }
        assert!(prepare(
            &call("read_file", json!({"path":"../../etc/passwd"})),
            &workspace,
            &config
        )
        .is_err());
    }

    #[test]
    fn invalid_arguments_produce_actionable_errors() {
        let (_ws_dir, _home, workspace, _paths, config) = setup();
        let bad_json = ToolCall {
            id: "c".to_owned(),
            name: "read_file".to_owned(),
            arguments: "{not json".to_owned(),
        };
        assert!(prepare(&bad_json, &workspace, &config)
            .unwrap_err()
            .contains("not valid JSON"));
        assert!(prepare(&call("read_file", json!({})), &workspace, &config)
            .unwrap_err()
            .contains("missing required"));
        assert!(
            prepare(&call("read_file", json!({"path": 5})), &workspace, &config)
                .unwrap_err()
                .contains("must be a string")
        );
        assert!(prepare(&call("nope", json!({})), &workspace, &config)
            .unwrap_err()
            .contains("unknown tool"));
        assert!(
            prepare(&call("list_dir", json!({"depth": 9})), &workspace, &config)
                .unwrap_err()
                .contains("depth")
        );
        assert!(prepare(
            &call("search_text", json!({"pattern":"(", "regex":true})),
            &workspace,
            &config
        )
        .is_err());
    }

    #[test]
    fn blocked_commands_are_refused_before_approval() {
        let (_ws_dir, _home, workspace, _paths, config) = setup();
        let err = prepare(
            &call("run_command", json!({"command":"sudo rm -rf /"})),
            &workspace,
            &config,
        )
        .unwrap_err();
        assert!(err.contains("Blocked by command safety policy"));
    }

    #[test]
    fn run_command_reports_output_and_detects_risky_commands() {
        let (_ws_dir, _home, workspace, paths, config) = setup();
        let cancel = AtomicBool::new(false);
        let prepared = prepare(
            &call("run_command", json!({"command":"echo hi && exit 2"})),
            &workspace,
            &config,
        )
        .unwrap();
        assert!(prepared.needs_approval());
        let approval = prepared.approval_request().unwrap();
        assert!(approval.detail.contains("echo hi && exit 2"));
        let outcome = execute(prepared, &workspace, &paths, &config, &cancel).unwrap();
        assert!(!outcome.ok);
        assert!(outcome.output.contains("exit_code: 2"));
        assert!(outcome.output.contains("stdout:\nhi"));
        let risky = prepare(
            &call("run_command", json!({"command":"rm -rf ./target"})),
            &workspace,
            &config,
        )
        .unwrap();
        assert!(risky.approval_request().unwrap().warning.is_some());
    }

    #[test]
    fn update_plan_validates_and_formats() {
        let (_ws_dir, _home, workspace, paths, config) = setup();
        let cancel = AtomicBool::new(false);
        let prepared = prepare(
            &call("update_plan", json!({"plan":[{"step":"Read code","status":"completed"},{"step":"Write fix","status":"in_progress"}]})),
            &workspace,
            &config,
        )
        .unwrap();
        assert!(!prepared.needs_approval());
        let outcome = execute(prepared, &workspace, &paths, &config, &cancel).unwrap();
        assert_eq!(outcome.plan.as_ref().unwrap().len(), 2);
        assert!(outcome.output.contains("[x] Read code"));
        assert!(outcome.output.contains("[~] Write fix"));
        assert!(prepare(
            &call("update_plan", json!({"plan":[]})),
            &workspace,
            &config
        )
        .is_err());
        assert!(prepare(
            &call(
                "update_plan",
                json!({"plan":[{"step":"x","status":"bogus"}]})
            ),
            &workspace,
            &config
        )
        .is_err());
        let too_many: Vec<Value> = (0..21)
            .map(|i| json!({"step": format!("s{i}"), "status":"pending"}))
            .collect();
        assert!(prepare(
            &call("update_plan", json!({"plan": too_many})),
            &workspace,
            &config
        )
        .is_err());
    }

    #[test]
    fn list_find_search_tools_execute() {
        let (_ws_dir, _home, workspace, paths, config) = setup();
        let cancel = AtomicBool::new(false);
        let list = prepare(
            &call("list_dir", json!({"path":"src"})),
            &workspace,
            &config,
        )
        .unwrap();
        let outcome = execute(list, &workspace, &paths, &config, &cancel).unwrap();
        assert!(outcome.ok);
        assert!(outcome.output.contains("lib.rs"));
        let find = prepare(
            &call("find_files", json!({"pattern":"*.rs"})),
            &workspace,
            &config,
        )
        .unwrap();
        let outcome = execute(find, &workspace, &paths, &config, &cancel).unwrap();
        assert!(outcome.output.contains("src/lib.rs"));
        let search = prepare(
            &call("search_text", json!({"pattern":"pub fn","glob":"*.rs"})),
            &workspace,
            &config,
        )
        .unwrap();
        let outcome = execute(search, &workspace, &paths, &config, &cancel).unwrap();
        assert!(outcome.output.contains("src/lib.rs:1: pub fn one()"));
    }

    #[test]
    fn bound_tool_output_keeps_head_and_tail() {
        let text: String = ('a'..='z').cycle().take(5000).collect();
        let bounded = bound_tool_output(&text, 200);
        assert!(bounded.contains("characters omitted"));
        assert!(bounded.len() <= 400);
    }
}
