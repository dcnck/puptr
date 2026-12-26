//! Движок локального / self-hosted сервера LibreTranslate (на базе Argos Translate).
//!
//! Предназначен для полностью закрытого контура или корпоративного интранета:
//! переводит на CPU без видеокарты и без выхода в публичный интернет.
//! Протокол: `POST {base_url}/translate` с JSON `{ q, source, target, format }`.

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::json;

use crate::config::LibreTranslateSection;
use crate::engine::{Engine, Request, redact_http};
use crate::error::{CoreError, Result};

pub struct LibreTranslate {
    client: reqwest::Client,
    config: LibreTranslateSection,
    api_key_override: Option<String>,
}

impl LibreTranslate {
    pub fn new(client: reqwest::Client, config: LibreTranslateSection) -> Self {
        Self {
            client,
            config,
            api_key_override: None,
        }
    }

    pub fn with_api_key_override(mut self, key: Option<String>) -> Self {
        self.api_key_override = key;
        self
    }

    fn resolve_optional_key(&self) -> Option<String> {
        if let Some(key) = self
            .api_key_override
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            return Some(key.to_string());
        }
        let name = self.config.api_key_env.trim();
        if name.is_empty() {
            return None;
        }
        std::env::var(name)
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| crate::secrets::get(name))
    }
}

#[derive(Deserialize)]
struct TranslateResponse {
    #[serde(rename = "translatedText")]
    translated_text: String,
}

#[async_trait]
impl Engine for LibreTranslate {
    fn id(&self) -> &'static str {
        "libretranslate"
    }

    async fn translate(&self, req: &Request) -> Result<String> {
        let base_url = self.config.base_url.trim().trim_end_matches('/');
        if base_url.is_empty() {
            return Err(CoreError::Engine(
                "libretranslate",
                "не указан адрес сервера LibreTranslate".into(),
            ));
        }

        let url = format!("{base_url}/translate");
        let mut payload = json!({
            "q": req.text,
            "source": req.from.code(),
            "target": req.to.code(),
            "format": "text",
        });
        if let Some(key) = self.resolve_optional_key() {
            payload["api_key"] = json!(key);
        }

        let response = self
            .client
            .post(&url)
            .json(&payload)
            .send()
            .await
            .map_err(redact_http)?;

        let status = response.status();
        if !status.is_success() {
            return Err(CoreError::Engine("libretranslate", status_message(status)));
        }

        let parsed: TranslateResponse = response.json().await.map_err(redact_http)?;
        if parsed.translated_text.trim().is_empty() {
            return Err(CoreError::Engine(
                "libretranslate",
                "сервер вернул пустой перевод".into(),
            ));
        }
        Ok(parsed.translated_text)
    }
}

/// Безопасное сообщение без чтения тела ответа (не допускаем утечку приватного текста).
fn status_message(status: reqwest::StatusCode) -> String {
    match status.as_u16() {
        400 => format!("LibreTranslate отклонил запрос — проверьте языковую пару (HTTP {status})"),
        401 | 403 => format!("LibreTranslate требует ключ API (HTTP {status})"),
        404 => format!("метод /translate не найден — проверьте адрес сервера (HTTP {status})"),
        429 => format!("превышен лимит запросов LibreTranslate (HTTP {status})"),
        500..=599 => format!("сервер LibreTranslate временно недоступен (HTTP {status})"),
        _ => format!("ошибка ответа LibreTranslate (HTTP {status})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::Lang;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn serve_once(
        status: &'static str,
        body: &'static str,
    ) -> (String, tokio::task::JoinHandle<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = socket.read(&mut buf).await.unwrap();
            let captured = String::from_utf8_lossy(&buf[..n]).to_string();
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            captured
        });
        (format!("http://{addr}"), handle)
    }

    #[tokio::test]
    async fn translates_text_preserving_layout() {
        let (base_url, server) = serve_once("200 OK", r#"{"translatedText":"Привет\nмир"}"#).await;
        let engine = LibreTranslate::new(
            crate::engine::http_client(),
            LibreTranslateSection {
                base_url,
                api_key_env: String::new(),
            },
        );
        let req = Request::new("Hello\nworld", Lang::auto(), Lang::new("ru"));
        let out = engine.translate(&req).await.unwrap();
        assert_eq!(out, "Привет\nмир");

        let raw = server.await.unwrap();
        assert!(raw.starts_with("POST /translate "), "{raw}");
        assert!(raw.contains(r#""target":"ru""#), "{raw}");
    }

    #[tokio::test]
    async fn http_error_never_leaks_response_body() {
        let (base_url, _server) =
            serve_once("403 Forbidden", r#"{"error":"PRIVATE-SECRET-TEXT"}"#).await;
        let engine = LibreTranslate::new(
            crate::engine::http_client(),
            LibreTranslateSection {
                base_url,
                api_key_env: String::new(),
            },
        );
        let err = engine
            .translate(&Request::new("hi", Lang::auto(), Lang::new("ru")))
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("403"), "{err}");
        assert!(!err.contains("PRIVATE-SECRET-TEXT"), "{err}");
    }
}
