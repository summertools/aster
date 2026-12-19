//! Provider identities, billing plans, and endpoint normalisation.
//!
//! Only two first-class providers are supported:
//!
//! * **DeepSeek** — the official API at `https://api.deepseek.com`
//! * **OpenCode** — the OpenCode Console gateway, either the Go subscription
//!   or pay-as-you-go, through its OpenAI Chat Completions compatible endpoint.
//!
//! Endpoints are validated before use: HTTPS is required, plain HTTP is only
//! accepted for loopback addresses (local proxies and tests), embedded
//! credentials are rejected, and redirects are never followed by the client.

use std::fmt;

use serde::{Deserialize, Serialize};
use url::Url;

use crate::error::{AsterError, Result};

pub const DEEPSEEK_DEFAULT_BASE: &str = "https://api.deepseek.com";
pub const OPENCODE_PAYG_DEFAULT_BASE: &str = "https://opencode.ai/inference/openai/v1";
pub const OPENCODE_GO_DEFAULT_BASE: &str = "https://opencode.ai/inference/go/openai/v1";
pub const OPENCODE_PAYG_MODELS_URL: &str = "https://opencode.ai/inference/v1/models";
pub const OPENCODE_GO_MODELS_URL: &str = "https://opencode.ai/inference/go/v1/models";

/// A first-class model provider.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    DeepSeek,
    #[default]
    OpenCode,
}

impl ProviderKind {
    pub const ALL: [Self; 2] = [Self::OpenCode, Self::DeepSeek];

    pub fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "deepseek" | "ds" => Ok(Self::DeepSeek),
            "opencode" | "oc" => Ok(Self::OpenCode),
            other => Err(AsterError::config(format!(
                "unknown provider '{other}' (expected deepseek or opencode)"
            ))),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DeepSeek => "deepseek",
            Self::OpenCode => "opencode",
        }
    }

    pub const fn env_var(self) -> &'static str {
        match self {
            Self::DeepSeek => "DEEPSEEK_API_KEY",
            Self::OpenCode => "OPENCODE_API_KEY",
        }
    }

    pub const fn default_model(self) -> &'static str {
        match self {
            Self::DeepSeek => "deepseek-flash",
            Self::OpenCode => "glm-5.3",
        }
    }

    pub const fn default_base(self) -> &'static str {
        match self {
            Self::DeepSeek => DEEPSEEK_DEFAULT_BASE,
            Self::OpenCode => OPENCODE_PAYG_DEFAULT_BASE,
        }
    }
}

impl fmt::Display for ProviderKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Which OpenCode Console billing surface to use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OpenCodePlan {
    #[default]
    Go,
    Payg,
}

impl OpenCodePlan {
    pub fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "go" | "opencode-go" | "subscription" => Ok(Self::Go),
            "payg" | "pay-as-you-go" | "pay" | "console" | "credits" => Ok(Self::Payg),
            other => Err(AsterError::config(format!(
                "unknown OpenCode plan '{other}' (expected go or payg)"
            ))),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Go => "go",
            Self::Payg => "payg",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Go => "Go",
            Self::Payg => "Pay-as-you-go",
        }
    }

    pub const fn default_base(self) -> &'static str {
        match self {
            Self::Go => OPENCODE_GO_DEFAULT_BASE,
            Self::Payg => OPENCODE_PAYG_DEFAULT_BASE,
        }
    }

    pub const fn models_url(self) -> &'static str {
        match self {
            Self::Go => OPENCODE_GO_MODELS_URL,
            Self::Payg => OPENCODE_PAYG_MODELS_URL,
        }
    }
}

impl fmt::Display for OpenCodePlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Resolved, validated network endpoints for one request session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub provider: ProviderKind,
    pub plan: OpenCodePlan,
    pub chat_url: String,
    pub models_url: String,
}

impl Endpoint {
    /// Human-readable provider label, e.g. `OpenCode Go` or `DeepSeek`.
    pub const fn provider_label(&self) -> &'static str {
        match (self.provider, self.plan) {
            (ProviderKind::DeepSeek, _) => "DeepSeek",
            (ProviderKind::OpenCode, OpenCodePlan::Go) => "OpenCode Go",
            (ProviderKind::OpenCode, OpenCodePlan::Payg) => "OpenCode Pay-as-you-go",
        }
    }
}

fn trim_base(base: &str) -> &str {
    base.trim().trim_end_matches('/')
}

fn join(base: &str, tail: &str) -> String {
    format!("{}/{}", trim_base(base), tail.trim_start_matches('/'))
}

/// Resolve the Chat Completions URL and model-list URL.
///
/// `base` is the optional user override. An empty string selects the default
/// for the provider and plan.
pub fn resolve_endpoint(
    provider: ProviderKind,
    plan: OpenCodePlan,
    base: &str,
) -> Result<Endpoint> {
    let given = base.trim();
    let (chat_url, models_url) = match provider {
        ProviderKind::DeepSeek => {
            let base = if given.is_empty() {
                DEEPSEEK_DEFAULT_BASE
            } else {
                given
            };
            let base = trim_base(base);
            let chat = if base.ends_with("/chat/completions") {
                base.to_owned()
            } else {
                join(base, "chat/completions")
            };
            let root = base.strip_suffix("/chat/completions").unwrap_or(base);
            let models = join(root, "models");
            (chat, models)
        }
        ProviderKind::OpenCode => {
            let base = if given.is_empty() {
                plan.default_base()
            } else {
                given
            };
            let base = trim_base(base);
            let chat = if base.ends_with("/chat/completions") {
                base.to_owned()
            } else if base.ends_with("/openai/v1") {
                join(base, "chat/completions")
            } else if base.ends_with("/inference/go") || base.ends_with("/inference") {
                join(base, "openai/v1/chat/completions")
            } else {
                join(base, "chat/completions")
            };
            let models = if let Some(root) = base.strip_suffix("/openai/v1/chat/completions") {
                if root == "https://opencode.ai/inference/go"
                    || root == "https://opencode.ai/inference"
                {
                    join(root, "v1/models")
                } else if root.ends_with("/inference/go") || root.ends_with("/inference") {
                    join(root, "v1/models")
                } else {
                    join(root, "models")
                }
            } else if let Some(root) = base.strip_suffix("/openai/v1") {
                if root.ends_with("/inference/go") || root.ends_with("/inference") {
                    join(root, "v1/models")
                } else {
                    join(root, "models")
                }
            } else if base.ends_with("/chat/completions") {
                let root = base.strip_suffix("/chat/completions").unwrap_or(base);
                join(root, "models")
            } else if base.ends_with("/inference/go") || base.ends_with("/inference") {
                join(base, "v1/models")
            } else {
                join(base, "models")
            };
            (chat, models)
        }
    };

    validate_endpoint_url(&chat_url)?;
    validate_endpoint_url(&models_url)?;
    Ok(Endpoint {
        provider,
        plan,
        chat_url,
        models_url,
    })
}

/// Validate an API URL. HTTPS is mandatory except for loopback development
/// endpoints; embedded credentials, queries, and fragments are rejected.
pub fn validate_endpoint_url(raw: &str) -> Result<Url> {
    let url = Url::parse(raw)
        .map_err(|error| AsterError::config(format!("invalid endpoint URL '{raw}': {error}")))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(AsterError::config(
            "endpoint URLs must not contain embedded credentials",
        ));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(AsterError::config(
            "endpoint URLs must not contain a query string or fragment",
        ));
    }
    let host = url
        .host_str()
        .ok_or_else(|| AsterError::config("endpoint URL is missing a host name"))?;
    match url.scheme() {
        "https" => {}
        "http" if is_loopback_host(host) => {}
        "http" => {
            return Err(AsterError::config(format!(
                "refusing to send API keys over plain HTTP to '{host}'; use HTTPS (plain HTTP is only allowed for localhost)"
            )));
        }
        other => {
            return Err(AsterError::config(format!(
                "unsupported URL scheme '{other}' (use https)"
            )));
        }
    }
    Ok(url)
}

fn is_loopback_host(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    matches!(host, "localhost" | "127.0.0.1" | "::1")
        || host
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deepseek_default_endpoints() {
        let ep = resolve_endpoint(ProviderKind::DeepSeek, OpenCodePlan::Go, "").unwrap();
        assert_eq!(ep.chat_url, "https://api.deepseek.com/chat/completions");
        assert_eq!(ep.models_url, "https://api.deepseek.com/models");
    }

    #[test]
    fn deepseek_base_variants() {
        let ep = resolve_endpoint(
            ProviderKind::DeepSeek,
            OpenCodePlan::Go,
            "https://api.deepseek.com/v1/",
        )
        .unwrap();
        assert_eq!(ep.chat_url, "https://api.deepseek.com/v1/chat/completions");
        assert_eq!(ep.models_url, "https://api.deepseek.com/v1/models");
        let ep = resolve_endpoint(
            ProviderKind::DeepSeek,
            OpenCodePlan::Go,
            "https://proxy.example.com/chat/completions",
        )
        .unwrap();
        assert_eq!(ep.chat_url, "https://proxy.example.com/chat/completions");
        assert_eq!(ep.models_url, "https://proxy.example.com/models");
    }

    #[test]
    fn opencode_defaults_by_plan() {
        let go = resolve_endpoint(ProviderKind::OpenCode, OpenCodePlan::Go, "").unwrap();
        assert_eq!(
            go.chat_url,
            "https://opencode.ai/inference/go/openai/v1/chat/completions"
        );
        assert_eq!(go.models_url, "https://opencode.ai/inference/go/v1/models");
        let payg = resolve_endpoint(ProviderKind::OpenCode, OpenCodePlan::Payg, "").unwrap();
        assert_eq!(
            payg.chat_url,
            "https://opencode.ai/inference/openai/v1/chat/completions"
        );
        assert_eq!(payg.models_url, "https://opencode.ai/inference/v1/models");
    }

    #[test]
    fn opencode_accepts_inference_roots_and_full_bases() {
        let root = resolve_endpoint(
            ProviderKind::OpenCode,
            OpenCodePlan::Go,
            "https://opencode.ai/inference/go",
        )
        .unwrap();
        assert_eq!(
            root.chat_url,
            "https://opencode.ai/inference/go/openai/v1/chat/completions"
        );
        assert_eq!(
            root.models_url,
            "https://opencode.ai/inference/go/v1/models"
        );
        let payg_root = resolve_endpoint(
            ProviderKind::OpenCode,
            OpenCodePlan::Payg,
            "https://opencode.ai/inference/",
        )
        .unwrap();
        assert_eq!(
            payg_root.chat_url,
            "https://opencode.ai/inference/openai/v1/chat/completions"
        );
        assert_eq!(
            payg_root.models_url,
            "https://opencode.ai/inference/v1/models"
        );
        let full = resolve_endpoint(
            ProviderKind::OpenCode,
            OpenCodePlan::Go,
            "https://proxy.example/v1",
        )
        .unwrap();
        assert_eq!(full.chat_url, "https://proxy.example/v1/chat/completions");
        assert_eq!(full.models_url, "https://proxy.example/v1/models");
    }

    #[test]
    fn rejects_plain_http_to_remote_hosts() {
        let err = resolve_endpoint(
            ProviderKind::DeepSeek,
            OpenCodePlan::Go,
            "http://api.deepseek.com",
        )
        .unwrap_err();
        assert!(err.to_string().contains("plain HTTP"));
        let ok = resolve_endpoint(
            ProviderKind::DeepSeek,
            OpenCodePlan::Go,
            "http://127.0.0.1:8080/v1",
        )
        .unwrap();
        assert_eq!(ok.chat_url, "http://127.0.0.1:8080/v1/chat/completions");
    }

    #[test]
    fn rejects_embedded_credentials_and_queries() {
        assert!(validate_endpoint_url("https://user:pass@api.example.com").is_err());
        assert!(validate_endpoint_url("https://api.example.com/?key=abc").is_err());
        assert!(validate_endpoint_url("file:///etc/passwd").is_err());
    }
}
