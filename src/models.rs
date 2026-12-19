//! Bundled model presets and remote model-catalogue parsing.
//!
//! Catalogues change over time. The bundled list is a curated snapshot of
//! coding models that speak the OpenAI Chat Completions protocol natively at
//! both providers; any other model id can still be used with `/model <id>` or
//! `aster config set model <id>`, and `aster models --refresh` lists the live
//! catalogue from the provider.

use serde_json::Value;

use crate::provider::{OpenCodePlan, ProviderKind};

/// One bundled model preset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub note: &'static str,
    /// Context window in tokens (DeepSeek V4.1 / V4 Pro and current OpenCode
    /// coding models are 1M).
    pub context: u32,
}

pub const DEEPSEEK_MODELS: &[Preset] = &[
    Preset {
        id: "deepseek-flash",
        name: "DeepSeek Flash",
        note: "fast everyday coding · thinking · low cost · 1M context",
        context: 1_000_000,
    },
    Preset {
        id: "deepseek-v4-pro",
        name: "DeepSeek V4 Pro",
        note: "deeper reasoning · stronger agent · higher cost · 1M context",
        context: 1_000_000,
    },
];

pub const OPENCODE_GO_MODELS: &[Preset] = &[
    Preset {
        id: "glm-5.3",
        name: "GLM-5.3",
        note: "balanced flagship · 1M context · generous Go allowance",
        context: 1_000_000,
    },
    Preset {
        id: "deepseek-v4.1-flash",
        name: "DeepSeek V4.1 Flash",
        note: "fast and economical · 1M context",
        context: 1_000_000,
    },
    Preset {
        id: "kimi-k3.1-pro",
        name: "Kimi K3.1 Pro",
        note: "strong long-horizon agent model",
        context: 1_000_000,
    },
    Preset {
        id: "glm-5.3-flash",
        name: "GLM-5.3 Flash",
        note: "lighter, faster GLM",
        context: 1_000_000,
    },
    Preset {
        id: "deepseek-v4.1-flash-fast",
        name: "DeepSeek V4.1 Flash Fast",
        note: "faster Flash tier",
        context: 1_000_000,
    },
    Preset {
        id: "deepseek-v4-pro",
        name: "DeepSeek V4 Pro",
        note: "deeper reasoning",
        context: 1_000_000,
    },
    Preset {
        id: "kimi-k3",
        name: "Kimi K3",
        note: "previous Kimi flagship",
        context: 1_000_000,
    },
    Preset {
        id: "minimax-m3.1-flash",
        name: "MiniMax M3.1 Flash",
        note: "fast general-purpose agent model",
        context: 1_000_000,
    },
    Preset {
        id: "step-5",
        name: "Step 5",
        note: "1M context · high throughput",
        context: 1_000_000,
    },
    Preset {
        id: "glm-5.4",
        name: "GLM-5.4",
        note: "newer GLM release",
        context: 1_000_000,
    },
    Preset {
        id: "minimax-m4",
        name: "MiniMax M4",
        note: "MiniMax flagship",
        context: 1_000_000,
    },
    Preset {
        id: "mimo-v2.6-pro",
        name: "MiMo-V2.6-Pro",
        note: "capable mid-size model",
        context: 1_000_000,
    },
];

pub const OPENCODE_PAYG_MODELS: &[Preset] = &[
    Preset {
        id: "glm-5.3",
        name: "GLM-5.3",
        note: "balanced flagship · 1M context",
        context: 1_000_000,
    },
    Preset {
        id: "deepseek-v4.1-flash",
        name: "DeepSeek V4.1 Flash",
        note: "fast and economical · 1M context",
        context: 1_000_000,
    },
    Preset {
        id: "deepseek-v4-pro",
        name: "DeepSeek V4 Pro",
        note: "deeper reasoning",
        context: 1_000_000,
    },
    Preset {
        id: "kimi-k3",
        name: "Kimi K3",
        note: "long context coding model",
        context: 1_000_000,
    },
    Preset {
        id: "kimi-k3.1-pro",
        name: "Kimi K3.1 Pro",
        note: "strong long-horizon agent model",
        context: 1_000_000,
    },
    Preset {
        id: "glm-5.3-flash",
        name: "GLM-5.3 Flash",
        note: "lighter, faster GLM",
        context: 1_000_000,
    },
    Preset {
        id: "qwen3.8-max",
        name: "Qwen3.8 Max",
        note: "Qwen flagship",
        context: 1_000_000,
    },
    Preset {
        id: "minimax-m3",
        name: "MiniMax-M3",
        note: "general-purpose agent model",
        context: 1_000_000,
    },
    Preset {
        id: "mistral-large-4",
        name: "Mistral Large 4",
        note: "Mistral flagship",
        context: 1_000_000,
    },
    Preset {
        id: "deepseek-v4.1-flash-fast",
        name: "DeepSeek V4.1 Flash Fast",
        note: "faster Flash tier",
        context: 1_000_000,
    },
];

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

/// All bundled choices in picker order.
pub fn bundled_choices() -> Vec<ModelChoice> {
    let mut choices = Vec::new();
    for preset in DEEPSEEK_MODELS {
        choices.push(ModelChoice {
            provider: ProviderKind::DeepSeek,
            plan: OpenCodePlan::Go,
            id: preset.id.to_owned(),
            name: preset.name.to_owned(),
            note: preset.note.to_owned(),
            group: "DeepSeek API",
        });
    }
    for preset in OPENCODE_GO_MODELS {
        choices.push(ModelChoice {
            provider: ProviderKind::OpenCode,
            plan: OpenCodePlan::Go,
            id: preset.id.to_owned(),
            name: preset.name.to_owned(),
            note: preset.note.to_owned(),
            group: "OpenCode Go",
        });
    }
    for preset in OPENCODE_PAYG_MODELS {
        choices.push(ModelChoice {
            provider: ProviderKind::OpenCode,
            plan: OpenCodePlan::Payg,
            id: preset.id.to_owned(),
            name: preset.name.to_owned(),
            note: preset.note.to_owned(),
            group: "OpenCode Pay-as-you-go",
        });
    }
    choices
}

/// Known context window for a bundled model id.
pub fn context_window(provider: ProviderKind, plan: OpenCodePlan, id: &str) -> Option<u32> {
    let list = match provider {
        ProviderKind::DeepSeek => DEEPSEEK_MODELS,
        ProviderKind::OpenCode => match plan {
            OpenCodePlan::Go => OPENCODE_GO_MODELS,
            OpenCodePlan::Payg => OPENCODE_PAYG_MODELS,
        },
    };
    list.iter()
        .find(|preset| preset.id == id)
        .map(|preset| preset.context)
}

/// Display name for a model id, falling back to the id itself.
pub fn display_name(provider: ProviderKind, plan: OpenCodePlan, id: &str) -> String {
    let list = match provider {
        ProviderKind::DeepSeek => DEEPSEEK_MODELS,
        ProviderKind::OpenCode => match plan {
            OpenCodePlan::Go => OPENCODE_GO_MODELS,
            OpenCodePlan::Payg => OPENCODE_PAYG_MODELS,
        },
    };
    list.iter()
        .find(|preset| preset.id == id)
        .map_or_else(|| id.to_owned(), |preset| preset.name.to_owned())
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
}

/// Parse an OpenAI-style model list from either provider.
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
        let mut seen = std::collections::HashSet::new();
        for choice in &choices {
            assert!(seen.insert((choice.provider, choice.plan, choice.id.clone())));
        }
    }

    #[test]
    fn parses_opencode_style_models() {
        let value = json!({
            "object": "list",
            "data": [
                {"id": "glm-5.3", "name": "GLM-5.3", "type": "chat", "limit": {"context": 1_000_000}, "api": {"chat-completions": {}}, "go": {"zdr": true, "training": false}},
                {"id": "jev-1.14", "type": "decision"},
                {"bad": true}
            ]
        });
        let models = parse_remote_models(&value);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].context, Some(1_000_000));
        assert_eq!(models[0].api_families, vec!["chat-completions"]);
        assert_eq!(models[0].note.as_deref(), Some("zero retention"));
        assert_eq!(models[1].kind.as_deref(), Some("decision"));
    }

    #[test]
    fn formats_context() {
        assert_eq!(format_context(1_000_000), "1M");
        assert_eq!(format_context(1_048_576), "1M");
        assert_eq!(format_context(131_072), "131K");
        assert_eq!(format_context(512), "512");
    }
}
