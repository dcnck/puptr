//! Движок Mozhi — агрегатор переводчиков с публичным API без ключа.
//!
//! Мы обращаемся к его эндпоинту `/api/translate`, указав нижележащий
//! движок (`yandex`). Это тот же бесплатный путь, что использовался в
//! старой bash-версии через `curl`, только теперь на Rust и с общим
//! HTTP-клиентом.

use async_trait::async_trait;
use serde::Deserialize;

use crate::engine::{Engine, Request, redact_http};
use crate::error::{CoreError, Result};

const DEFAULT_BASE: &str = "https://mozhi.aryak.me";

/// Движок Mozhi.
pub struct Mozhi {
    client: reqwest::Client,
    base: String,
}

impl Mozhi {
    pub fn new(client: reqwest::Client) -> Self {
        Self {
            client,
            base: DEFAULT_BASE.into(),
        }
    }

    /// Свой адрес сервера (например, для самохостинга).
    pub fn with_base(client: reqwest::Client, base: impl Into<String>) -> Self {
        Self {
            client,
            base: base.into(),
        }
    }
}

/// Ответ Mozhi: `{"translated-text": "…"}`.
#[derive(Debug, Deserialize)]
struct MozhiResponse {
    #[serde(rename = "translated-text")]
    translated_text: String,
}

#[async_trait]
impl Engine for Mozhi {
    fn id(&self) -> &'static str {
        "mozhi"
    }

    async fn translate(&self, req: &Request) -> Result<String> {
        let url = format!("{}/api/translate", self.base);
        let response: MozhiResponse = self
            .client
            .get(url)
            .query(&[
                ("engine", "yandex"),
                ("from", req.from.code()),
                ("to", req.to.code()),
                ("text", req.text.as_str()),
            ])
            .send()
            .await
            .map_err(redact_http)?
            .error_for_status()
            .map_err(redact_http)?
            .json()
            .await
            .map_err(redact_http)?;

        let text = response.translated_text;
        if text.trim().is_empty() {
            return Err(CoreError::Engine("mozhi", "пустой ответ".into()));
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_api_response_shape() {
        let json = r#"{"translated-text": "Привет, мир"}"#;
        let parsed: MozhiResponse = serde_json::from_str(json).unwrap();
        assert_eq!(parsed.translated_text, "Привет, мир");
    }

    #[test]
    fn deserialization_keeps_indentation_and_line_endings() {
        let text = "  Paragraph\r\n\r\n* First\n\t* Second\n  ";
        let parsed: MozhiResponse =
            serde_json::from_value(serde_json::json!({"translated-text": text})).unwrap();
        assert_eq!(parsed.translated_text, text);
    }
}
