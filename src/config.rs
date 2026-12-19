//! Paths, configuration, and runtime overrides.
//!
//! Configuration is deliberately small, typed, and side-effect free on load.
//! A malformed file never prevents Aster from starting: safe defaults remain in
//! effect and a warning explains the problem. API keys are never stored here.

use std::env;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{AsterError, Result};
use crate::provider::{validate_endpoint_url, OpenCodePlan, ProviderKind};
use crate::util::{atomic_write, ensure_private_dir, read_bounded};

const MAX_CONFIG_BYTES: u64 = 64 * 1024;
pub const CONFIG_FILE_HEADER: &str = "\
# Aster configuration — API keys are never stored here.
# Use `aster auth set <deepseek|opencode>` or DEEPSEEK_API_KEY / OPENCODE_API_KEY.
";

/// How much reasoning the model should expose to the request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThinkingMode {
    /// Let the provider use its default (thinking enabled on current DeepSeek).
    #[default]
    Auto,
    On,
    Off,
}

impl ThinkingMode {
    pub fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" | "default" => Ok(Self::Auto),
            "on" | "enabled" | "true" | "yes" => Ok(Self::On),
            "off" | "disabled" | "false" | "no" => Ok(Self::Off),
            other => Err(AsterError::config(format!(
                "invalid thinking mode '{other}' (expected auto, on, or off)"
            ))),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::On => "on",
            Self::Off => "off",
        }
    }
}

impl fmt::Display for ThinkingMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Reasoning effort hint.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    #[default]
    Auto,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl Effort {
    pub fn parse(value: &str) -> Result<Self> {
        let cleaned = value.trim().to_ascii_lowercase();
        if let Some(effort) = Self::from_level_name(&cleaned) {
            return Ok(effort);
        }
        Err(AsterError::config(format!(
            "invalid effort '{cleaned}' (expected auto, minimal, low, medium, high, xhigh, or max)"
        )))
    }

    /// Parse a canonical catalogue effort name (no aliases beyond the common
    /// spellings accepted by both DeepSeek and OpenCode).
    pub fn from_level_name(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" | "default" => Some(Self::Auto),
            "minimal" => Some(Self::Minimal),
            "low" => Some(Self::Low),
            "medium" | "med" => Some(Self::Medium),
            "high" => Some(Self::High),
            "xhigh" | "extra-high" => Some(Self::Xhigh),
            "max" | "ultra" => Some(Self::Max),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }

    /// Effort value accepted by the DeepSeek Chat Completions API.
    pub const fn deepseek_value(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::Minimal | Self::Low => Some("low"),
            Self::Medium | Self::High | Self::Xhigh => Some("high"),
            Self::Max => Some("max"),
        }
    }

    /// Canonical DeepSeek strength after applying DeepSeek's documented
    /// compatibility aliases (`minimal` → `low`, `medium`/`xhigh` → `high`).
    pub const fn deepseek_canonical(self) -> Self {
        match self {
            Self::Auto => Self::Auto,
            Self::Minimal | Self::Low => Self::Low,
            Self::Medium | Self::High | Self::Xhigh => Self::High,
            Self::Max => Self::Max,
        }
    }
}

impl fmt::Display for Effort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Token-spend / quality trade-off profile.
///
/// * **Normal** (default) — keeps the configured model, thinking, context,
///   tool-output, and step limits exactly as before.
/// * **Economy** — saves tokens with lower reasoning, smaller tool outputs,
///   fewer steps, and earlier auto-compaction; accepts lower quality.
/// * **Quality** — spends more tokens on higher reasoning effort, larger tool
///   outputs, and more steps for better results.
///
/// Explicit `thinking`/`effort` settings and `/think` override the profile's
/// automatic reasoning choice; the profile still controls the other limits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TokenProfile {
    #[default]
    Normal,
    Economy,
    Quality,
}

impl TokenProfile {
    pub fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "normal" | "default" | "balanced" | "off" | "current" => Ok(Self::Normal),
            "economy" | "eco" | "save" | "saving" | "tokens" | "low" | "frugal" => {
                Ok(Self::Economy)
            }
            "quality" | "high" | "max" | "best" | "performance" | "more" => Ok(Self::Quality),
            other => Err(AsterError::config(format!(
                "invalid profile '{other}' (expected normal, economy, or quality)"
            ))),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Economy => "economy",
            Self::Quality => "quality",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Economy => "SAVE TOKENS",
            Self::Quality => "HIGH QUALITY",
        }
    }

    /// Badge shown in the UI. `None` for the default profile so the interface
    /// stays uncluttered in normal mode.
    pub const fn badge(self) -> Option<&'static str> {
        match self {
            Self::Normal => None,
            Self::Economy => Some("SAVE TOKENS"),
            Self::Quality => Some("HIGH QUALITY"),
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Normal => "current behaviour; configured thinking and limits unchanged",
            Self::Economy => {
                "save tokens: lower thinking, earlier compaction, smaller tool output, fewer steps"
            }
            Self::Quality => {
                "higher quality: higher thinking, full context, larger tool output, more steps"
            }
        }
    }

    pub const fn is_normal(self) -> bool {
        matches!(self, Self::Normal)
    }
}

impl fmt::Display for TokenProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for TokenProfile {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for TokenProfile {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        TokenProfile::parse(&raw).map_err(serde::de::Error::custom)
    }
}

/// Resolved thinking request for the active provider and model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectiveThink {
    /// Request-level thinking switch (used by DeepSeek; OpenCode never sends
    /// a DeepSeek `thinking` object).
    pub thinking: ThinkingMode,
    /// Canonical effort after model-capability resolution; `Auto` means no
    /// explicit effort field is sent.
    pub effort: Effort,
    /// Short UI / status label of what will actually be requested.
    pub label: &'static str,
}

/// Interaction mode.
///
/// * **Build** (default) — every tool is approved automatically. Shell commands
///   remain confined by the workspace boundary, command policy, and the macOS
///   Seatbelt sandbox.
/// * **Plan** — read-only planning: mutation tools are not offered or executed.
/// * **Ask** — legacy conservative mode where mutating tools request approval.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    Ask,
    #[default]
    Build,
    Plan,
}

impl Mode {
    pub fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "ask" | "approve" | "approval" => Ok(Self::Ask),
            "build" | "default" | "auto" | "yolo" | "unattended" => Ok(Self::Build),
            "plan" | "readonly" | "read-only" | "ro" => Ok(Self::Plan),
            other => Err(AsterError::config(format!(
                "invalid mode '{other}' (expected build, plan, or ask)"
            ))),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Build => "build",
            Self::Plan => "plan",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Ask => "ASK",
            Self::Build => "BUILD",
            Self::Plan => "PLAN",
        }
    }

    /// Short explanation for status output, the UI, and help.
    pub const fn description(self) -> &'static str {
        match self {
            Self::Ask => "asks before edits and commands",
            Self::Build => "tools auto-approved; workspace + Seatbelt sandbox",
            Self::Plan => "read-only planning; no file edits or commands",
        }
    }

    pub const fn is_build(self) -> bool {
        matches!(self, Self::Build)
    }

    pub const fn is_plan(self) -> bool {
        matches!(self, Self::Plan)
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for Mode {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Mode {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Mode::parse(&raw).map_err(serde::de::Error::custom)
    }
}

/// Command sandbox selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SandboxMode {
    /// Use the macOS Seatbelt sandbox for shell commands when available.
    #[default]
    Auto,
    Off,
}

impl SandboxMode {
    pub fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" | "on" => Ok(Self::Auto),
            "off" | "none" | "disabled" => Ok(Self::Off),
            other => Err(AsterError::config(format!(
                "invalid sandbox mode '{other}' (expected auto or off)"
            ))),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Off => "off",
        }
    }
}

/// Colour capability selection for the terminal UI.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorMode {
    #[default]
    Auto,
    On,
    Off,
}

impl ColorMode {
    pub fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "on" | "true" | "truecolor" | "24bit" => Ok(Self::On),
            "off" | "false" | "256" => Ok(Self::Off),
            other => Err(AsterError::config(format!(
                "invalid truecolor setting '{other}' (expected auto, on, or off)"
            ))),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::On => "on",
            Self::Off => "off",
        }
    }
}

/// User configuration loaded from `config.toml`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Configuration schema version used for safe migrations (current: 2).
    #[serde(default)]
    pub config_version: u32,
    pub provider: ProviderKind,
    pub model: String,
    pub opencode_plan: OpenCodePlan,
    pub deepseek_base_url: String,
    pub opencode_base_url: String,
    pub thinking: ThinkingMode,
    pub effort: Effort,
    pub profile: TokenProfile,
    pub mode: Mode,
    pub theme: String,
    pub show_reasoning: bool,
    pub max_steps: u32,
    pub max_retries: u32,
    pub command_timeout_secs: u64,
    pub context_tokens: u32,
    pub max_tool_output: usize,
    pub max_tokens: u32,
    pub sandbox: SandboxMode,
    pub mouse: bool,
    pub truecolor: ColorMode,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            config_version: 2,
            provider: ProviderKind::OpenCode,
            model: ProviderKind::OpenCode.default_model().to_owned(),
            opencode_plan: OpenCodePlan::Go,
            deepseek_base_url: String::new(),
            opencode_base_url: String::new(),
            thinking: ThinkingMode::Auto,
            effort: Effort::Auto,
            profile: TokenProfile::Normal,
            mode: Mode::Build,
            theme: crate::theme::DEFAULT_THEME_ID.to_owned(),
            show_reasoning: true,
            max_steps: 32,
            max_retries: 3,
            command_timeout_secs: 120,
            context_tokens: 0,
            max_tool_output: 24_000,
            max_tokens: 0,
            sandbox: SandboxMode::Auto,
            mouse: true,
            truecolor: ColorMode::Auto,
        }
    }
}

/// Configuration file locations and state directories.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub state_dir: PathBuf,
    pub config_file: PathBuf,
    pub auth_file: PathBuf,
    pub sessions_dir: PathBuf,
}

impl Paths {
    /// Resolve paths from `ASTER_HOME`, then XDG variables, then `$HOME`.
    pub fn discover() -> Self {
        if let Some(root) = non_empty_env("ASTER_HOME") {
            return Self::from_root(PathBuf::from(root));
        }
        let home = non_empty_env("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let config_root = non_empty_env("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        let state_root = non_empty_env("XDG_STATE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local").join("state"));
        Self::at(config_root.join("aster"), state_root.join("aster"))
    }

    /// All files live under one directory (used for `ASTER_HOME` and tests).
    pub fn from_root(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            config_dir: root.clone(),
            state_dir: root.clone(),
            config_file: root.join("config.toml"),
            auth_file: root.join("auth.toml"),
            sessions_dir: root.join("sessions"),
        }
    }

    pub fn at(config_dir: PathBuf, state_dir: PathBuf) -> Self {
        Self {
            config_file: config_dir.join("config.toml"),
            auth_file: config_dir.join("auth.toml"),
            sessions_dir: state_dir.join("sessions"),
            config_dir,
            state_dir,
        }
    }

    pub fn ensure_config_dir(&self) -> Result<()> {
        ensure_private_dir(&self.config_dir).map_err(|error| {
            AsterError::config(format!(
                "cannot create {}: {error}",
                self.config_dir.display()
            ))
        })
    }

    pub fn ensure_state_dirs(&self) -> Result<()> {
        ensure_private_dir(&self.state_dir).map_err(|error| {
            AsterError::config(format!(
                "cannot create {}: {error}",
                self.state_dir.display()
            ))
        })?;
        ensure_private_dir(&self.sessions_dir).map_err(|error| {
            AsterError::config(format!(
                "cannot create {}: {error}",
                self.sessions_dir.display()
            ))
        })
    }
}

fn non_empty_env(name: &str) -> Option<String> {
    env::var(name).ok().filter(|value| !value.trim().is_empty())
}

/// Result of loading configuration, including recoverable warnings.
#[derive(Clone, Debug)]
pub struct LoadedConfig {
    pub config: Config,
    pub warnings: Vec<String>,
    pub existed: bool,
}

impl Config {
    /// Load configuration from `paths.config_file`. Never fails: malformed
    /// files produce warnings and safe defaults.
    pub fn load(paths: &Paths) -> LoadedConfig {
        let mut warnings = Vec::new();
        let bytes = match read_bounded(&paths.config_file, MAX_CONFIG_BYTES) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => {
                return LoadedConfig {
                    config: Self::default(),
                    warnings,
                    existed: false,
                };
            }
            Err(error) => {
                warnings.push(format!(
                    "could not read {}: {error}; using defaults",
                    paths.config_file.display()
                ));
                return LoadedConfig {
                    config: Self::default(),
                    warnings,
                    existed: true,
                };
            }
        };
        let text = match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(_) => {
                warnings.push(format!(
                    "{} is not valid UTF-8; using defaults",
                    paths.config_file.display()
                ));
                return LoadedConfig {
                    config: Self::default(),
                    warnings,
                    existed: true,
                };
            }
        };
        match toml::from_str::<Config>(&text) {
            Ok(mut config) => {
                let normalize_warnings = config.normalize();
                warnings.extend(normalize_warnings);
                LoadedConfig {
                    config,
                    warnings,
                    existed: true,
                }
            }
            Err(error) => {
                warnings.push(format!(
                    "could not parse {}: {error}; using defaults",
                    paths.config_file.display()
                ));
                LoadedConfig {
                    config: Self::default(),
                    warnings,
                    existed: true,
                }
            }
        }
    }

    /// Save configuration atomically with private permissions.
    pub fn save(&self, paths: &Paths) -> Result<()> {
        paths.ensure_config_dir()?;
        let text = self.to_commented_toml();
        atomic_write(&paths.config_file, text.as_bytes(), 0o600).map_err(|error| {
            AsterError::config(format!(
                "cannot write {}: {error}",
                paths.config_file.display()
            ))
        })
    }

    /// Serialise with the standard warning header.
    pub fn to_commented_toml(&self) -> String {
        let mut text = String::from(CONFIG_FILE_HEADER);
        match toml::to_string_pretty(self) {
            Ok(body) => text.push_str(&body),
            Err(error) => text.push_str(&format!("# serialisation error: {error}\n")),
        }
        text
    }

    /// Write a default config file if none exists (or always with `force`).
    pub fn init_file(paths: &Paths, force: bool) -> Result<bool> {
        if paths.config_file.exists() && !force {
            return Ok(false);
        }
        Self::default().save(paths)?;
        Ok(true)
    }

    /// Clamp numeric values and repair obviously invalid strings.
    pub fn normalize(&mut self) -> Vec<String> {
        let mut warnings = Vec::new();
        // Schema migration: v0.1 configs used a 96k context budget before DeepSeek
        // and OpenCode moved to 1M windows. Migrate the old default to automatic.
        if self.config_version < 2 {
            if self.context_tokens == 96_000 {
                self.context_tokens = 0;
                warnings.push(
                    "migrated legacy context_tokens = 96000 to automatic (1M model window)"
                        .to_owned(),
                );
            }
            self.config_version = 2;
        }
        self.model = self.model.trim().to_owned();
        if self.model.is_empty() {
            self.model = self.provider.default_model().to_owned();
            warnings.push(format!("model was empty; using {}", self.model));
        }
        self.deepseek_base_url = self.deepseek_base_url.trim().to_owned();
        self.opencode_base_url = self.opencode_base_url.trim().to_owned();
        match crate::theme::canonical_theme_id(&self.theme) {
            Some(id) => self.theme = id.to_owned(),
            None => {
                let fallback = crate::theme::DEFAULT_THEME_ID;
                if !self.theme.trim().is_empty() {
                    warnings.push(format!(
                        "theme '{}' was not found; using {fallback}",
                        self.theme.trim()
                    ));
                }
                self.theme = fallback.to_owned();
            }
        }
        clamp_with_warning(&mut self.max_steps, 1, 100, "max_steps", &mut warnings);
        clamp_with_warning(&mut self.max_retries, 0, 8, "max_retries", &mut warnings);
        clamp_with_warning(
            &mut self.command_timeout_secs,
            1,
            3600,
            "command_timeout_secs",
            &mut warnings,
        );
        if self.context_tokens != 0 {
            clamp_with_warning(
                &mut self.context_tokens,
                8_000,
                4_000_000,
                "context_tokens",
                &mut warnings,
            );
        }
        clamp_with_warning(
            &mut self.max_tool_output,
            1_000,
            200_000,
            "max_tool_output",
            &mut warnings,
        );
        if self.max_tokens != 0 {
            clamp_with_warning(
                &mut self.max_tokens,
                256,
                393_216,
                "max_tokens",
                &mut warnings,
            );
        }
        for (name, value) in [
            ("deepseek_base_url", &self.deepseek_base_url),
            ("opencode_base_url", &self.opencode_base_url),
        ] {
            if !value.is_empty() {
                if let Err(error) = validate_endpoint_url(value) {
                    warnings.push(format!("{name}: {error}"));
                }
            }
        }
        warnings
    }

    /// Real context window of the active model. DeepSeek V4.1 Flash/Pro and
    /// the bundled OpenCode presets are 1M tokens; unknown/custom ids fall back
    /// to 1M because every current OpenCode/DeepSeek agent model supports it.
    pub fn context_window(&self) -> usize {
        crate::models::context_window(self.provider, self.opencode_plan, &self.model)
            .map_or(1_000_000, |tokens| tokens as usize)
            .max(1)
    }

    /// Base context budget before profile adjustments: `context_tokens` when
    /// set to a positive value, otherwise the real model context window.
    pub fn base_context_budget(&self) -> usize {
        if self.context_tokens == 0 {
            self.context_window()
        } else {
            self.context_tokens as usize
        }
    }

    /// Effective auto-compaction budget. The economy profile halves the base
    /// budget (floored at the 8,000-token minimum) so long sessions compact
    /// earlier and send fewer prompt tokens; normal and quality use the full
    /// model window or explicit override.
    pub fn context_budget(&self) -> usize {
        let base = self.base_context_budget();
        match self.profile {
            TokenProfile::Economy => (base / 2).max(8_000).min(base),
            TokenProfile::Normal | TokenProfile::Quality => base,
        }
    }

    /// Effective per-turn step cap after profile adjustments.
    pub fn effective_max_steps(&self) -> u32 {
        match self.profile {
            TokenProfile::Normal => self.max_steps,
            TokenProfile::Economy => (self.max_steps / 2).clamp(1, 16),
            TokenProfile::Quality => self.max_steps.saturating_mul(2).min(100),
        }
    }

    /// Effective tool-output character cap sent back to the model.
    pub fn effective_max_tool_output(&self) -> usize {
        match self.profile {
            TokenProfile::Normal => self.max_tool_output,
            TokenProfile::Economy => self.max_tool_output.clamp(1_000, 12_000),
            TokenProfile::Quality => self.max_tool_output.clamp(48_000, 200_000),
        }
    }

    /// Reasoning capabilities of the active model when known. DeepSeek custom
    /// ids use the generic DeepSeek capability set; unknown OpenCode/custom
    /// ids return `None` so requests keep the configured effort verbatim.
    pub fn reasoning_caps(&self) -> Option<crate::models::ReasoningCaps> {
        if let Some(preset) = crate::models::preset(self.provider, self.opencode_plan, &self.model)
        {
            return Some(preset.reasoning);
        }
        if self.provider == ProviderKind::DeepSeek {
            return Some(crate::models::deepseek_reasoning_caps());
        }
        None
    }

    /// Resolve the effective thinking request after profile defaults and
    /// model-capability mapping. Profile defaults only apply when both
    /// `thinking` and `effort` are `auto`; explicit `/think` (or config)
    /// settings take precedence.
    pub fn effective_think(&self) -> EffectiveThink {
        let caps = self.reasoning_caps();
        let fully_auto = self.thinking == ThinkingMode::Auto && self.effort == Effort::Auto;
        let mut want_off = self.thinking == ThinkingMode::Off;
        let want_on = self.thinking == ThinkingMode::On && self.effort == Effort::Auto;
        let mut want_effort = if want_off || want_on {
            None
        } else if self.effort != Effort::Auto {
            Some(self.effort)
        } else {
            None
        };

        if fully_auto {
            match self.profile {
                TokenProfile::Normal => {}
                TokenProfile::Economy => {
                    if let Some(caps) = caps {
                        if caps.supports_off() {
                            want_off = true;
                        } else if let Some(lowest) = caps
                            .positive_efforts()
                            .filter_map(Effort::from_level_name)
                            .min()
                        {
                            want_effort = Some(lowest);
                        }
                    }
                }
                TokenProfile::Quality => {
                    if let Some(caps) = caps {
                        if let Some(highest) = caps
                            .positive_efforts()
                            .filter_map(Effort::from_level_name)
                            .max()
                        {
                            want_effort = Some(highest);
                        }
                    }
                }
            }
        }

        if self.provider == ProviderKind::DeepSeek {
            if want_off {
                return EffectiveThink {
                    thinking: ThinkingMode::Off,
                    effort: Effort::Auto,
                    label: "off",
                };
            }
            if let Some(effort) = want_effort {
                let canonical = effort.deepseek_canonical();
                return EffectiveThink {
                    thinking: ThinkingMode::On,
                    effort: canonical,
                    label: canonical.as_str(),
                };
            }
            if want_on {
                return EffectiveThink {
                    thinking: ThinkingMode::On,
                    effort: Effort::Auto,
                    label: "on",
                };
            }
            return EffectiveThink {
                thinking: ThinkingMode::Auto,
                effort: Effort::Auto,
                label: "auto",
            };
        }

        match caps {
            Some(caps) => {
                if want_off {
                    if caps.supports_off() {
                        return EffectiveThink {
                            thinking: ThinkingMode::Off,
                            effort: Effort::Auto,
                            label: "off",
                        };
                    }
                    return EffectiveThink {
                        thinking: ThinkingMode::Auto,
                        effort: Effort::Auto,
                        label: default_on_label(caps),
                    };
                }
                if let Some(effort) = want_effort {
                    if let Some(resolved) = resolve_supported_effort(caps, effort) {
                        return EffectiveThink {
                            thinking: ThinkingMode::Auto,
                            effort: resolved,
                            label: resolved.as_str(),
                        };
                    }
                    return EffectiveThink {
                        thinking: ThinkingMode::Auto,
                        effort: Effort::Auto,
                        label: default_on_label(caps),
                    };
                }
                if want_on {
                    return EffectiveThink {
                        thinking: ThinkingMode::On,
                        effort: Effort::Auto,
                        label: "on",
                    };
                }
                EffectiveThink {
                    thinking: ThinkingMode::Auto,
                    effort: Effort::Auto,
                    label: default_on_label(caps),
                }
            }
            None => {
                if want_off {
                    EffectiveThink {
                        thinking: ThinkingMode::Off,
                        effort: Effort::Auto,
                        label: "off",
                    }
                } else if let Some(effort) = want_effort {
                    EffectiveThink {
                        thinking: ThinkingMode::On,
                        effort,
                        label: effort.as_str(),
                    }
                } else if want_on {
                    EffectiveThink {
                        thinking: ThinkingMode::On,
                        effort: Effort::Auto,
                        label: "on",
                    }
                } else {
                    EffectiveThink {
                        thinking: ThinkingMode::Auto,
                        effort: Effort::Auto,
                        label: "auto",
                    }
                }
            }
        }
    }

    /// Short label of the effective thinking strength shown in the UI.
    pub fn think_display_label(&self) -> &'static str {
        self.effective_think().label
    }

    /// Label of the explicitly configured thinking setting.
    pub fn configured_think_label(&self) -> &'static str {
        if self.effort != Effort::Auto {
            self.effort.as_str()
        } else {
            self.thinking.as_str()
        }
    }

    /// Supported thinking levels for the active model, in display order.
    pub fn supported_think_levels(&self) -> Vec<&'static str> {
        match self.reasoning_caps() {
            None => vec![
                "auto", "off", "minimal", "low", "medium", "high", "xhigh", "max",
            ],
            Some(caps) => {
                if !caps.supported {
                    return vec!["off"];
                }
                let mut levels = vec!["auto"];
                if caps.supports_off() {
                    levels.push("off");
                }
                for effort in caps.efforts {
                    if *effort != "none" && !levels.contains(effort) {
                        levels.push(effort);
                    }
                }
                levels
            }
        }
    }

    /// Human-readable supported thinking summary for the active model.
    pub fn think_supported_summary(&self) -> String {
        match self.reasoning_caps() {
            Some(caps) if caps.supported => caps.think_summary(),
            Some(_) => "off (no reasoning)".to_owned(),
            None => "auto/off/minimal/low/medium/high/xhigh/max".to_owned(),
        }
    }

    /// Model-specific default effort note for `/think` and `/status`.
    pub fn think_default_note(&self) -> Option<String> {
        let caps = self.reasoning_caps()?;
        if !caps.supported {
            return Some("this model does not expose reasoning".to_owned());
        }
        if caps.positive_efforts().next().is_none() && !caps.supports_off() {
            return Some("reasoning is always on and has no adjustable levels".to_owned());
        }
        caps.default_effort
            .map(|effort| format!("model default: {effort}"))
            .or_else(|| Some("model default: provider-selected".to_owned()))
    }

    /// Set the thinking setting via its user-facing level name. Returns an
    /// optional note when a compatibility alias was mapped (for example
    /// DeepSeek maps `medium` to `high`).
    pub fn set_think(&mut self, raw: &str) -> Result<Option<String>> {
        let value = raw.trim().to_ascii_lowercase();
        if value.is_empty() {
            return Err(AsterError::config(
                "missing thinking level (use auto, off, or a supported level)",
            ));
        }
        let caps = self.reasoning_caps();
        let supported = self.think_supported_summary();
        match value.as_str() {
            "auto" | "default" => {
                self.thinking = ThinkingMode::Auto;
                self.effort = Effort::Auto;
                return Ok(None);
            }
            "off" | "none" | "disabled" => {
                if let Some(caps) = caps {
                    if !caps.supports_off() {
                        return Err(AsterError::config(format!(
                            "thinking off is not available for {} (supported: {supported})",
                            self.model
                        )));
                    }
                }
                self.thinking = ThinkingMode::Off;
                self.effort = Effort::Auto;
                return Ok(None);
            }
            _ => {}
        }
        let requested = Effort::parse(&value)?;
        if requested == Effort::Auto {
            self.thinking = ThinkingMode::Auto;
            self.effort = Effort::Auto;
            return Ok(None);
        }
        if self.provider == ProviderKind::DeepSeek {
            let canonical = requested.deepseek_canonical();
            self.thinking = ThinkingMode::On;
            self.effort = canonical;
            return Ok((canonical != requested).then(|| {
                format!(
                    "{} maps to {} on DeepSeek",
                    requested.as_str(),
                    canonical.as_str()
                )
            }));
        }
        match caps {
            None => {
                self.thinking = ThinkingMode::On;
                self.effort = requested;
                Ok(None)
            }
            Some(caps) => {
                if !caps.supported || caps.positive_efforts().next().is_none() {
                    return Err(AsterError::config(format!(
                        "no adjustable thinking levels for {} (supported: {supported})",
                        self.model
                    )));
                }
                if !caps.supports_effort(requested.as_str()) {
                    return Err(AsterError::config(format!(
                        "cannot set think '{}' for {} (supported: {supported})",
                        requested.as_str(),
                        self.model
                    )));
                }
                self.thinking = ThinkingMode::On;
                self.effort = requested;
                Ok(None)
            }
        }
    }

    /// Request/reply headroom kept below an automatic-mode context budget:
    /// 50k tokens for 1M+ budgets, capped at 10% for smaller windows.
    pub fn automatic_headroom(&self) -> usize {
        let budget = self.context_budget();
        50_000.min(budget / 10)
    }

    /// Effective context level at which automatic compaction runs.
    ///
    /// With the automatic 1M window this is ~950k tokens (50k headroom for the
    /// current request and reply); smaller model windows keep a 10% headroom.
    /// The economy profile halves the budget first (450k trigger for a 1M
    /// window). With an explicit `context_tokens` override it is 95% of the
    /// effective budget.
    pub fn compaction_threshold(&self) -> usize {
        let budget = self.context_budget();
        if self.context_tokens == 0 {
            let headroom = self.automatic_headroom();
            budget.saturating_sub(headroom).max(budget / 2)
        } else {
            (budget * 95 / 100).max(1)
        }
    }

    /// Return the configured base URL for `provider` and plan.
    pub fn base_url_for(&self, provider: ProviderKind, plan: OpenCodePlan) -> &str {
        match provider {
            ProviderKind::DeepSeek => &self.deepseek_base_url,
            ProviderKind::OpenCode => {
                let _ = plan;
                &self.opencode_base_url
            }
        }
    }

    /// Update one setting from its string form. Returns normalisation warnings.
    pub fn set(&mut self, key: &str, value: &str) -> Result<Vec<String>> {
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        match key.as_str() {
            "provider" => {
                let provider = ProviderKind::parse(value)?;
                if provider != self.provider {
                    self.provider = provider;
                    self.model = provider.default_model().to_owned();
                }
            }
            "model" => {
                if value.is_empty() {
                    return Err(AsterError::config("model must not be empty"));
                }
                if value.chars().any(|c| c.is_whitespace() || c.is_control()) || value.len() > 200 {
                    return Err(AsterError::config("model id must be a single short token"));
                }
                self.model = value.to_owned();
            }
            "opencode_plan" => self.opencode_plan = OpenCodePlan::parse(value)?,
            "deepseek_base_url" => {
                if !value.is_empty() {
                    validate_endpoint_url(value)?;
                }
                self.deepseek_base_url = value.to_owned();
            }
            "opencode_base_url" => {
                if !value.is_empty() {
                    validate_endpoint_url(value)?;
                }
                self.opencode_base_url = value.to_owned();
            }
            "thinking" => self.thinking = ThinkingMode::parse(value)?,
            "effort" => self.effort = Effort::parse(value)?,
            "profile" | "token_profile" => self.profile = TokenProfile::parse(value)?,
            "mode" => self.mode = Mode::parse(value)?,
            "theme" => {
                let Some(id) = crate::theme::canonical_theme_id(value) else {
                    let names: Vec<&str> =
                        crate::theme::THEMES.iter().map(|spec| spec.id).collect();
                    return Err(AsterError::config(format!(
                        "unknown theme '{value}' (available: {})",
                        names.join(", ")
                    )));
                };
                self.theme = id.to_owned();
            }
            "show_reasoning" => self.show_reasoning = parse_bool(value)?,
            "max_steps" => self.max_steps = parse_u32(value, "max_steps")?,
            "max_retries" => self.max_retries = parse_u32(value, "max_retries")?,
            "command_timeout_secs" => {
                self.command_timeout_secs = parse_u64(value, "command_timeout_secs")?;
            }
            "context_tokens" => self.context_tokens = parse_u32(value, "context_tokens")?,
            "mouse" => self.mouse = parse_bool(value)?,
            "max_tool_output" => {
                self.max_tool_output = parse_u32(value, "max_tool_output")? as usize;
            }
            "max_tokens" => self.max_tokens = parse_u32(value, "max_tokens")?,
            "sandbox" => self.sandbox = SandboxMode::parse(value)?,
            "truecolor" => self.truecolor = ColorMode::parse(value)?,
            other => {
                return Err(AsterError::config(format!(
                    "unknown setting '{other}' (known: provider, model, opencode_plan, deepseek_base_url, opencode_base_url, thinking, effort, profile, mode, theme, show_reasoning, max_steps, max_retries, command_timeout_secs, context_tokens, max_tool_output, max_tokens, sandbox, mouse, truecolor)"
                )));
            }
        }
        Ok(self.normalize())
    }

    /// Apply command-line overrides in memory. A provider change without an
    /// explicit model resets the model to that provider's default.
    pub fn apply_overrides(&mut self, overrides: &CliOverrides) -> Result<()> {
        if let Some(provider) = overrides.provider {
            if provider != self.provider {
                self.provider = provider;
                self.model = provider.default_model().to_owned();
            }
        }
        if let Some(plan) = overrides.opencode_plan {
            self.opencode_plan = plan;
        }
        if let Some(model) = &overrides.model {
            self.set("model", model)?;
        }
        if let Some(thinking) = overrides.thinking {
            self.thinking = thinking;
        }
        if let Some(effort) = overrides.effort {
            self.effort = effort;
        }
        if let Some(profile) = overrides.profile {
            self.profile = profile;
        }
        if let Some(mode) = overrides.mode {
            self.mode = mode;
        }
        if let Some(base) = &overrides.base_url {
            validate_endpoint_url(base.trim())?;
            match self.provider {
                ProviderKind::DeepSeek => self.deepseek_base_url = base.trim().to_owned(),
                ProviderKind::OpenCode => self.opencode_base_url = base.trim().to_owned(),
            }
        }
        Ok(())
    }
}

fn clamp_with_warning<T>(value: &mut T, min: T, max: T, name: &str, warnings: &mut Vec<String>)
where
    T: Ord + Copy + fmt::Display,
{
    if *value < min {
        warnings.push(format!("{name} was below {min}; clamped"));
        *value = min;
    } else if *value > max {
        warnings.push(format!("{name} was above {max}; clamped"));
        *value = max;
    }
}

fn parse_bool(value: &str) -> Result<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "on" | "yes" | "1" => Ok(true),
        "false" | "off" | "no" | "0" => Ok(false),
        other => Err(AsterError::config(format!(
            "invalid boolean '{other}' (expected true or false)"
        ))),
    }
}

fn parse_u32(value: &str, name: &str) -> Result<u32> {
    value
        .trim()
        .parse::<u32>()
        .map_err(|_| AsterError::config(format!("{name} must be a non-negative integer")))
}

fn default_on_label(caps: crate::models::ReasoningCaps) -> &'static str {
    if !caps.supported {
        return "off";
    }
    if !caps.supports_off() && caps.positive_efforts().next().is_none() {
        "on"
    } else {
        "auto"
    }
}

fn resolve_supported_effort(
    caps: crate::models::ReasoningCaps,
    requested: Effort,
) -> Option<Effort> {
    let levels: Vec<Effort> = caps
        .positive_efforts()
        .filter_map(Effort::from_level_name)
        .collect();
    if levels.is_empty() {
        return None;
    }
    if levels.contains(&requested) {
        return Some(requested);
    }
    let target = requested as i16;
    levels
        .into_iter()
        .min_by_key(|effort| ((*effort as i16 - target).abs(), *effort as i16))
}

fn parse_u64(value: &str, name: &str) -> Result<u64> {
    value
        .trim()
        .parse::<u64>()
        .map_err(|_| AsterError::config(format!("{name} must be a non-negative integer")))
}

/// Explicit command-line overrides applied on top of the config file.
#[derive(Clone, Debug, Default)]
pub struct CliOverrides {
    pub provider: Option<ProviderKind>,
    pub model: Option<String>,
    pub opencode_plan: Option<OpenCodePlan>,
    pub base_url: Option<String>,
    pub thinking: Option<ThinkingMode>,
    pub effort: Option<Effort>,
    pub profile: Option<TokenProfile>,
    pub mode: Option<Mode>,
}

/// Run `f` with `key = value` temporarily set for the lifetime of the call.
/// Only used by unit tests that need deterministic environment variables.
#[cfg(test)]
pub(crate) fn with_env_var<T>(key: &str, value: Option<&str>, f: impl FnOnce() -> T) -> T {
    let previous = env::var_os(key);
    match value {
        Some(value) => env::set_var(key, value),
        None => env::remove_var(key),
    }
    let result = f();
    match previous {
        Some(value) => env::set_var(key, value),
        None => env::remove_var(key),
    }
    result
}

/// Create a config directory and load a config from it (helper for tests).
pub fn config_in_dir(dir: &Path) -> PathBuf {
    let _ = fs::create_dir_all(dir);
    dir.join("config.toml")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane() {
        let config = Config::default();
        assert_eq!(config.provider, ProviderKind::OpenCode);
        assert_eq!(config.opencode_plan, OpenCodePlan::Go);
        assert_eq!(config.model, "glm-5.3");
        assert_eq!(config.mode, Mode::Build);
        assert_eq!(config.theme, "one-atom-dark");
        assert_eq!(config.max_steps, 32);
        assert_eq!(config.context_tokens, 0);
        assert!(config.mouse);
        assert_eq!(config.context_window(), 1_000_000);
        assert_eq!(config.context_budget(), 1_000_000);
        assert_eq!(config.compaction_threshold(), 950_000);
    }

    #[test]
    fn malformed_config_warns_and_uses_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::from_root(dir.path());
        fs::write(&paths.config_file, "provider = [not valid").unwrap();
        let loaded = Config::load(&paths);
        assert!(loaded.existed);
        assert_ne!(loaded.warnings, Vec::<String>::new());
        assert_eq!(loaded.config, Config::default());
    }

    #[test]
    fn partial_config_uses_defaults_for_missing_fields() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::from_root(dir.path());
        fs::write(
            &paths.config_file,
            "provider = \"deepseek\"\nmodel = \"deepseek-v4-pro\"\nmax_steps = 999\n",
        )
        .unwrap();
        let loaded = Config::load(&paths);
        assert_eq!(loaded.config.provider, ProviderKind::DeepSeek);
        assert_eq!(loaded.config.model, "deepseek-v4-pro");
        assert_eq!(loaded.config.max_steps, 100);
        assert!(loaded.warnings.iter().any(|w| w.contains("max_steps")));
        assert_eq!(loaded.config.opencode_plan, OpenCodePlan::Go);
    }

    #[test]
    fn save_and_reload_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::from_root(dir.path());
        let mut config = Config::default();
        config.set("provider", "deepseek").unwrap();
        config.set("model", "deepseek-v4-pro").unwrap();
        config.set("show_reasoning", "false").unwrap();
        config.set("command_timeout_secs", "45").unwrap();
        config.save(&paths).unwrap();
        let loaded = Config::load(&paths);
        assert_eq!(loaded.config, config);
        assert_eq!(loaded.warnings, Vec::<String>::new());
    }

    #[test]
    fn legacy_context_budget_migrates_to_automatic_1m_window() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::from_root(dir.path());
        fs::write(
            &paths.config_file,
            "provider = \"deepseek\"\nmodel = \"deepseek-flash\"\ncontext_tokens = 96000\n",
        )
        .unwrap();
        let loaded = Config::load(&paths);
        assert_eq!(loaded.config.context_tokens, 0);
        assert_eq!(loaded.config.context_budget(), 1_000_000);
        assert!(loaded
            .warnings
            .iter()
            .any(|w| w.contains("migrated legacy context_tokens")));

        // An explicit non-default budget is preserved, while the window stays 1M.
        fs::write(
            &paths.config_file,
            "provider = \"deepseek\"\nmodel = \"deepseek-v4-pro\"\ncontext_tokens = 64000\n",
        )
        .unwrap();
        let loaded = Config::load(&paths);
        assert_eq!(loaded.config.context_tokens, 64_000);
        assert_eq!(loaded.config.context_window(), 1_000_000);
        assert_eq!(loaded.config.context_budget(), 64_000);
        assert_eq!(loaded.config.compaction_threshold(), 60_800);

        // New configs are written with automatic budget (0) and schema version 2.
        let text = Config::default().to_commented_toml();
        assert!(text.contains("config_version = 2"));
        assert!(text.contains("context_tokens = 0"));
        assert!(text.contains("mouse = true"));
    }

    #[test]
    fn legacy_mode_values_deserialize_and_new_modes_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::from_root(dir.path());
        fs::write(&paths.config_file, "mode = \"auto\"\n").unwrap();
        assert_eq!(Config::load(&paths).config.mode, Mode::Build);
        fs::write(&paths.config_file, "mode = \"readonly\"\n").unwrap();
        assert_eq!(Config::load(&paths).config.mode, Mode::Plan);
        fs::write(&paths.config_file, "mode = \"ask\"\n").unwrap();
        assert_eq!(Config::load(&paths).config.mode, Mode::Ask);
        let mut config = Config::default();
        config.set("mode", "plan").unwrap();
        assert_eq!(config.mode, Mode::Plan);
        config.set("mode", "build").unwrap();
        assert_eq!(config.mode, Mode::Build);
        assert!(config.set("mode", "nonsense").is_err());
        let text = toml::to_string(&config).unwrap();
        assert!(text.contains("mode = \"build\""));
        assert!(text.contains("theme = \"one-atom-dark\""));
    }

    #[test]
    fn theme_setting_accepts_names_and_rejects_unknown() {
        let mut config = Config::default();
        config.set("theme", "Dracula").unwrap();
        assert_eq!(config.theme, "dracula");
        config.set("theme", "One Atom Dark").unwrap();
        assert_eq!(config.theme, "one-atom-dark");
        let error = config
            .set("theme", "no-such-theme")
            .unwrap_err()
            .to_string();
        assert!(error.contains("available"));
        assert!(error.contains("one-atom-dark"));
    }

    #[test]
    fn set_validates_values() {
        let mut config = Config::default();
        assert!(config.set("provider", "nope").is_err());
        assert!(config.set("max_steps", "abc").is_err());
        assert!(config
            .set("deepseek_base_url", "http://evil.example")
            .is_err());
        assert!(config
            .set("opencode_base_url", "http://127.0.0.1:9000/v1")
            .is_ok());
        assert!(config.set("unknown_key", "1").is_err());
        config.set("provider", "deepseek").unwrap();
        assert_eq!(config.model, "deepseek-flash");
        assert_eq!(config.provider, ProviderKind::DeepSeek);
    }

    #[test]
    fn effort_maps_to_deepseek_values() {
        assert_eq!(Effort::Auto.deepseek_value(), None);
        assert_eq!(Effort::Low.deepseek_value(), Some("low"));
        assert_eq!(Effort::Medium.deepseek_value(), Some("high"));
        assert_eq!(Effort::Xhigh.deepseek_value(), Some("high"));
        assert_eq!(Effort::Max.deepseek_value(), Some("max"));
    }

    #[test]
    fn overrides_change_provider_and_model() {
        let mut config = Config::default();
        let overrides = CliOverrides {
            provider: Some(ProviderKind::DeepSeek),
            ..CliOverrides::default()
        };
        config.apply_overrides(&overrides).unwrap();
        assert_eq!(config.provider, ProviderKind::DeepSeek);
        assert_eq!(config.model, "deepseek-flash");

        let overrides = CliOverrides {
            provider: Some(ProviderKind::OpenCode),
            model: Some("kimi-k3".to_owned()),
            opencode_plan: Some(OpenCodePlan::Payg),
            base_url: Some("http://127.0.0.1:9999/v1".to_owned()),
            ..CliOverrides::default()
        };
        config.apply_overrides(&overrides).unwrap();
        assert_eq!(config.provider, ProviderKind::OpenCode);
        assert_eq!(config.model, "kimi-k3");
        assert_eq!(config.opencode_plan, OpenCodePlan::Payg);
        assert_eq!(config.opencode_base_url, "http://127.0.0.1:9999/v1");

        let overrides = CliOverrides {
            profile: Some(TokenProfile::Quality),
            ..CliOverrides::default()
        };
        config.apply_overrides(&overrides).unwrap();
        assert_eq!(config.profile, TokenProfile::Quality);
    }

    #[test]
    fn paths_follow_aster_home() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let paths = with_env_var("ASTER_HOME", Some(root), Paths::discover);
        assert_eq!(paths.config_file, dir.path().join("config.toml"));
        assert_eq!(paths.sessions_dir, dir.path().join("sessions"));
    }

    #[test]
    fn token_profiles_adjust_limits_and_expose_only_non_normal_badges() {
        let mut config = Config::default();
        assert_eq!(config.profile, TokenProfile::Normal);
        assert_eq!(config.profile.badge(), None);
        assert_eq!(config.context_budget(), 1_000_000);
        assert_eq!(config.compaction_threshold(), 950_000);
        assert_eq!(config.effective_max_steps(), 32);
        assert_eq!(config.effective_max_tool_output(), 24_000);
        assert_eq!(config.think_display_label(), "auto");
        assert_eq!(
            config.supported_think_levels(),
            vec!["auto", "low", "high", "max"]
        );

        config.profile = TokenProfile::Economy;
        assert_eq!(config.profile.badge(), Some("SAVE TOKENS"));
        assert_eq!(config.context_budget(), 500_000);
        assert_eq!(config.compaction_threshold(), 450_000);
        assert_eq!(config.effective_max_steps(), 16);
        assert_eq!(config.effective_max_tool_output(), 12_000);
        assert_eq!(config.think_display_label(), "low");

        config.profile = TokenProfile::Quality;
        assert_eq!(config.profile.badge(), Some("HIGH QUALITY"));
        assert_eq!(config.context_budget(), 1_000_000);
        assert_eq!(config.compaction_threshold(), 950_000);
        assert_eq!(config.effective_max_steps(), 64);
        assert_eq!(config.effective_max_tool_output(), 48_000);
        assert_eq!(config.think_display_label(), "max");

        // Explicit context budgets are halved by economy, kept by normal/quality.
        config.context_tokens = 64_000;
        config.profile = TokenProfile::Economy;
        assert_eq!(config.context_budget(), 32_000);
        assert_eq!(config.compaction_threshold(), 30_400);
        config.profile = TokenProfile::Normal;
        assert_eq!(config.context_budget(), 64_000);
        assert_eq!(config.compaction_threshold(), 60_800);

        // Smaller model windows keep 10% headroom instead of 50k.
        let mut free = Config {
            provider: ProviderKind::OpenCode,
            opencode_plan: OpenCodePlan::Payg,
            model: "deepseek-v4.1-flash-free".to_owned(),
            ..Config::default()
        };
        assert_eq!(free.context_window(), 200_000);
        assert_eq!(free.context_budget(), 200_000);
        assert_eq!(free.compaction_threshold(), 180_000);
        free.profile = TokenProfile::Economy;
        assert_eq!(free.context_budget(), 100_000);
        assert_eq!(free.compaction_threshold(), 90_000);

        // Aliases and the config key.
        assert_eq!(TokenProfile::parse("eco").unwrap(), TokenProfile::Economy);
        assert_eq!(
            TokenProfile::parse("balanced").unwrap(),
            TokenProfile::Normal
        );
        assert_eq!(TokenProfile::parse("best").unwrap(), TokenProfile::Quality);
        let mut config = Config::default();
        config.set("profile", "economy").unwrap();
        assert_eq!(config.profile, TokenProfile::Economy);
        assert!(Config::default()
            .to_commented_toml()
            .contains("profile = \"normal\""));
    }

    #[test]
    fn effective_thinking_respects_profiles_explicit_settings_and_model_caps() {
        // Default GLM-5.3: automatic thinking, low/high/max levels, no off.
        let mut config = Config::default();
        assert_eq!(config.effective_think().label, "auto");
        assert_eq!(config.effective_think().thinking, ThinkingMode::Auto);
        assert!(config.set_think("off").is_err());
        assert!(config.set_think("medium").is_err());
        let error = config.set_think("medium").unwrap_err().to_string();
        assert!(error.contains("auto/low/high/max"), "{error}");
        config.set_think("high").unwrap();
        assert_eq!(config.thinking, ThinkingMode::On);
        assert_eq!(config.effort, Effort::High);
        assert_eq!(config.think_display_label(), "high");
        // Explicit thinking overrides the profile's automatic choice, while
        // the profile still controls the other limits.
        config.profile = TokenProfile::Economy;
        assert_eq!(config.think_display_label(), "high");
        assert_eq!(config.effective_max_steps(), 16);
        config.set_think("auto").unwrap();
        assert_eq!(config.think_display_label(), "low");

        // DeepSeek official models: profile auto picks off/max; aliases map to
        // low/high/max.
        let mut config = Config {
            provider: ProviderKind::DeepSeek,
            model: "deepseek-flash".to_owned(),
            ..Config::default()
        };
        assert_eq!(config.think_display_label(), "auto");
        let note = config.set_think("medium").unwrap().unwrap();
        assert!(note.contains("maps to high"), "{note}");
        assert_eq!(config.thinking, ThinkingMode::On);
        assert_eq!(config.effort, Effort::High);
        assert_eq!(config.think_display_label(), "high");
        config.set_think("minimal").unwrap();
        assert_eq!(config.effort, Effort::Low);
        config.set_think("off").unwrap();
        assert_eq!(config.thinking, ThinkingMode::Off);
        assert_eq!(config.think_display_label(), "off");
        config.set_think("auto").unwrap();
        config.profile = TokenProfile::Economy;
        assert_eq!(config.effective_think().thinking, ThinkingMode::Off);
        assert_eq!(config.think_display_label(), "off");
        config.profile = TokenProfile::Quality;
        assert_eq!(config.effective_think().thinking, ThinkingMode::On);
        assert_eq!(config.effective_think().effort, Effort::Max);
        assert_eq!(config.think_display_label(), "max");

        // Free OpenCode model: toggle + low/high/max, on pay-as-you-go.
        let mut config = Config {
            provider: ProviderKind::OpenCode,
            opencode_plan: OpenCodePlan::Payg,
            model: "deepseek-v4.1-flash-free".to_owned(),
            ..Config::default()
        };
        assert_eq!(
            config.supported_think_levels(),
            vec!["auto", "off", "low", "high", "max"]
        );
        config.profile = TokenProfile::Economy;
        assert_eq!(config.effective_think().thinking, ThinkingMode::Off);
        assert_eq!(config.think_display_label(), "off");
        config.profile = TokenProfile::Quality;
        assert_eq!(config.effective_think().effort, Effort::Max);
        assert_eq!(config.think_display_label(), "max");
        config.profile = TokenProfile::Normal;
        config.set_think("off").unwrap();
        assert_eq!(config.thinking, ThinkingMode::Off);
        config.set_think("high").unwrap();
        assert_eq!(config.effort, Effort::High);
        assert!(config
            .set_think("medium")
            .unwrap_err()
            .to_string()
            .contains("auto/off/low/high/max"));

        // Toggle-only model: auto/off only.
        let mut config = Config {
            provider: ProviderKind::OpenCode,
            opencode_plan: OpenCodePlan::Payg,
            model: "minimax-m3".to_owned(),
            ..Config::default()
        };
        assert_eq!(config.supported_think_levels(), vec!["auto", "off"]);
        assert!(config
            .set_think("low")
            .unwrap_err()
            .to_string()
            .contains("no adjustable thinking levels"));
        config.set_think("off").unwrap();
        config.set_think("auto").unwrap();
        config.profile = TokenProfile::Economy;
        assert_eq!(config.think_display_label(), "off");
        config.profile = TokenProfile::Quality;
        assert_eq!(config.think_display_label(), "auto");

        // Fixed-reasoning model: only auto is accepted and the effective label
        // is "on".
        let mut config = Config {
            provider: ProviderKind::OpenCode,
            opencode_plan: OpenCodePlan::Payg,
            model: "big-pickle".to_owned(),
            ..Config::default()
        };
        assert_eq!(config.supported_think_levels(), vec!["auto"]);
        assert_eq!(config.think_supported_summary(), "auto (fixed on)");
        assert_eq!(config.think_display_label(), "on");
        assert!(config.set_think("off").is_err());
        assert!(config.set_think("low").is_err());
        config.set_think("auto").unwrap();
        config.profile = TokenProfile::Economy;
        assert_eq!(config.think_display_label(), "on");
        config.profile = TokenProfile::Quality;
        assert_eq!(config.think_display_label(), "on");

        // Model default note is surfaced for models with an explicit default.
        let config = Config {
            provider: ProviderKind::OpenCode,
            opencode_plan: OpenCodePlan::Go,
            model: "kimi-k3.1-pro".to_owned(),
            ..Config::default()
        };
        assert!(config
            .think_default_note()
            .unwrap()
            .contains("model default: max"));

        // Unknown custom OpenCode id: accept configured levels verbatim.
        let mut config = Config {
            provider: ProviderKind::OpenCode,
            opencode_plan: OpenCodePlan::Payg,
            model: "my-custom-model".to_owned(),
            ..Config::default()
        };
        assert_eq!(config.think_display_label(), "auto");
        config.set_think("minimal").unwrap();
        assert_eq!(config.effort, Effort::Minimal);
        assert_eq!(config.think_display_label(), "minimal");
        config.set_think("off").unwrap();
        assert_eq!(config.think_display_label(), "off");
    }

    #[test]
    fn minimal_effort_parses_and_maps_for_deepseek() {
        assert_eq!(Effort::parse("minimal").unwrap(), Effort::Minimal);
        assert_eq!(Effort::Minimal.as_str(), "minimal");
        assert_eq!(Effort::Minimal.deepseek_value(), Some("low"));
        assert_eq!(Effort::Minimal.deepseek_canonical(), Effort::Low);
        assert_eq!(Effort::parse("ultra").unwrap(), Effort::Max);
        let error = Effort::parse("nonsense").unwrap_err().to_string();
        assert!(error.contains("invalid effort 'nonsense'"), "{error}");
        assert!(error.contains("minimal"), "{error}");
    }
}
