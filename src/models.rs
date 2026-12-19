//! Bundled model presets and remote model-catalogue parsing.
//!
//! Catalogues change over time. The bundled list is a curated snapshot of
//! coding models that speak the OpenAI Chat Completions protocol natively at
//! both providers (plus the limited-time OpenCode free tier for reference);
//! any other model id can still be used with `/model <id>` or
//! `aster config set model <id>`, and `aster models --refresh` lists the live
//! catalogue from the provider.

use serde_json::Value;

use crate::provider::{OpenCodePlan, ProviderKind};

/// Reasoning controls advertised by a model catalogue entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReasoningCaps {
    pub supported: bool,
    /// A toggle adds an `off`/`none` option.
    pub toggle: bool,
    /// Canonical effort names accepted by the model (may include `none`).
    pub efforts: &'static [&'static str],
    pub default_effort: Option<&'static str>,
}

impl ReasoningCaps {
    pub const fn unsupported() -> Self {
        Self {
            supported: false,
            toggle: false,
            efforts: &[],
            default_effort: None,
        }
    }

    /// Reasoning is always on with no adjustable level.
    pub const fn fixed() -> Self {
        Self {
            supported: true,
            toggle: false,
            efforts: &[],
            default_effort: None,
        }
    }

    pub const fn levels(
        efforts: &'static [&'static str],
        toggle: bool,
        default_effort: Option<&'static str>,
    ) -> Self {
        Self {
            supported: true,
            toggle,
            efforts,
            default_effort,
        }
    }

    pub fn supports_off(&self) -> bool {
        self.supported && (self.toggle || self.efforts.contains(&"none"))
    }

    pub fn positive_efforts(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.efforts
            .iter()
            .copied()
            .filter(|effort| *effort != "none")
    }

    pub fn supports_effort(&self, level: &str) -> bool {
        self.supported && self.efforts.contains(&level)
    }

    /// Human-readable list of supported thinking strengths, e.g.
    /// `auto/off/low/high/max` or `auto (fixed on)`.
    pub fn think_summary(&self) -> String {
        summarize_thinking(
            self.supported,
            self.supports_off(),
            self.efforts,
            self.default_effort,
            false,
        )
    }

    /// Compact badge/details form including the model default when known.
    pub fn think_details(&self) -> String {
        summarize_thinking(
            self.supported,
            self.supports_off(),
            self.efforts,
            self.default_effort,
            true,
        )
    }
}

fn summarize_thinking(
    supported: bool,
    supports_off: bool,
    efforts: &[&str],
    default_effort: Option<&str>,
    include_default: bool,
) -> String {
    if !supported {
        return "not supported (no reasoning)".to_owned();
    }
    let mut parts: Vec<&str> = vec!["auto"];
    if supports_off {
        parts.push("off");
    }
    for effort in efforts {
        if *effort != "none" && !parts.contains(effort) {
            parts.push(effort);
        }
    }
    let mut text = if parts.len() == 1 && !supports_off {
        "auto (fixed on)".to_owned()
    } else {
        parts.join("/")
    };
    if include_default {
        if let Some(default) = default_effort {
            text.push_str(&format!(" · model default: {default}"));
        }
    }
    text
}

/// One bundled model preset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub note: &'static str,
    /// Context window in tokens.
    pub context: u32,
    pub reasoning: ReasoningCaps,
}

const DEEPSEEK_REASONING: ReasoningCaps =
    ReasoningCaps::levels(&["low", "high", "max"], true, Some("high"));

/// Generic DeepSeek Chat Completions reasoning capabilities, used for custom
/// model ids served through a DeepSeek-compatible endpoint.
pub fn deepseek_reasoning_caps() -> ReasoningCaps {
    DEEPSEEK_REASONING
}

const LOW_HIGH_MAX: ReasoningCaps = ReasoningCaps::levels(&["low", "high", "max"], false, None);
const LOW_HIGH_MAX_TOGGLE: ReasoningCaps =
    ReasoningCaps::levels(&["low", "high", "max"], true, None);
const LOW_HIGH_MAX_DEFAULT_MAX: ReasoningCaps =
    ReasoningCaps::levels(&["low", "high", "max"], false, Some("max"));
const HIGH_MAX: ReasoningCaps = ReasoningCaps::levels(&["high", "max"], false, None);
const HIGH_MAX_TOGGLE: ReasoningCaps = ReasoningCaps::levels(&["high", "max"], true, None);
const MAX_ONLY: ReasoningCaps = ReasoningCaps::levels(&["max"], false, None);
const LOW_MEDIUM_HIGH_XHIGH_MAX: ReasoningCaps =
    ReasoningCaps::levels(&["low", "medium", "high", "xhigh", "max"], false, None);
const LOW_MEDIUM_HIGH_XHIGH_MAX_DEFAULT_MAX: ReasoningCaps = ReasoningCaps::levels(
    &["low", "medium", "high", "xhigh", "max"],
    false,
    Some("max"),
);
const LOW_MEDIUM_XHIGH_TOGGLE: ReasoningCaps =
    ReasoningCaps::levels(&["low", "medium", "xhigh"], true, None);
const NONE_HIGH: ReasoningCaps = ReasoningCaps::levels(&["none", "high"], false, None);
const NEMOTRON_SUPER: ReasoningCaps = ReasoningCaps::levels(
    &["none", "minimal", "low", "medium", "high", "xhigh"],
    false,
    None,
);
const MUSE_EMBER: ReasoningCaps = ReasoningCaps::levels(
    &["minimal", "low", "medium", "high", "xhigh", "max"],
    false,
    None,
);
const SUBQ_SAVANT: ReasoningCaps =
    ReasoningCaps::levels(&["low", "high", "max"], false, Some("high"));

pub const DEEPSEEK_MODELS: &[Preset] = &[
    Preset {
        id: "deepseek-flash",
        name: "DeepSeek Flash",
        note: "fast everyday coding · thinking · low cost · 1M context",
        context: 1_000_000,
        reasoning: DEEPSEEK_REASONING,
    },
    Preset {
        id: "deepseek-v4-pro",
        name: "DeepSeek V4 Pro",
        note: "deeper reasoning · stronger agent · higher cost · 1M context",
        context: 1_000_000,
        reasoning: DEEPSEEK_REASONING,
    },
];

pub const OPENCODE_GO_MODELS: &[Preset] = &[
    Preset {
        id: "glm-5.3",
        name: "GLM-5.3",
        note: "balanced flagship · 1M context · generous Go allowance",
        context: 1_000_000,
        reasoning: LOW_HIGH_MAX,
    },
    Preset {
        id: "deepseek-v4.1-flash",
        name: "DeepSeek V4.1 Flash",
        note: "fast and economical · 1M context",
        context: 1_000_000,
        reasoning: LOW_HIGH_MAX,
    },
    Preset {
        id: "kimi-k3.1-pro",
        name: "Kimi K3.1 Pro",
        note: "strong long-horizon agent model",
        context: 1_048_576,
        reasoning: LOW_HIGH_MAX_DEFAULT_MAX,
    },
    Preset {
        id: "glm-5.3-flash",
        name: "GLM-5.3 Flash",
        note: "lighter, faster GLM",
        context: 1_000_000,
        reasoning: LOW_HIGH_MAX,
    },
    Preset {
        id: "deepseek-v4.1-flash-fast",
        name: "DeepSeek V4.1 Flash Fast",
        note: "faster Flash tier",
        context: 1_000_000,
        reasoning: LOW_HIGH_MAX_TOGGLE,
    },
    Preset {
        id: "deepseek-v4-pro",
        name: "DeepSeek V4 Pro",
        note: "deeper reasoning",
        context: 1_000_000,
        reasoning: HIGH_MAX,
    },
    Preset {
        id: "kimi-k3",
        name: "Kimi K3",
        note: "previous Kimi flagship",
        context: 1_048_576,
        reasoning: MAX_ONLY,
    },
    Preset {
        id: "minimax-m3.1-flash",
        name: "MiniMax M3.1 Flash",
        note: "fast general-purpose agent model",
        context: 1_000_000,
        reasoning: LOW_MEDIUM_HIGH_XHIGH_MAX,
    },
    Preset {
        id: "step-5",
        name: "Step 5",
        note: "1M context · high throughput",
        context: 1_000_000,
        reasoning: LOW_MEDIUM_HIGH_XHIGH_MAX,
    },
    Preset {
        id: "glm-5.4",
        name: "GLM-5.4",
        note: "newer GLM release",
        context: 1_000_000,
        reasoning: LOW_HIGH_MAX,
    },
    Preset {
        id: "minimax-m4",
        name: "MiniMax M4",
        note: "MiniMax flagship",
        context: 1_000_000,
        reasoning: LOW_MEDIUM_HIGH_XHIGH_MAX_DEFAULT_MAX,
    },
    Preset {
        id: "mimo-v2.6-pro",
        name: "MiMo-V2.6-Pro",
        note: "capable mid-size model",
        context: 1_048_576,
        reasoning: ReasoningCaps::fixed(),
    },
];

pub const OPENCODE_PAYG_MODELS: &[Preset] = &[
    Preset {
        id: "glm-5.3",
        name: "GLM-5.3",
        note: "balanced flagship · 1M context",
        context: 1_000_000,
        reasoning: LOW_HIGH_MAX,
    },
    Preset {
        id: "deepseek-v4.1-flash",
        name: "DeepSeek V4.1 Flash",
        note: "fast and economical · 1M context",
        context: 1_000_000,
        reasoning: LOW_HIGH_MAX_TOGGLE,
    },
    Preset {
        id: "deepseek-v4-pro",
        name: "DeepSeek V4 Pro",
        note: "deeper reasoning",
        context: 1_000_000,
        reasoning: HIGH_MAX_TOGGLE,
    },
    Preset {
        id: "kimi-k3",
        name: "Kimi K3",
        note: "long context coding model",
        context: 1_048_576,
        reasoning: LOW_HIGH_MAX_TOGGLE,
    },
    Preset {
        id: "kimi-k3.1-pro",
        name: "Kimi K3.1 Pro",
        note: "strong long-horizon agent model",
        context: 1_048_576,
        reasoning: LOW_HIGH_MAX_DEFAULT_MAX,
    },
    Preset {
        id: "glm-5.3-flash",
        name: "GLM-5.3 Flash",
        note: "lighter, faster GLM",
        context: 1_000_000,
        reasoning: LOW_HIGH_MAX,
    },
    Preset {
        id: "qwen3.8-max",
        name: "Qwen3.8 Max",
        note: "Qwen flagship · 262k context",
        context: 262_144,
        reasoning: LOW_MEDIUM_XHIGH_TOGGLE,
    },
    Preset {
        id: "minimax-m3",
        name: "MiniMax-M3",
        note: "general-purpose agent model · toggle-only reasoning",
        context: 512_000,
        reasoning: ReasoningCaps::levels(&[], true, None),
    },
    Preset {
        id: "mistral-large-4",
        name: "Mistral Large 4",
        note: "Mistral flagship · 524k context",
        context: 524_288,
        reasoning: NONE_HIGH,
    },
    Preset {
        id: "deepseek-v4.1-flash-fast",
        name: "DeepSeek V4.1 Flash Fast",
        note: "faster Flash tier",
        context: 1_000_000,
        reasoning: LOW_HIGH_MAX_TOGGLE,
    },
];

/// Public OpenCode free-tier chat models (limited-time promotions).
///
/// Live snapshot from `https://opencode.ai/inference/v1/models` on 2026-12-19.
/// OpenCode's documentation says free-tier chat models are served only from
/// inside the OpenCode client and other clients normally receive HTTP 403/429;
/// Aster lists them for visibility and lets you select them in case the
/// gateway policy changes or your key is accepted. Promotions, regions and
/// data-retention terms change frequently — check `/free` or `aster models`.
pub const OPENCODE_FREE_MODELS: &[Preset] = &[
    Preset {
        id: "big-pickle",
        name: "Big Pickle",
        note: "free promo · stealth · limited time · data may improve model",
        context: 200_000,
        reasoning: ReasoningCaps::fixed(),
    },
    Preset {
        id: "mimo-v2.6-flash-free",
        name: "MiMo-V2.6-Flash Free",
        note: "free promo · limited time · feedback",
        context: 200_000,
        reasoning: ReasoningCaps::fixed(),
    },
    Preset {
        id: "deepseek-v4.1-flash-free",
        name: "DeepSeek V4.1 Flash Free",
        note: "free promo · limited time · zero-retention",
        context: 200_000,
        reasoning: LOW_HIGH_MAX_TOGGLE,
    },
    Preset {
        id: "iceman-free",
        name: "Iceman Free",
        note: "free promo · stealth · limited time · data used to improve",
        context: 262_144,
        reasoning: ReasoningCaps::fixed(),
    },
    Preset {
        id: "nemotron-3.5-super-vl-free",
        name: "Nemotron 3.5 Super VL Free",
        note: "free promo · NVIDIA trial · logged for service improvement",
        context: 1_048_576,
        reasoning: NEMOTRON_SUPER,
    },
    Preset {
        id: "nemotron-3.5-lightning-free",
        name: "Nemotron 3.5 Lightning Free",
        note: "free promo · NVIDIA trial · logged for service improvement",
        context: 262_144,
        reasoning: ReasoningCaps::fixed(),
    },
    Preset {
        id: "hy4-flash-free",
        name: "Hy4 flash Free",
        note: "free promo · limited time · zero-retention",
        context: 1_048_576,
        reasoning: NONE_HIGH,
    },
    Preset {
        id: "subq-savant-1.4-free",
        name: "SubQ Savant 1.4 Free",
        note: "free promo · beta · daily limit · retained for misuse review",
        context: 4_194_304,
        reasoning: SUBQ_SAVANT,
    },
    Preset {
        id: "muse-ember-1.1-free",
        name: "Muse Ember 1.1 Free",
        note: "free promo · region-limited · 30d retention · not used for training",
        context: 1_048_576,
        reasoning: MUSE_EMBER,
    },
    Preset {
        id: "flint-v1.1-free",
        name: "Flint 1.1 Free",
        note: "free promo · limited time · data may improve model",
        context: 262_144,
        reasoning: ReasoningCaps::fixed(),
    },
];

/// Free entries that are not usable as chat/tool models from Aster.
pub const OPENCODE_FREE_NON_CHAT: &[Preset] = &[Preset {
    id: "jev-1.13-free",
    name: "Jev 1.13 Free",
    note: "free promo · decision (System One) API only · no chat, tools, or reasoning",
    context: 64_000,
    reasoning: ReasoningCaps::unsupported(),
}];

/// Find a bundled preset by provider, plan, and model id. Free models use the
/// pay-as-you-go endpoint, so they are searched when the plan is `Payg`.
pub fn preset(provider: ProviderKind, plan: OpenCodePlan, id: &str) -> Option<&'static Preset> {
    match provider {
        ProviderKind::DeepSeek => DEEPSEEK_MODELS.iter().find(|preset| preset.id == id),
        ProviderKind::OpenCode => match plan {
            OpenCodePlan::Go => OPENCODE_GO_MODELS.iter().find(|preset| preset.id == id),
            OpenCodePlan::Payg => OPENCODE_PAYG_MODELS
                .iter()
                .chain(OPENCODE_FREE_MODELS.iter())
                .find(|preset| preset.id == id),
        },
    }
}

/// Whether `id` is one of the bundled OpenCode free promotions.
pub fn is_free_model(id: &str) -> bool {
    OPENCODE_FREE_MODELS.iter().any(|preset| preset.id == id)
}

/// One selectable row in the model picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelChoice {
    pub provider: ProviderKind,
    pub plan: OpenCodePlan,
    pub id: String,
    pub name: String,
    pub note: String,
    pub group: &'static str,
}

fn choice_note(preset: &Preset) -> String {
    format!(
        "think {} · {}",
        preset.reasoning.think_summary(),
        preset.note
    )
}

fn choice_for(
    preset: &Preset,
    provider: ProviderKind,
    plan: OpenCodePlan,
    group: &'static str,
) -> ModelChoice {
    ModelChoice {
        provider,
        plan,
        id: preset.id.to_owned(),
        name: preset.name.to_owned(),
        note: choice_note(preset),
        group,
    }
}

/// All bundled choices in picker order.
pub fn bundled_choices() -> Vec<ModelChoice> {
    let mut choices = Vec::new();
    for preset in DEEPSEEK_MODELS {
        choices.push(choice_for(
            preset,
            ProviderKind::DeepSeek,
            OpenCodePlan::Go,
            "DeepSeek API",
        ));
    }
    for preset in OPENCODE_GO_MODELS {
        choices.push(choice_for(
            preset,
            ProviderKind::OpenCode,
            OpenCodePlan::Go,
            "OpenCode Go",
        ));
    }
    for preset in OPENCODE_PAYG_MODELS {
        choices.push(choice_for(
            preset,
            ProviderKind::OpenCode,
            OpenCodePlan::Payg,
            "OpenCode Pay-as-you-go",
        ));
    }
    for preset in OPENCODE_FREE_MODELS {
        choices.push(choice_for(
            preset,
            ProviderKind::OpenCode,
            OpenCodePlan::Payg,
            "OpenCode Free",
        ));
    }
    choices
}

/// Known context window for a bundled model id.
pub fn context_window(provider: ProviderKind, plan: OpenCodePlan, id: &str) -> Option<u32> {
    preset(provider, plan, id).map(|preset| preset.context)
}

/// Display name for a model id, falling back to the id itself.
pub fn display_name(provider: ProviderKind, plan: OpenCodePlan, id: &str) -> String {
    preset(provider, plan, id).map_or_else(|| id.to_owned(), |preset| preset.name.to_owned())
}

/// A model returned by a live `/models` endpoint.
#[derive(Clone, Debug, PartialEq)]
pub struct RemoteModel {
    pub id: String,
    pub name: String,
    pub kind: Option<String>,
    pub context: Option<u64>,
    pub api_families: Vec<String>,
    pub note: Option<String>,
    pub reasoning: Option<RemoteReasoning>,
    pub free: bool,
    pub tools: Option<bool>,
}

/// Reasoning controls parsed from a live model-catalogue entry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemoteReasoning {
    pub supported: bool,
    pub toggle: bool,
    pub efforts: Vec<String>,
    pub default_effort: Option<String>,
}

impl RemoteReasoning {
    pub fn supports_off(&self) -> bool {
        self.supported && (self.toggle || self.efforts.iter().any(|effort| effort == "none"))
    }

    pub fn think_summary(&self) -> String {
        let efforts: Vec<&str> = self.efforts.iter().map(String::as_str).collect();
        summarize_thinking(
            self.supported,
            self.supports_off(),
            &efforts,
            self.default_effort.as_deref(),
            false,
        )
    }
}

impl RemoteModel {
    pub fn think_summary(&self) -> String {
        match &self.reasoning {
            Some(reasoning) => reasoning.think_summary(),
            None => "unknown".to_owned(),
        }
    }
}

fn price_is_zero(price: Option<&Value>) -> bool {
    match price {
        Some(Value::Number(number)) => number.as_f64() == Some(0.0),
        Some(Value::Object(map)) => map.get("price").and_then(Value::as_f64) == Some(0.0),
        _ => false,
    }
}

fn parse_remote_reasoning(item: &Value) -> Option<RemoteReasoning> {
    let reasoning = item.pointer("/capabilities/reasoning")?;
    let supported = reasoning
        .get("supported")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let toggle = reasoning
        .get("toggle")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let efforts = reasoning
        .get("effort")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .filter(|level| {
                    matches!(
                        *level,
                        "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
                    )
                })
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let default_effort = reasoning
        .get("default")
        .filter(|default| default.get("type").and_then(Value::as_str) == Some("effort"))
        .and_then(|default| default.get("value"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    Some(RemoteReasoning {
        supported,
        toggle,
        efforts,
        default_effort,
    })
}

/// Parse an OpenAI/OpenCode style model list.
pub fn parse_remote_models(value: &Value) -> Vec<RemoteModel> {
    let Some(items) = value.get("data").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut models = Vec::new();
    for item in items {
        let Some(id) = item.get("id").and_then(Value::as_str) else {
            continue;
        };
        if id.is_empty() || id.len() > 200 {
            continue;
        }
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(id)
            .to_owned();
        let kind = item.get("type").and_then(Value::as_str).map(str::to_owned);
        let context = item
            .get("limit")
            .and_then(|limit| limit.get("context"))
            .and_then(Value::as_u64);
        let api_families = item
            .get("api")
            .and_then(Value::as_object)
            .map(|map| map.keys().cloned().collect())
            .unwrap_or_default();
        let mut notes = Vec::new();
        if let Some(go) = item.get("go") {
            if go.get("zdr").and_then(Value::as_bool) == Some(true) {
                notes.push("zero retention".to_owned());
            }
            if go.get("training").and_then(Value::as_bool) == Some(true) {
                notes.push("trains on requests".to_owned());
            }
        }
        let text_cost = item.pointer("/cost/text");
        let free = text_cost.is_some_and(|cost| {
            price_is_zero(cost.get("input")) && price_is_zero(cost.get("output"))
        });
        let tools = item
            .pointer("/capabilities/tools/supported")
            .and_then(Value::as_bool);
        models.push(RemoteModel {
            id: id.to_owned(),
            name,
            kind,
            context,
            api_families,
            note: if notes.is_empty() {
                None
            } else {
                Some(notes.join(" · "))
            },
            reasoning: parse_remote_reasoning(item),
            free,
            tools,
        });
    }
    models
}

/// Format a token count compactly, e.g. `1M`, `128K`.
pub fn format_context(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        let whole = tokens / 1_000_000;
        let frac = (tokens % 1_000_000) / 100_000;
        if frac == 0 {
            format!("{whole}M")
        } else {
            format!("{whole}.{frac}M")
        }
    } else if tokens >= 1_000 {
        format!("{}K", tokens / 1_000)
    } else {
        tokens.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bundled_choices_cover_both_providers_and_are_unique_per_group() {
        let choices = bundled_choices();
        assert!(choices
            .iter()
            .any(|c| c.provider == ProviderKind::DeepSeek && c.id == "deepseek-flash"));
        assert!(choices
            .iter()
            .any(|c| c.provider == ProviderKind::OpenCode && c.plan == OpenCodePlan::Go));
        assert!(choices
            .iter()
            .any(|c| c.provider == ProviderKind::OpenCode && c.plan == OpenCodePlan::Payg));
        assert!(choices
            .iter()
            .any(|c| c.group == "OpenCode Free" && c.id == "deepseek-v4.1-flash-free"));
        let mut seen = std::collections::HashSet::new();
        for choice in &choices {
            assert!(seen.insert((choice.provider, choice.plan, choice.id.clone())));
            assert!(choice.note.starts_with("think "), "note: {}", choice.note);
        }
    }

    #[test]
    fn free_models_expose_expected_thinking_support() {
        assert_eq!(
            preset(
                ProviderKind::OpenCode,
                OpenCodePlan::Payg,
                "deepseek-v4.1-flash-free"
            )
            .unwrap()
            .reasoning
            .think_summary(),
            "auto/off/low/high/max"
        );
        assert_eq!(
            preset(ProviderKind::OpenCode, OpenCodePlan::Payg, "big-pickle")
                .unwrap()
                .reasoning
                .think_summary(),
            "auto (fixed on)"
        );
        assert_eq!(
            preset(
                ProviderKind::OpenCode,
                OpenCodePlan::Payg,
                "nemotron-3.5-super-vl-free"
            )
            .unwrap()
            .reasoning
            .think_summary(),
            "auto/off/minimal/low/medium/high/xhigh"
        );
        assert_eq!(
            preset(ProviderKind::OpenCode, OpenCodePlan::Payg, "hy4-flash-free")
                .unwrap()
                .reasoning
                .think_summary(),
            "auto/off/high"
        );
        assert_eq!(
            preset(
                ProviderKind::OpenCode,
                OpenCodePlan::Payg,
                "subq-savant-1.4-free"
            )
            .unwrap()
            .context,
            4_194_304
        );
        assert!(is_free_model("flint-v1.1-free"));
        assert!(!is_free_model("glm-5.3"));
        assert_eq!(
            preset(
                ProviderKind::OpenCode,
                OpenCodePlan::Payg,
                "muse-ember-1.1-free"
            )
            .unwrap()
            .reasoning
            .think_details(),
            "auto/minimal/low/medium/high/xhigh/max"
        );
    }

    #[test]
    fn bundled_context_windows_match_catalogue_snapshot() {
        assert_eq!(
            context_window(ProviderKind::OpenCode, OpenCodePlan::Payg, "qwen3.8-max"),
            Some(262_144)
        );
        assert_eq!(
            context_window(ProviderKind::OpenCode, OpenCodePlan::Payg, "minimax-m3"),
            Some(512_000)
        );
        assert_eq!(
            context_window(ProviderKind::DeepSeek, OpenCodePlan::Go, "deepseek-flash"),
            Some(1_000_000)
        );
        assert_eq!(
            context_window(
                ProviderKind::OpenCode,
                OpenCodePlan::Go,
                "deepseek-v4.1-flash-free"
            ),
            None,
            "free models live on the pay-as-you-go catalogue"
        );
    }

    #[test]
    fn parses_opencode_style_models() {
        let value = json!({
            "object": "list",
            "data": [
                {"id": "glm-5.3", "name": "GLM-5.3", "type": "chat", "limit": {"context": 1_000_000}, "api": {"chat-completions": {}}, "go": {"zdr": true, "training": false}, "capabilities": {"tools": {"supported": true}, "reasoning": {"supported": true, "effort": ["low", "high", "max"]}}, "cost": {"text": {"input": {"price": 1.4}, "output": {"price": 4.4}}}},
                {"id": "deepseek-v4.1-flash-free", "name": "DeepSeek Free", "type": "chat", "limit": {"context": 200_000}, "api": {"chat-completions": {}}, "capabilities": {"tools": {"supported": true}, "reasoning": {"supported": true, "toggle": true, "effort": ["low", "high", "max"]}}, "cost": {"text": {"input": {"price": 0}, "output": {"price": 0}}}},
                {"id": "jev-1.14", "type": "decision"},
                {"bad": true}
            ]
        });
        let models = parse_remote_models(&value);
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].context, Some(1_000_000));
        assert_eq!(models[0].api_families, vec!["chat-completions"]);
        assert_eq!(models[0].note.as_deref(), Some("zero retention"));
        assert!(!models[0].free);
        assert_eq!(models[0].tools, Some(true));
        assert_eq!(models[0].think_summary(), "auto/low/high/max");
        assert!(models[1].free);
        assert_eq!(models[1].think_summary(), "auto/off/low/high/max");
        assert_eq!(models[2].kind.as_deref(), Some("decision"));
        assert_eq!(models[2].think_summary(), "unknown");
    }

    #[test]
    fn formats_context() {
        assert_eq!(format_context(1_000_000), "1M");
        assert_eq!(format_context(1_048_576), "1M");
        assert_eq!(format_context(131_072), "131K");
        assert_eq!(format_context(512), "512");
    }
}
