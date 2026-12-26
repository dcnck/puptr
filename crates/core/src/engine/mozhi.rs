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
const MAX_ENCODED_LEN: usize = 3_000;
const MAX_CHUNKS: usize = 40;
const CHUNK_CONCURRENCY: usize = 3;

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

impl Mozhi {
    async fn translate_chunk(&self, from: &str, to: &str, text: &str) -> Result<String> {
        let url = format!("{}/api/translate", self.base);
        let response: MozhiResponse = self
            .client
            .get(url)
            .query(&[
                ("engine", "yandex"),
                ("from", from),
                ("to", to),
                ("text", text),
            ])
            .send()
            .await
            .map_err(redact_http)?
            .error_for_status()
            .map_err(redact_http)?
            .json()
            .await
            .map_err(redact_http)?;

        let translated = response.translated_text;
        if translated.trim().is_empty() {
            return Err(CoreError::Engine("mozhi", "пустой ответ".into()));
        }
        Ok(translated)
    }

    async fn translate_part(&self, from: &str, to: &str, part: &str) -> Result<String> {
        if part.trim().is_empty() {
            Ok(part.to_string())
        } else {
            self.translate_chunk(from, to, part).await
        }
    }
}

#[async_trait]
impl Engine for Mozhi {
    fn id(&self) -> &'static str {
        "mozhi"
    }

    async fn translate(&self, req: &Request) -> Result<String> {
        let from = req.from.code();
        let to = req.to.code();
        let chunks = crate::engine::split_for_url_budget(&req.text, MAX_ENCODED_LEN);
        if chunks.len() > MAX_CHUNKS {
            return Err(CoreError::Engine(
                "mozhi",
                "текст слишком длинный для бесплатного движка".into(),
            ));
        }
        if chunks.len() == 1 && chunks[0].1.is_empty() {
            return self.translate_chunk(from, to, chunks[0].0).await;
        }

        let mut out = String::with_capacity(req.text.len());
        for batch in chunks.chunks(CHUNK_CONCURRENCY) {
            let results: Vec<(String, &str)> = match batch {
                [(pa, sa)] => vec![(self.translate_part(from, to, pa).await?, *sa)],
                [(pa, sa), (pb, sb)] => {
                    let (ra, rb) = tokio::try_join!(
                        self.translate_part(from, to, pa),
                        self.translate_part(from, to, pb)
                    )?;
                    vec![(ra, *sa), (rb, *sb)]
                }
                [(pa, sa), (pb, sb), (pc, sc)] => {
                    let (ra, rb, rc) = tokio::try_join!(
                        self.translate_part(from, to, pa),
                        self.translate_part(from, to, pb),
                        self.translate_part(from, to, pc)
                    )?;
                    vec![(ra, *sa), (rb, *sb), (rc, *sc)]
                }
                _ => unreachable!(),
            };
            for (translated, sep) in results {
                out.push_str(&translated);
                out.push_str(sep);
            }
        }
        if out.trim().is_empty() {
            return Err(CoreError::Engine("mozhi", "пустой ответ".into()));
        }
        Ok(out)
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

    #[tokio::test]
    async fn translates_long_cyrillic_text_in_chunks_and_fails_atomically() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        async fn spawn_stub(fail_on: Option<usize>) -> (String, tokio::task::JoinHandle<usize>) {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let handle = tokio::spawn(async move {
                let mut count = 0usize;
                loop {
                    let Ok((mut stream, _)) = listener.accept().await else {
                        break;
                    };
                    count += 1;
                    let idx = count;
                    let mut buf = vec![0u8; 32_768];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let req_line = String::from_utf8_lossy(&buf[..n])
                        .lines()
                        .next()
                        .unwrap_or("")
                        .to_string();
                    assert!(
                        req_line.len() < 4_000,
                        "GET line too long: {}",
                        req_line.len()
                    );
                    let resp = if fail_on == Some(idx) {
                        "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                    } else {
                        let body = format!(r#"{{"translated-text":"ok-{idx}"}}"#);
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                    };
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                }
                count
            });
            (format!("http://{addr}"), handle)
        }

        let sentence = "Длинное предложение на русском языке для проверки разбиения. ";
        let long_text = sentence.repeat(90); // > 5,400 chars
        let (base_ok, h_ok) = spawn_stub(None).await;
        let engine_ok = Mozhi::with_base(crate::engine::http_client(), base_ok);
        let req = Request::new(
            long_text.clone(),
            crate::lang::Lang::auto(),
            crate::lang::Lang::new("en"),
        );
        let out = engine_ok.translate(&req).await.unwrap();
        assert!(out.contains("ok-1"));
        assert!(out.contains("ok-2"));
        h_ok.abort();

        let (base_err, h_err) = spawn_stub(Some(2)).await;
        let engine_err = Mozhi::with_base(crate::engine::http_client(), base_err);
        assert!(engine_err.translate(&req).await.is_err());
        h_err.abort();
    }
}
