//! HTTP client for the OpenAI Chat Completions protocol used by both
//! DeepSeek's official API and the OpenCode Console gateway.
//!
//! Key protocol details handled here:
//!
//! * SSE streaming with usage, reasoning, and fragmented tool-call deltas
//! * DeepSeek `reasoning_content` replay requirement when tools are present
//! * DeepSeek `thinking` / `reasoning_effort` request extensions
//! * OpenCode's `x-opencode-session` header and billing metadata
//! * safe retries (only before any output has been produced), honoring
//!   `Retry-After` for rate limits and transient server errors
//! * strict HTTPS-only endpoints (loopback HTTP excepted), no redirects

use std::collections::BTreeMap;
use std::io::{BufReader, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, RETRY_AFTER, USER_AGENT};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::auth::ApiKey;
use crate::config::{Effort, ThinkingMode};
use crate::error::{AsterError, Result};
use crate::models::{parse_remote_models, RemoteModel};
use crate::provider::{Endpoint, ProviderKind};
use crate::sanitize::{one_line, redact_secret, short_inline};
use crate::sse::SseReader;
use crate::util::{now_unix, random_hex};

pub const USER_AGENT_VALUE: &str = concat!("aster/", env!("CARGO_PKG_VERSION"));
const MAX_ERROR_BODY_BYTES: u64 = 64 * 1024;
const MAX_JSON_BODY_BYTES: u64 = 16 * 1024 * 1024;
const MAX_MODELS_BODY_BYTES: u64 = 4 * 1024 * 1024;
const CONNECT_TIMEOUT_SECS: u64 = 20;
const MAX_RETRY_DELAY_SECS: u64 = 60;

/// A tool call emitted by the model.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

/// One message in the conversation history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    /// `user`, `assistant`, or `tool`.
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    /// DeepSeek reasoning content. Always replayed for DeepSeek requests that
    /// include tools (an empty string is valid and required for consistency).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_content: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

impl ChatMessage {
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".to_owned(),
            content: Some(content.into()),
            reasoning_content: None,
            tool_calls: Vec::new(),
            tool_call_id: None,
        }
    }

    pub fn assistant(
        content: Option<String>,
        reasoning_content: Option<String>,
        tool_calls: Vec<ToolCall>,
    ) -> Self {
        Self {
            role: "assistant".to_owned(),
            content: Some(content.unwrap_or_default()),
            reasoning_content,
            tool_calls,
            tool_call_id: None,
        }
    }

    pub fn tool(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: "tool".to_owned(),
            content: Some(content.into()),
            reasoning_content: None,
            tool_calls: Vec::new(),
            tool_call_id: Some(tool_call_id.into()),
        }
    }

    pub fn is_user(&self) -> bool {
        self.role == "user"
    }

    pub fn is_assistant(&self) -> bool {
        self.role == "assistant"
    }

    pub fn is_tool(&self) -> bool {
        self.role == "tool"
    }

    /// Convert to the wire shape expected by Chat Completions.
    pub fn to_api_value(&self, include_reasoning: bool) -> Value {
        let mut object = Map::new();
        object.insert("role".to_owned(), Value::String(self.role.clone()));
        match self.role.as_str() {
            "assistant" => {
                object.insert(
                    "content".to_owned(),
                    Value::String(self.content.clone().unwrap_or_default()),
                );
                if include_reasoning {
                    object.insert(
                        "reasoning_content".to_owned(),
                        Value::String(self.reasoning_content.clone().unwrap_or_default()),
                    );
                }
                if !self.tool_calls.is_empty() {
                    let calls: Vec<Value> = self
                        .tool_calls
                        .iter()
                        .map(|call| {
                            json!({
                                "id": call.id,
                                "type": "function",
                                "function": {
                                    "name": call.name,
                                    "arguments": call.arguments,
                                }
                            })
                        })
                        .collect();
                    object.insert("tool_calls".to_owned(), Value::Array(calls));
                }
            }
            "tool" => {
                object.insert(
                    "tool_call_id".to_owned(),
                    Value::String(self.tool_call_id.clone().unwrap_or_default()),
                );
                object.insert(
                    "content".to_owned(),
                    Value::String(self.content.clone().unwrap_or_default()),
                );
            }
            _ => {
                object.insert(
                    "content".to_owned(),
                    Value::String(self.content.clone().unwrap_or_default()),
                );
            }
        }
        Value::Object(object)
    }

    /// Approximate token count (conservative for mixed CJK and ASCII).
    pub fn estimated_tokens(&self) -> usize {
        let mut chars = 0usize;
        let mut wide = 0usize;
        let mut count = |text: &str| {
            for ch in text.chars() {
                chars += 1;
                if !ch.is_ascii() {
                    wide += 1;
                }
            }
        };
        if let Some(content) = &self.content {
            count(content);
        }
        if let Some(reasoning) = &self.reasoning_content {
            count(reasoning);
        }
        for call in &self.tool_calls {
            count(&call.name);
            count(&call.arguments);
        }
        8 + wide + chars.saturating_sub(wide).div_ceil(4)
    }
}

/// Token accounting for one response.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub total_tokens: u64,
    #[serde(default)]
    pub cached_tokens: u64,
    #[serde(default)]
    pub reasoning_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billing_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowance_usd: Option<f64>,
}

impl Usage {
    /// Add another response's usage into a running total.
    pub fn add(&mut self, other: &Self) {
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.total_tokens = self.total_tokens.saturating_add(other.total_tokens);
        self.cached_tokens = self.cached_tokens.saturating_add(other.cached_tokens);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(other.reasoning_tokens);
        self.cost_usd = match (self.cost_usd, other.cost_usd) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(0.0) + b.unwrap_or(0.0)),
        };
        if other.billing_source.is_some() {
            self.billing_source.clone_from(&other.billing_source);
        }
        if other.allowance_usd.is_some() {
            self.allowance_usd =
                Some(self.allowance_usd.unwrap_or(0.0) + other.allowance_usd.unwrap_or(0.0));
        }
    }
}

/// A complete assistant response.
#[derive(Clone, Debug, Default)]
pub struct CompletionResult {
    pub content: String,
    pub reasoning: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub finish_reason: Option<String>,
    pub usage: Option<Usage>,
}

/// Incremental stream output passed to the caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delta {
    Text(String),
    Reasoning(String),
}

/// Broad classification of API failures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApiErrorKind {
    Auth,
    Balance,
    Forbidden,
    NotFound,
    BadRequest,
    RateLimit,
    Server,
    Network,
    Protocol,
    Config,
    Cancelled,
}

/// A sanitised, user-presentable API error.
#[derive(Clone, Debug)]
pub struct ApiError {
    pub kind: ApiErrorKind,
    pub message: String,
    pub status: Option<u16>,
    pub retry_after_secs: Option<u64>,
    pub retryable: bool,
}

impl ApiError {
    pub fn new(kind: ApiErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            status: None,
            retry_after_secs: None,
            retryable: false,
        }
    }

    pub fn cancelled() -> Self {
        Self::new(ApiErrorKind::Cancelled, "Request cancelled")
    }

    pub fn protocol(message: impl Into<String>) -> Self {
        Self::new(ApiErrorKind::Protocol, message)
    }

    fn retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }

    fn with_status(mut self, status: u16) -> Self {
        self.status = Some(status);
        self
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {}

// ---------------------------------------------------------------------------
// Usage / content parsing helpers
// ---------------------------------------------------------------------------

fn u64_at(value: &Value, pointer: &str) -> Option<u64> {
    value.pointer(pointer).and_then(|item| {
        item.as_u64()
            .or_else(|| item.as_i64().and_then(|n| u64::try_from(n).ok()))
            .or_else(|| item.as_f64().filter(|n| *n >= 0.0).map(|n| n as u64))
    })
}

fn f64_at(value: &Value, pointer: &str) -> Option<f64> {
    value.pointer(pointer).and_then(|item| {
        item.as_f64()
            .or_else(|| item.as_str().and_then(|s| s.parse::<f64>().ok()))
    })
}

/// Parse a usage object from a full response or a streaming chunk.
pub fn parse_usage(value: &Value) -> Option<Usage> {
    if !value.is_object() {
        return None;
    }
    let input = u64_at(value, "/prompt_tokens").unwrap_or(0);
    let output = u64_at(value, "/completion_tokens").unwrap_or(0);
    let total = u64_at(value, "/total_tokens").unwrap_or(input.saturating_add(output));
    let cached = u64_at(value, "/prompt_tokens_details/cached_tokens")
        .or_else(|| u64_at(value, "/prompt_cache_hit_tokens"))
        .unwrap_or(0);
    let reasoning = u64_at(value, "/completion_tokens_details/reasoning_tokens").unwrap_or(0);
    let cost = f64_at(value, "/cost");
    let billing_source = value
        .pointer("/opencode/billing_source")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let allowance = f64_at(value, "/opencode/allowance");
    Some(Usage {
        input_tokens: input,
        output_tokens: output,
        total_tokens: total,
        cached_tokens: cached,
        reasoning_tokens: reasoning,
        cost_usd: cost,
        billing_source,
        allowance_usd: allowance,
    })
}

fn text_from_value(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Array(parts) => {
            let mut out = String::new();
            for part in parts {
                if let Some(text) = part.as_str() {
                    out.push_str(text);
                } else if let Some(text) = part.get("text").and_then(Value::as_str) {
                    out.push_str(text);
                }
            }
            if out.is_empty() {
                None
            } else {
                Some(out)
            }
        }
        _ => None,
    }
}

fn extract_error_detail(value: &Value) -> Option<String> {
    let candidate = value.get("error").unwrap_or(value);
    if let Some(text) = candidate.as_str() {
        return Some(text.to_owned());
    }
    for pointer in ["/message", "/detail", "/msg"] {
        if let Some(text) = candidate.pointer(pointer).and_then(Value::as_str) {
            return Some(text.to_owned());
        }
    }
    None
}

fn error_message_from_body(body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<Value>(body) {
        if let Some(detail) = extract_error_detail(&value) {
            let clean = one_line(&detail);
            if !clean.is_empty() {
                return short_inline(&clean, 600);
            }
        }
    }
    let clean = one_line(body);
    if clean.is_empty() {
        "no error details were returned".to_owned()
    } else {
        short_inline(&clean, 400)
    }
}

fn protocol_error_from_value(value: &Value) -> Option<ApiError> {
    let is_error_type = value.get("type").and_then(Value::as_str) == Some("error");
    let has_error = value.get("error").is_some_and(|error| !error.is_null());
    if !is_error_type && !has_error {
        return None;
    }
    let detail = extract_error_detail(value).unwrap_or_else(|| "unknown stream error".to_owned());
    let detail = short_inline(&detail, 600);
    let lower = detail.to_ascii_lowercase();
    let kind = if lower.contains("rate limit") || lower.contains("too many requests") {
        ApiErrorKind::RateLimit
    } else if lower.contains("overload")
        || lower.contains("server error")
        || lower.contains("temporarily")
        || lower.contains("timeout")
        || lower.contains("timed out")
    {
        ApiErrorKind::Server
    } else if lower.contains("invalid api key") || lower.contains("authentication") {
        ApiErrorKind::Auth
    } else {
        ApiErrorKind::Protocol
    };
    let retryable = matches!(kind, ApiErrorKind::RateLimit | ApiErrorKind::Server);
    Some(ApiError::new(kind, format!("Provider error: {detail}")).retryable(retryable))
}

fn error_from_http(status: u16, body: &str, retry_after_secs: Option<u64>) -> ApiError {
    let detail = error_message_from_body(body);
    let detail_lower = detail.to_ascii_lowercase();
    let free_model_hint = detail_lower.contains("free")
        && (detail_lower.contains("opencode") || detail_lower.contains("free usage"));
    let (kind, message, retryable) = match status {
        300..=399 => (
            ApiErrorKind::Protocol,
            format!(
                "Unexpected HTTP redirect ({status}) was blocked for safety. Use the final endpoint URL directly."
            ),
            false,
        ),
        401 => (
            ApiErrorKind::Auth,
            format!(
                "Authentication failed (401): {detail} Check the API key with `aster auth status`."
            ),
            false,
        ),
        402 => (
            ApiErrorKind::Balance,
            format!("Insufficient balance (402): {detail}"),
            false,
        ),
        403 => (
            ApiErrorKind::Forbidden,
            if free_model_hint {
                format!(
                    "Access denied (403): {detail} OpenCode free models are normally restricted to the official OpenCode client; choose a paid or Go model if this key is refused."
                )
            } else {
                format!(
                    "Access denied (403): {detail} Check that your API key has access to this model and plan."
                )
            },
            false,
        ),
        404 => (
            ApiErrorKind::NotFound,
            format!("Not found (404): {detail} Check the model id and API endpoint."),
            false,
        ),
        408 => (
            ApiErrorKind::Server,
            format!("Request timed out on the provider side (408): {detail}"),
            true,
        ),
        409 | 400 | 413 | 422 => (
            ApiErrorKind::BadRequest,
            format!("Request rejected ({status}): {detail}"),
            false,
        ),
        429 => (
            ApiErrorKind::RateLimit,
            if free_model_hint {
                format!(
                    "Rate limited (429): {detail} OpenCode free models are limited-time promotions normally restricted to the official OpenCode client; choose a paid or Go model if this key is refused."
                )
            } else {
                format!("Rate limited (429): {detail}")
            },
            true,
        ),
        500..=599 => (
            ApiErrorKind::Server,
            format!("Provider error ({status}): {detail}"),
            true,
        ),
        _ => (
            ApiErrorKind::Protocol,
            format!("Unexpected HTTP status {status}: {detail}"),
            false,
        ),
    };
    let mut error = ApiError::new(kind, message)
        .with_status(status)
        .retryable(retryable);
    error.retry_after_secs = retry_after_secs;
    error
}

fn parse_retry_after(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    let value = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(seconds) = value.parse::<f64>() {
        if seconds.is_finite() && seconds >= 0.0 {
            return Some(seconds.ceil() as u64);
        }
    }
    // Retry-After may also be an HTTP date. Without a date parser we fall
    // back to bounded exponential backoff rather than guessing.
    None
}

// ---------------------------------------------------------------------------
// Streaming accumulation
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ToolCallAccum {
    id: Option<String>,
    name: String,
    arguments: String,
}

#[derive(Default)]
struct StreamAccumulator {
    content: String,
    reasoning: String,
    tool_calls: BTreeMap<usize, ToolCallAccum>,
    finish_reason: Option<String>,
    usage: Option<Usage>,
    emitted_any: bool,
    emitted_tool_arguments: bool,
}

impl StreamAccumulator {
    fn merge_name(existing: &mut String, incoming: &str) {
        if incoming.is_empty() {
            return;
        }
        if existing.is_empty() {
            *existing = incoming.to_owned();
        } else if existing == incoming {
            // Repeated full name in every delta: ignore.
        } else if incoming.starts_with(existing.as_str()) {
            *existing = incoming.to_owned();
        } else if !existing.ends_with(incoming) {
            existing.push_str(incoming);
        }
    }

    fn apply_chunk(
        &mut self,
        value: &Value,
        on_delta: &mut dyn FnMut(Delta),
    ) -> std::result::Result<(), ApiError> {
        if let Some(error) = protocol_error_from_value(value) {
            return Err(error);
        }
        if let Some(usage_value) = value.get("usage") {
            if !usage_value.is_null() {
                if let Some(usage) = parse_usage(usage_value) {
                    self.usage = Some(usage);
                }
            }
        }
        let Some(choices) = value.get("choices").and_then(Value::as_array) else {
            return Ok(());
        };
        let Some(choice) = choices.first() else {
            return Ok(());
        };
        if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
            if !reason.is_empty() {
                self.finish_reason = Some(reason.to_owned());
            }
        }
        // Standard streaming deltas.
        if let Some(delta) = choice.get("delta") {
            let reasoning = delta
                .get("reasoning_content")
                .and_then(text_from_value)
                .or_else(|| delta.get("reasoning").and_then(text_from_value));
            if let Some(reasoning) = reasoning {
                if !reasoning.is_empty() {
                    self.reasoning.push_str(&reasoning);
                    self.emitted_any = true;
                    on_delta(Delta::Reasoning(reasoning));
                }
            }
            if let Some(content) = delta.get("content").and_then(text_from_value) {
                if !content.is_empty() {
                    self.content.push_str(&content);
                    self.emitted_any = true;
                    on_delta(Delta::Text(content));
                }
            }
            if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
                self.apply_tool_calls(calls);
            }
        } else if let Some(message) = choice.get("message") {
            // Tolerate gateways that put a complete message in an SSE frame.
            let reasoning = message
                .get("reasoning_content")
                .and_then(text_from_value)
                .or_else(|| message.get("reasoning").and_then(text_from_value));
            if let Some(reasoning) = reasoning {
                if !reasoning.is_empty() {
                    self.reasoning.push_str(&reasoning);
                    self.emitted_any = true;
                    on_delta(Delta::Reasoning(reasoning));
                }
            }
            if let Some(content) = message.get("content").and_then(text_from_value) {
                if !content.is_empty() {
                    self.content.push_str(&content);
                    self.emitted_any = true;
                    on_delta(Delta::Text(content));
                }
            }
            if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
                for (position, call) in calls.iter().enumerate() {
                    let index = call
                        .get("index")
                        .and_then(Value::as_u64)
                        .map_or(position, |n| n as usize);
                    let entry = self.tool_calls.entry(index).or_default();
                    if let Some(id) = call.get("id").and_then(Value::as_str) {
                        if !id.is_empty() {
                            entry.id = Some(id.to_owned());
                        }
                    }
                    if let Some(function) = call.get("function") {
                        if let Some(name) = function.get("name").and_then(Value::as_str) {
                            Self::merge_name(&mut entry.name, name);
                        }
                        match function.get("arguments") {
                            Some(Value::String(arguments)) => entry.arguments.push_str(arguments),
                            Some(Value::Null) | None => {}
                            Some(other) => {
                                if let Ok(serialised) = serde_json::to_string(other) {
                                    entry.arguments.push_str(&serialised);
                                }
                            }
                        }
                    }
                    self.emitted_any = true;
                }
            }
        }
        Ok(())
    }

    fn apply_tool_calls(&mut self, calls: &[Value]) {
        for (position, call) in calls.iter().enumerate() {
            let index = call
                .get("index")
                .and_then(Value::as_u64)
                .map_or(position, |n| n as usize);
            let entry = self.tool_calls.entry(index).or_default();
            if let Some(id) = call.get("id").and_then(Value::as_str) {
                if !id.is_empty() {
                    entry.id = Some(id.to_owned());
                }
            }
            if let Some(function) = call.get("function") {
                if let Some(name) = function.get("name").and_then(Value::as_str) {
                    Self::merge_name(&mut entry.name, name);
                }
                match function.get("arguments") {
                    Some(Value::String(arguments)) => {
                        if !arguments.is_empty() {
                            entry.arguments.push_str(arguments);
                            self.emitted_tool_arguments = true;
                        }
                    }
                    Some(Value::Null) | None => {}
                    Some(other) => {
                        if let Ok(serialised) = serde_json::to_string(other) {
                            entry.arguments.push_str(&serialised);
                            self.emitted_tool_arguments = true;
                        }
                    }
                }
            }
            self.emitted_any = true;
        }
    }

    fn finish(self) -> CompletionResult {
        let tool_calls = self
            .tool_calls
            .into_iter()
            .map(|(index, accum)| ToolCall {
                id: accum.id.unwrap_or_else(|| {
                    format!("call_aster_{}_{}_{}", now_unix(), index, random_hex(3))
                }),
                name: accum.name,
                arguments: if accum.arguments.trim().is_empty() {
                    "{}".to_owned()
                } else {
                    accum.arguments
                },
            })
            .collect();
        CompletionResult {
            content: self.content,
            reasoning: if self.reasoning.is_empty() {
                None
            } else {
                Some(self.reasoning)
            },
            tool_calls,
            finish_reason: self.finish_reason,
            usage: self.usage,
        }
    }
}

/// Parse a non-streaming completion body.
pub fn parse_completion_json(value: &Value) -> std::result::Result<CompletionResult, ApiError> {
    if let Some(error) = protocol_error_from_value(value) {
        return Err(error);
    }
    let Some(choice) = value
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
    else {
        return Err(ApiError::protocol("response did not contain any choices"));
    };
    let message = choice.get("message").cloned().unwrap_or(Value::Null);
    let content = message
        .get("content")
        .and_then(text_from_value)
        .unwrap_or_default();
    let reasoning = message
        .get("reasoning_content")
        .and_then(text_from_value)
        .or_else(|| message.get("reasoning").and_then(text_from_value))
        .filter(|text| !text.is_empty());
    let mut tool_calls = Vec::new();
    if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
        for (index, call) in calls.iter().enumerate() {
            let function = call.get("function").cloned().unwrap_or(Value::Null);
            let name = function
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let arguments = match function.get("arguments") {
                Some(Value::String(arguments)) => arguments.clone(),
                Some(Value::Null) | None => "{}".to_owned(),
                Some(other) => serde_json::to_string(other).unwrap_or_else(|_| "{}".to_owned()),
            };
            let id = call
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map_or_else(
                    || format!("call_aster_{}_{}_{}", now_unix(), index, random_hex(3)),
                    str::to_owned,
                );
            tool_calls.push(ToolCall {
                id,
                name,
                arguments,
            });
        }
    }
    Ok(CompletionResult {
        content,
        reasoning,
        tool_calls,
        finish_reason: choice
            .get("finish_reason")
            .and_then(Value::as_str)
            .map(str::to_owned),
        usage: value.get("usage").and_then(parse_usage),
    })
}

fn build_http_client() -> std::result::Result<reqwest::blocking::Client, ApiError> {
    reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(1800))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(USER_AGENT_VALUE)
        .build()
        .map_err(|error| {
            ApiError::new(
                ApiErrorKind::Config,
                format!("cannot build HTTP client: {error}"),
            )
        })
}

fn auth_headers(
    request: reqwest::blocking::RequestBuilder,
    endpoint: &Endpoint,
    api_key: &ApiKey,
    session_id: &str,
) -> reqwest::blocking::RequestBuilder {
    let mut request = request
        .header(AUTHORIZATION, format!("Bearer {}", api_key.expose()))
        .header(USER_AGENT, USER_AGENT_VALUE);
    if endpoint.provider == ProviderKind::OpenCode {
        request = request.header("x-opencode-session", session_id);
    }
    request
}

fn sleep_cancel(seconds: f64, cancel: &AtomicBool) -> bool {
    let millis = (seconds * 1000.0).max(0.0) as u64;
    let mut remaining = millis;
    while remaining > 0 {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        let step = remaining.min(50);
        std::thread::sleep(Duration::from_millis(step));
        remaining -= step;
    }
    !cancel.load(Ordering::Relaxed)
}

fn backoff_seconds(attempt: u32) -> f64 {
    let base_ms = 500u64.saturating_mul(1u64 << attempt.min(5)).min(8_000);
    let jitter = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64 % 250)
        .unwrap_or(0);
    (base_ms + jitter) as f64 / 1000.0
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

/// Blocking Chat Completions client bound to one provider, model, and session.
pub struct ApiClient {
    http: reqwest::blocking::Client,
    pub endpoint: Endpoint,
    pub model: String,
    api_key: ApiKey,
    pub session_id: String,
    pub thinking: ThinkingMode,
    pub effort: Effort,
    pub max_tokens: u32,
    pub max_retries: u32,
}

impl ApiClient {
    pub fn new(
        endpoint: Endpoint,
        api_key: ApiKey,
        model: impl Into<String>,
        session_id: impl Into<String>,
        thinking: ThinkingMode,
        effort: Effort,
        max_tokens: u32,
        max_retries: u32,
    ) -> Result<Self> {
        let http = build_http_client().map_err(|error| AsterError::api(error.message))?;
        Ok(Self {
            http,
            endpoint,
            model: model.into(),
            api_key,
            session_id: session_id.into(),
            thinking,
            effort,
            max_tokens,
            max_retries,
        })
    }

    /// A copy configured for short, quiet context summarisation.
    pub fn for_summary(&self) -> Self {
        Self {
            http: self.http.clone(),
            endpoint: self.endpoint.clone(),
            model: self.model.clone(),
            api_key: self.api_key.clone(),
            session_id: self.session_id.clone(),
            thinking: ThinkingMode::Off,
            effort: Effort::Auto,
            max_tokens: 0,
            max_retries: self.max_retries.min(1),
        }
    }

    fn include_reasoning(&self) -> bool {
        self.endpoint.provider == ProviderKind::DeepSeek
    }

    /// Build the JSON request body. Kept public for protocol tests.
    pub fn build_request(&self, messages: &[ChatMessage], tools: &[Value], stream: bool) -> Value {
        let include_reasoning = self.include_reasoning();
        let wire_messages: Vec<Value> = messages
            .iter()
            .map(|message| message.to_api_value(include_reasoning))
            .collect();
        let mut body = Map::new();
        body.insert("model".to_owned(), Value::String(self.model.clone()));
        body.insert("messages".to_owned(), Value::Array(wire_messages));
        body.insert("stream".to_owned(), Value::Bool(stream));
        if stream {
            body.insert("stream_options".to_owned(), json!({"include_usage": true}));
        }
        if !tools.is_empty() {
            body.insert("tools".to_owned(), Value::Array(tools.to_vec()));
            body.insert("tool_choice".to_owned(), Value::String("auto".to_owned()));
        }
        if self.max_tokens > 0 {
            body.insert("max_tokens".to_owned(), json!(self.max_tokens));
        }
        match self.endpoint.provider {
            ProviderKind::DeepSeek => {
                match self.thinking {
                    ThinkingMode::Auto => {}
                    ThinkingMode::On => {
                        body.insert("thinking".to_owned(), json!({"type": "enabled"}));
                    }
                    ThinkingMode::Off => {
                        body.insert("thinking".to_owned(), json!({"type": "disabled"}));
                    }
                }
                if self.thinking != ThinkingMode::Off {
                    if let Some(effort) = self.effort.deepseek_value() {
                        body.insert(
                            "reasoning_effort".to_owned(),
                            Value::String(effort.to_owned()),
                        );
                    }
                }
            }
            ProviderKind::OpenCode => {
                let caps =
                    crate::models::preset(self.endpoint.provider, self.endpoint.plan, &self.model)
                        .map(|preset| preset.reasoning);
                if self.thinking == ThinkingMode::Off {
                    // `none` disables reasoning on toggle-capable or
                    // `none`-supporting models; unknown custom ids get a
                    // best-effort `none`, while known models without an off
                    // switch are left at their provider default.
                    let allowed = caps.is_none_or(|caps| caps.supports_off());
                    if allowed {
                        body.insert(
                            "reasoning_effort".to_owned(),
                            Value::String("none".to_owned()),
                        );
                    }
                } else if self.effort != Effort::Auto {
                    let allowed =
                        caps.is_none_or(|caps| caps.supports_effort(self.effort.as_str()));
                    if allowed {
                        body.insert(
                            "reasoning_effort".to_owned(),
                            Value::String(self.effort.as_str().to_owned()),
                        );
                    }
                }
            }
        }
        Value::Object(body)
    }

    fn sanitise_error(&self, mut error: ApiError) -> ApiError {
        error.message = redact_secret(&error.message, self.api_key.expose());
        error
    }

    fn network_error(&self, error: reqwest::Error, retryable: bool) -> ApiError {
        let detail = if error.is_timeout() {
            "request timed out".to_owned()
        } else if error.is_connect() {
            "could not connect to the API endpoint".to_owned()
        } else {
            "network error".to_owned()
        };
        // Do not include the full reqwest error chain: it can contain URLs or
        // headers. The summary is enough for diagnosis.
        self.sanitise_error(
            ApiError::new(
                ApiErrorKind::Network,
                format!("{detail}. Check your network or proxy settings."),
            )
            .retryable(retryable),
        )
    }

    fn map_send_error(&self, error: reqwest::Error, cancel: &AtomicBool) -> ApiError {
        if cancel.load(Ordering::Relaxed) {
            return ApiError::cancelled();
        }
        let retryable = !(error.is_builder() || error.is_redirect());
        self.network_error(error, retryable)
    }

    /// Stream one chat completion with retries for transient failures.
    pub fn stream_chat(
        &self,
        messages: &[ChatMessage],
        tools: &[Value],
        on_delta: &mut dyn FnMut(Delta),
        on_notice: &mut dyn FnMut(String),
        cancel: &AtomicBool,
    ) -> std::result::Result<CompletionResult, ApiError> {
        let body = self.build_request(messages, tools, true);
        let bytes = serde_json::to_vec(&body).map_err(|error| {
            ApiError::new(
                ApiErrorKind::Config,
                format!("cannot encode request: {error}"),
            )
        })?;
        let mut attempt: u32 = 0;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(ApiError::cancelled());
            }
            match self.send_stream_once(&bytes, on_delta, cancel) {
                Ok(result) => return Ok(result),
                Err(error) => {
                    let error = self.sanitise_error(error);
                    if error.retryable && attempt < self.max_retries {
                        let delay = error
                            .retry_after_secs
                            .map(|secs| (secs.min(MAX_RETRY_DELAY_SECS) as f64).max(0.25))
                            .unwrap_or_else(|| backoff_seconds(attempt));
                        on_notice(format!(
                            "{} Retrying in {:.1}s ({}/{})…",
                            error.message.trim_end_matches('.'),
                            delay,
                            attempt + 1,
                            self.max_retries
                        ));
                        if !sleep_cancel(delay, cancel) {
                            return Err(ApiError::cancelled());
                        }
                        attempt += 1;
                        continue;
                    }
                    return Err(error);
                }
            }
        }
    }

    fn send_stream_once(
        &self,
        body: &[u8],
        on_delta: &mut dyn FnMut(Delta),
        cancel: &AtomicBool,
    ) -> std::result::Result<CompletionResult, ApiError> {
        let request = self
            .http
            .post(&self.endpoint.chat_url)
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "text/event-stream, application/json")
            .body(body.to_vec());
        let request = auth_headers(request, &self.endpoint, &self.api_key, &self.session_id);
        let response = request
            .send()
            .map_err(|error| self.map_send_error(error, cancel))?;
        let status = response.status();
        let retry_after = parse_retry_after(response.headers());

        if !status.is_success() {
            let body = read_limited(response, MAX_ERROR_BODY_BYTES);
            return Err(error_from_http(status.as_u16(), &body, retry_after));
        }

        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !content_type.contains("text/event-stream") {
            // Some proxies ignore `stream: true` and return a JSON body.
            let body = read_limited(response, MAX_JSON_BODY_BYTES);
            if cancel.load(Ordering::Relaxed) {
                return Err(ApiError::cancelled());
            }
            let value: Value = serde_json::from_str(&body).map_err(|error| {
                ApiError::protocol(format!("provider returned a non-JSON response: {error}"))
            })?;
            return parse_completion_json(&value);
        }

        let mut reader = SseReader::new(BufReader::new(response));
        let mut accumulator = StreamAccumulator::default();
        let mut saw_done = false;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(ApiError::cancelled());
            }
            let event = match reader.next_event() {
                Ok(Some(event)) => event,
                Ok(None) => break,
                Err(message) => {
                    return Err(self.sanitise_error(
                        ApiError::new(
                            ApiErrorKind::Network,
                            format!("Stream interrupted: {message}"),
                        )
                        .retryable(false),
                    ));
                }
            };
            let data = event.data.trim();
            if data.is_empty() {
                continue;
            }
            if data == "[DONE]" {
                saw_done = true;
                break;
            }
            let value: Value = serde_json::from_str(data).map_err(|error| {
                self.sanitise_error(ApiError::protocol(format!(
                    "could not parse streaming chunk: {error}"
                )))
            })?;
            if let Err(mut error) = accumulator.apply_chunk(&value, on_delta) {
                if accumulator.emitted_any {
                    error.retryable = false;
                }
                return Err(self.sanitise_error(error));
            }
        }

        if !saw_done && accumulator.finish_reason.is_none() && !accumulator.emitted_any {
            return Err(ApiError::new(
                ApiErrorKind::Network,
                "Stream ended before any response was received.",
            ));
        }
        if !saw_done && accumulator.finish_reason.is_none() {
            return Err(ApiError::new(
                ApiErrorKind::Network,
                "Stream ended unexpectedly before completion. Use /retry to try again.",
            ));
        }
        Ok(accumulator.finish())
    }

    /// Non-streaming completion, used for context compaction and simple probes.
    pub fn complete(
        &self,
        messages: &[ChatMessage],
        tools: &[Value],
        cancel: &AtomicBool,
        on_notice: &mut dyn FnMut(String),
    ) -> std::result::Result<CompletionResult, ApiError> {
        let body = self.build_request(messages, tools, false);
        let bytes = serde_json::to_vec(&body).map_err(|error| {
            ApiError::new(
                ApiErrorKind::Config,
                format!("cannot encode request: {error}"),
            )
        })?;
        let mut attempt: u32 = 0;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(ApiError::cancelled());
            }
            let request = self
                .http
                .post(&self.endpoint.chat_url)
                .header(CONTENT_TYPE, "application/json")
                .header(ACCEPT, "application/json")
                .body(bytes.clone());
            let request = auth_headers(request, &self.endpoint, &self.api_key, &self.session_id);
            let outcome: std::result::Result<CompletionResult, ApiError> = (|| {
                let response = request
                    .send()
                    .map_err(|error| self.map_send_error(error, cancel))?;
                let status = response.status();
                let retry_after = parse_retry_after(response.headers());
                if !status.is_success() {
                    let body = read_limited(response, MAX_ERROR_BODY_BYTES);
                    let mut error = error_from_http(status.as_u16(), &body, retry_after);
                    if error.retryable {
                        error.retry_after_secs = retry_after;
                    }
                    return Err(error);
                }
                let body = read_limited(response, MAX_JSON_BODY_BYTES);
                if cancel.load(Ordering::Relaxed) {
                    return Err(ApiError::cancelled());
                }
                let value: Value = serde_json::from_str(&body).map_err(|error| {
                    ApiError::protocol(format!("provider returned invalid JSON: {error}"))
                })?;
                parse_completion_json(&value)
            })();
            match outcome {
                Ok(result) => return Ok(result),
                Err(error) => {
                    let error = self.sanitise_error(error);
                    if error.retryable && attempt < self.max_retries {
                        let delay = error
                            .retry_after_secs
                            .map(|secs| (secs.min(MAX_RETRY_DELAY_SECS) as f64).max(0.25))
                            .unwrap_or_else(|| backoff_seconds(attempt));
                        on_notice(format!(
                            "{} Retrying in {:.1}s ({}/{})…",
                            error.message.trim_end_matches('.'),
                            delay,
                            attempt + 1,
                            self.max_retries
                        ));
                        if !sleep_cancel(delay, cancel) {
                            return Err(ApiError::cancelled());
                        }
                        attempt += 1;
                        continue;
                    }
                    return Err(error);
                }
            }
        }
    }

    /// Fetch the live model catalogue for this client's endpoint.
    pub fn list_models(
        &self,
        cancel: &AtomicBool,
    ) -> std::result::Result<Vec<RemoteModel>, ApiError> {
        fetch_models(
            &self.endpoint,
            Some(&self.api_key),
            &self.session_id,
            cancel,
        )
    }
}

/// Read at most `limit` bytes from a response, lossily decoded as UTF-8.
fn read_limited(response: reqwest::blocking::Response, limit: u64) -> String {
    let mut bytes = Vec::new();
    let mut handle = response.take(limit);
    if handle.read_to_end(&mut bytes).is_err() {
        // A partial error body is still useful; fall through.
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Fetch the provider's model catalogue. `api_key` is optional because the
/// OpenCode catalogue is public for unauthenticated read-only listing.
pub fn fetch_models(
    endpoint: &Endpoint,
    api_key: Option<&ApiKey>,
    session_id: &str,
    cancel: &AtomicBool,
) -> std::result::Result<Vec<RemoteModel>, ApiError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(ApiError::cancelled());
    }
    let http = build_http_client()?;
    let mut request = http
        .get(&endpoint.models_url)
        .header(ACCEPT, "application/json")
        .header(USER_AGENT, USER_AGENT_VALUE)
        .timeout(Duration::from_secs(30));
    if let Some(key) = api_key {
        request = request.header(AUTHORIZATION, format!("Bearer {}", key.expose()));
    }
    if endpoint.provider == ProviderKind::OpenCode {
        request = request.header("x-opencode-session", session_id);
    }
    let response = request.send().map_err(|error| {
        let detail = if error.is_timeout() {
            "request timed out"
        } else if error.is_connect() {
            "could not connect to the API endpoint"
        } else {
            "network error"
        };
        ApiError::new(
            ApiErrorKind::Network,
            format!("{detail}. Check your network or proxy settings."),
        )
    })?;
    let status: StatusCode = response.status();
    let retry_after = parse_retry_after(response.headers());
    let body = read_limited(response, MAX_MODELS_BODY_BYTES);
    if !status.is_success() {
        return Err(error_from_http(status.as_u16(), &body, retry_after));
    }
    let value: Value = serde_json::from_str(&body)
        .map_err(|error| ApiError::protocol(format!("invalid model list JSON: {error}")))?;
    if let Some(error) = protocol_error_from_value(&value) {
        return Err(error);
    }
    Ok(parse_remote_models(&value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{resolve_endpoint, OpenCodePlan};

    fn client(provider: ProviderKind, plan: OpenCodePlan) -> ApiClient {
        let endpoint = resolve_endpoint(provider, plan, "").unwrap();
        ApiClient::new(
            endpoint,
            ApiKey::new("sk-test-1234567890").unwrap(),
            if provider == ProviderKind::DeepSeek {
                "deepseek-flash"
            } else {
                "glm-5.3"
            },
            "ses_test_1234567890",
            ThinkingMode::Auto,
            Effort::Auto,
            0,
            0,
        )
        .unwrap()
    }

    #[test]
    fn deepseek_request_sends_reasoning_content_and_thinking_extensions() {
        let mut api = client(ProviderKind::DeepSeek, OpenCodePlan::Go);
        api.thinking = ThinkingMode::On;
        api.effort = Effort::Medium;
        let messages = vec![
            ChatMessage::user("hi"),
            ChatMessage::assistant(
                Some("checking".to_owned()),
                Some("I should read the file".to_owned()),
                vec![ToolCall {
                    id: "call_1".to_owned(),
                    name: "read_file".to_owned(),
                    arguments: "{\"path\":\"a.txt\"}".to_owned(),
                }],
            ),
            ChatMessage::tool("call_1", "1: hello"),
        ];
        let tools = vec![
            json!({"type":"function","function":{"name":"read_file","parameters":{"type":"object"}}}),
        ];
        let body = api.build_request(&messages, &tools, true);
        assert_eq!(body["thinking"]["type"], "enabled");
        assert_eq!(body["reasoning_effort"], "high"); // medium maps to high for DeepSeek
        assert_eq!(body["stream_options"]["include_usage"], true);
        assert_eq!(body["tool_choice"], "auto");
        assert_eq!(
            body["messages"][1]["reasoning_content"],
            "I should read the file"
        );
        assert_eq!(
            body["messages"][1]["tool_calls"][0]["function"]["name"],
            "read_file"
        );
        assert_eq!(body["messages"][2]["tool_call_id"], "call_1");
        assert!(body.get("temperature").is_none());
    }

    #[test]
    fn deepseek_missing_reasoning_is_replayed_as_empty_string() {
        let api = client(ProviderKind::DeepSeek, OpenCodePlan::Go);
        let messages = vec![ChatMessage::assistant(None, None, vec![])];
        let body = api.build_request(&messages, &[], false);
        assert_eq!(body["messages"][0]["reasoning_content"], "");
        assert_eq!(body["stream"], false);
        assert!(body.get("stream_options").is_none());
        assert!(body.get("thinking").is_none());
    }

    #[test]
    fn opencode_request_uses_reasoning_effort_but_never_deepseek_thinking() {
        let mut api = client(ProviderKind::OpenCode, OpenCodePlan::Go);
        api.thinking = ThinkingMode::On;
        api.effort = Effort::High;
        let messages = vec![ChatMessage::assistant(
            Some("x".to_owned()),
            Some("secret reasoning".to_owned()),
            vec![],
        )];
        let body = api.build_request(&messages, &[], true);
        assert!(body.get("thinking").is_none());
        assert_eq!(body["reasoning_effort"], "high");
        assert!(body["messages"][0].get("reasoning_content").is_none());
    }

    #[test]
    fn parses_usage_with_cache_reasoning_and_opencode_cost() {
        let usage = json!({
            "prompt_tokens": 1200,
            "completion_tokens": 300,
            "total_tokens": 1500,
            "prompt_cache_hit_tokens": 800,
            "completion_tokens_details": {"reasoning_tokens": 120},
            "cost": 0.00412,
            "opencode": {"billing_source": "go", "list_cost": 0.00412, "allowance": 0.00412}
        });
        let parsed = parse_usage(&usage).unwrap();
        assert_eq!(parsed.input_tokens, 1200);
        assert_eq!(parsed.output_tokens, 300);
        assert_eq!(parsed.cached_tokens, 800);
        assert_eq!(parsed.reasoning_tokens, 120);
        assert_eq!(parsed.cost_usd, Some(0.00412));
        assert_eq!(parsed.billing_source.as_deref(), Some("go"));
        assert_eq!(parsed.allowance_usd, Some(0.00412));
    }

    #[test]
    fn stream_accumulator_assembles_reasoning_content_and_fragmented_tools() {
        let chunks = [
            json!({"choices":[{"index":0,"delta":{"role":"assistant","reasoning_content":"Think "},"finish_reason":null}]}),
            json!({"choices":[{"index":0,"delta":{"reasoning_content":"more."},"finish_reason":null}]}),
            json!({"choices":[{"index":0,"delta":{"content":"Hel"},"finish_reason":null}]}),
            json!({"choices":[{"index":0,"delta":{"content":"lo","tool_calls":[{"index":0,"id":"call_a","type":"function","function":{"name":"read_file","arguments":"{\"pa"}}]},"finish_reason":null}]}),
            json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"th\":\"a.txt\"}"}},{"index":1,"id":"call_b","type":"function","function":{"name":"list_dir","arguments":"{}"}}]},"finish_reason":null}]}),
            json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}),
            json!({"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}}),
        ];
        let mut accumulator = StreamAccumulator::default();
        let mut deltas = Vec::new();
        let mut on_delta = |delta: Delta| deltas.push(delta);
        for chunk in &chunks {
            accumulator.apply_chunk(chunk, &mut on_delta).unwrap();
        }
        let result = accumulator.finish();
        assert_eq!(result.reasoning.as_deref(), Some("Think more."));
        assert_eq!(result.content, "Hello");
        assert_eq!(result.finish_reason.as_deref(), Some("tool_calls"));
        assert_eq!(result.tool_calls.len(), 2);
        assert_eq!(result.tool_calls[0].id, "call_a");
        assert_eq!(result.tool_calls[0].arguments, "{\"path\":\"a.txt\"}");
        assert_eq!(result.tool_calls[1].name, "list_dir");
        assert_eq!(result.usage.unwrap().total_tokens, 15);
        assert_eq!(
            deltas,
            vec![
                Delta::Reasoning("Think ".to_owned()),
                Delta::Reasoning("more.".to_owned()),
                Delta::Text("Hel".to_owned()),
                Delta::Text("lo".to_owned()),
            ]
        );
    }

    #[test]
    fn stream_error_frames_are_detected() {
        let mut accumulator = StreamAccumulator::default();
        let mut on_delta = |_delta: Delta| {};
        let err = accumulator
            .apply_chunk(
                &json!({"error":{"message":"Rate limit exceeded","type":"rate_limit_error"}}),
                &mut on_delta,
            )
            .unwrap_err();
        assert_eq!(err.kind, ApiErrorKind::RateLimit);
        assert!(err.retryable);
    }

    #[test]
    fn non_streaming_json_is_parsed() {
        let value = json!({
            "choices": [{
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "content": null,
                    "reasoning_content": "plan",
                    "tool_calls": [{"id":"c1","type":"function","function":{"name":"list_dir","arguments":"{}"}}]
                }
            }],
            "usage": {"prompt_tokens": 3, "completion_tokens": 4, "total_tokens": 7}
        });
        let result = parse_completion_json(&value).unwrap();
        assert_eq!(result.content, "");
        assert_eq!(result.reasoning.as_deref(), Some("plan"));
        assert_eq!(result.tool_calls[0].id, "c1");
        assert_eq!(result.usage.unwrap().total_tokens, 7);
    }

    #[test]
    fn http_errors_map_to_actionable_messages() {
        let auth = error_from_http(401, "{\"error\":{\"message\":\"bad key\"}}", None);
        assert_eq!(auth.kind, ApiErrorKind::Auth);
        assert!(auth.message.contains("aster auth status"));
        assert!(!auth.retryable);
        let rate = error_from_http(429, "slow down", Some(7));
        assert_eq!(rate.kind, ApiErrorKind::RateLimit);
        assert!(rate.retryable);
        assert_eq!(rate.retry_after_secs, Some(7));
        let server = error_from_http(503, "", None);
        assert_eq!(server.kind, ApiErrorKind::Server);
        assert!(server.retryable);
        let redirect = error_from_http(302, "", None);
        assert_eq!(redirect.kind, ApiErrorKind::Protocol);
        assert!(!redirect.retryable);
    }

    #[test]
    fn message_token_estimate_grows_with_content() {
        let short = ChatMessage::user("hi");
        let long = ChatMessage::user("你好世界".repeat(100));
        assert!(long.estimated_tokens() > short.estimated_tokens() + 100);
    }

    #[test]
    fn opencode_reasoning_effort_respects_model_capabilities() {
        // Toggle-capable free model: explicit off sends reasoning_effort none.
        let mut api = client(ProviderKind::OpenCode, OpenCodePlan::Payg);
        api.model = "deepseek-v4.1-flash-free".to_owned();
        api.thinking = ThinkingMode::Off;
        api.effort = Effort::Auto;
        let body = api.build_request(&[ChatMessage::user("hi")], &[], true);
        assert_eq!(body["reasoning_effort"], "none");
        assert!(body.get("thinking").is_none());

        // Fixed-level GLM-5.3 has no off switch: never send none, only levels
        // present in its capability list.
        let mut api = client(ProviderKind::OpenCode, OpenCodePlan::Go);
        api.thinking = ThinkingMode::Off;
        let body = api.build_request(&[ChatMessage::user("hi")], &[], true);
        assert!(body.get("reasoning_effort").is_none());
        api.thinking = ThinkingMode::On;
        api.effort = Effort::Medium;
        let body = api.build_request(&[ChatMessage::user("hi")], &[], true);
        assert!(body.get("reasoning_effort").is_none());
        api.effort = Effort::Max;
        let body = api.build_request(&[ChatMessage::user("hi")], &[], true);
        assert_eq!(body["reasoning_effort"], "max");

        // Fixed-reasoning model: no effort field is sent even if configured.
        let mut api = client(ProviderKind::OpenCode, OpenCodePlan::Payg);
        api.model = "big-pickle".to_owned();
        api.effort = Effort::High;
        let body = api.build_request(&[ChatMessage::user("hi")], &[], true);
        assert!(body.get("reasoning_effort").is_none());

        // Unknown custom ids keep the best-effort effort value.
        api.model = "my-custom-model".to_owned();
        api.effort = Effort::Minimal;
        let body = api.build_request(&[ChatMessage::user("hi")], &[], true);
        assert_eq!(body["reasoning_effort"], "minimal");
        api.thinking = ThinkingMode::Off;
        api.effort = Effort::Auto;
        let body = api.build_request(&[ChatMessage::user("hi")], &[], true);
        assert_eq!(body["reasoning_effort"], "none");
    }

    #[test]
    fn deepseek_minimal_effort_maps_to_low() {
        let mut api = client(ProviderKind::DeepSeek, OpenCodePlan::Go);
        api.thinking = ThinkingMode::On;
        api.effort = Effort::Minimal;
        let body = api.build_request(&[ChatMessage::user("hi")], &[], true);
        assert_eq!(body["thinking"]["type"], "enabled");
        assert_eq!(body["reasoning_effort"], "low");
    }

    #[test]
    fn free_model_limit_errors_include_a_clear_hint() {
        let body =
            r#"{"error":{"message":"Free usage limit reached. Free models work in OpenCode"}}"#;
        let error = error_from_http(429, body, None);
        assert!(
            error.message.contains("free models are limited-time"),
            "{}",
            error.message
        );
        assert!(
            error.message.contains("OpenCode client"),
            "{}",
            error.message
        );
        let ordinary = error_from_http(429, "slow down", None);
        assert!(!ordinary.message.contains("free models"));
        let forbidden = error_from_http(403, body, None);
        assert!(
            forbidden.message.contains("OpenCode client"),
            "{}",
            forbidden.message
        );
    }
}
