//! Одно выбранное подключение. Нет поиска ключа в окружении или смены адресата.
mod wire;
pub use wire::{Answer, Wire};

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    OpenaiResponses,
    OpenaiChat,
    Anthropic,
    Gemini,
    Hermes,
    Gateway,
    Ollama,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub provider: Provider,
    pub model: String,
    pub key_file: Option<PathBuf>,
    pub base: Option<String>,
    pub protocol: Option<Wire>,
    pub recipients: Vec<String>,
    pub isolated: bool,
    #[serde(default)]
    pub offline: bool,
    pub timeout_ms: u64,
}

pub struct Endpoint {
    pub url: String,
    pub wire: Wire,
    direct: bool,
}

fn label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-.:/".contains(&c))
        && !s.contains("..")
        && !s.contains("//")
}

fn custom(base: &str) -> Option<bool> {
    let uri = base.parse::<ureq::http::Uri>().ok()?;
    let host = uri.host()?;
    let local = matches!(host, "127.0.0.1" | "[::1]");
    let scheme = uri.scheme_str()?;
    let secure = scheme == "https" || local && scheme == "http";
    let address = uri.authority()?.as_str();
    if !secure
        || address.contains('@')
        || uri.query().is_some()
        || base.ends_with('/')
        || !base.starts_with(&format!("{scheme}://{address}"))
        || base.len() > 256
        || base.contains(['#', '\\', '%'])
        || uri.path().split('/').any(|s| !s.is_empty() && !label(s))
        || uri.path().contains("//")
        || uri.path().split('/').any(|s| s == ".")
    {
        return None;
    }
    Some(local)
}

impl Route {
    pub fn endpoint(&self) -> Option<Endpoint> {
        use Provider::*;
        if !self.isolated
            || !label(&self.model)
            || !(100..=15000).contains(&self.timeout_ms)
            || self.key_file.as_ref().is_some_and(|p| !p.is_absolute())
            || self.recipients.is_empty()
            || self.recipients.iter().any(|r| {
                !label(r)
                    || matches!(
                        r.to_ascii_lowercase().as_str(),
                        "unknown" | "default" | "none"
                    )
            })
        {
            return None;
        }
        let provider = self.provider;
        if provider != Gateway && self.protocol.is_some() {
            return None;
        }
        let (base, wire, name) = match provider {
            OpenaiResponses => ("https://api.openai.com", Wire::Responses, "OpenAI"),
            OpenaiChat => ("https://api.openai.com", Wire::Chat, "OpenAI"),
            Anthropic => ("https://api.anthropic.com", Wire::Anthropic, "Anthropic"),
            Gemini => (
                "https://generativelanguage.googleapis.com",
                Wire::Gemini,
                "Google",
            ),
            Hermes => (self.base.as_deref()?, Wire::Chat, "Hermes"),
            Gateway => (self.base.as_deref()?, self.protocol?, "Gateway"),
            Ollama => (self.base.as_deref()?, Wire::Ollama, "Ollama"),
        };
        if self.recipients[0] != name || wire == Wire::Gemini && self.model.contains('/') {
            return None;
        }
        let direct = !matches!(provider, Hermes | Gateway | Ollama);
        let mut url = base.to_string();
        if direct {
            if self.base.is_some() || self.offline || self.key_file.is_none() {
                return None;
            }
        } else {
            let local = custom(base)?;
            if (provider != Ollama || !self.offline)
                && !self
                    .recipients
                    .iter()
                    .skip(1)
                    .any(|r| !r.eq_ignore_ascii_case(name))
            {
                return None;
            }
            if self.offline
                && (!local
                    || provider != Ollama
                    || self.recipients.len() != 1
                    || self.model.to_ascii_lowercase().contains("cloud"))
            {
                return None;
            }
            if self.key_file.is_none() && (!local || provider == Hermes) {
                return None;
            }
            if provider == Hermes {
                if base.parse::<ureq::http::Uri>().ok()?.path() != "/" {
                    return None;
                }
                url.push_str("/p/legalflow");
            }
        }
        url.push_str(&wire.suffix(&self.model));
        Some(Endpoint { url, wire, direct })
    }

    /// До вызова возвращённой функции передачи в сеть нет.
    pub fn prepare(&self, text: &str) -> Option<impl FnOnce() -> Option<Answer> + use<>> {
        let route = self.endpoint()?;
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_millis(self.timeout_ms)))
            .build()
            .into();
        let mut post = agent
            .post(route.url.as_str())
            .header("Content-Type", "application/json");
        if let Some(path) = &self.key_file {
            let meta = path.symlink_metadata().ok()?;
            if !meta.is_file() || meta.len() > 8192 {
                return None;
            }
            let secret = std::fs::read_to_string(path).ok()?;
            let key = secret.trim();
            if key.is_empty() || !key.bytes().all(|c| c.is_ascii_graphic()) {
                return None;
            }
            post = match route.wire {
                Wire::Anthropic => post.header("x-api-key", key),
                Wire::Gemini => post.header("x-goog-api-key", key),
                _ => post.header("Authorization", format!("Bearer {key}")),
            };
        }
        if route.wire == Wire::Anthropic {
            post = post.header("anthropic-version", "2023-06-01");
        }
        let mut body = route.wire.request(&self.model, text, route.direct);
        if self.provider == Provider::Hermes {
            body["tools"] = serde_json::json!([]);
            body["tool_choice"] = serde_json::json!("none");
        }
        Some(move || {
            let mut response = post.send(body.to_string().as_bytes()).ok()?;
            if !response.status().is_success() {
                return None;
            }
            let bytes = response
                .body_mut()
                .with_config()
                .limit(256 * 1024)
                .read_to_vec()
                .ok()?;
            Some(route.wire.answer(&serde_json::from_slice(&bytes).ok()?))
        })
    }
}
