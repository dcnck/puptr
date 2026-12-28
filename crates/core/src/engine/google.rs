//! Движок Google — неофициальный бесплатный эндпоинт `translate_a/single`.
//!
//! Он не требует ключа и возвращает вложенный JSON вида
//! `[[["Привет","hello",null,null,10]],null,"en",…]`. Разбор этого формата
//! вынесен в отдельную функцию [`parse_response`], чтобы её можно было
//! протестировать без сети.

use async_trait::async_trait;
use serde_json::Value;

use crate::engine::{Engine, Request, redact_http};
use crate::error::{CoreError, Result};

const ENDPOINT: &str = "https://translate.googleapis.com/translate_a/single";
const MAX_ENCODED_LEN: usize = 4_500;
const MAX_CHUNKS: usize = 24;
const CHUNK_CONCURRENCY: usize = 3;

/// Движок Google.
pub struct Google {
    client: reqwest::Client,
    endpoint: String,
}

impl Google {
    pub fn new(client: reqwest::Client) -> Self {
        Self {
            client,
            endpoint: ENDPOINT.into(),
        }
    }

    #[cfg(test)]
    fn with_endpoint(client: reqwest::Client, endpoint: impl Into<String>) -> Self {
        Self {
            client,
            endpoint: endpoint.into(),
        }
    }

    async fn translate_chunk(&self, from: &str, to: &str, text: &str) -> Result<String> {
        let value: Value = self
            .client
            .get(&self.endpoint)
            .query(&[
                ("client", "gtx"),
                ("sl", from),
                ("tl", to),
                ("dt", "t"),
                ("q", text),
            ])
            .send()
            .await
            .map_err(redact_http)?
            .error_for_status()
            .map_err(redact_http)?
            .json()
            .await
            .map_err(redact_http)?;

        parse_response(&value)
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
impl Engine for Google {
    fn id(&self) -> &'static str {
        "google"
    }

    async fn translate(&self, req: &Request) -> Result<String> {
        let from = req.from.code();
        let to = req.to.code();
        let chunks = crate::engine::split_for_url_budget(&req.text, MAX_ENCODED_LEN);
        if chunks.len() > MAX_CHUNKS {
            return Err(CoreError::Engine(
                "google",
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
            return Err(CoreError::Engine("google", "пустой перевод".into()));
        }
        Ok(out)
    }
}

/// Собрать перевод из ответа Google.
///
/// Ответ — массив, где `[0]` это список сегментов, а `[i][0]` — очередной
/// кусок перевода. Склеиваем их в одну строку.
fn parse_response(value: &Value) -> Result<String> {
    let segments = value
        .get(0)
        .and_then(Value::as_array)
        .ok_or_else(|| CoreError::Engine("google", "неожиданный формат ответа".into()))?;

    let mut out = String::new();
    for segment in segments {
        if let Some(part) = segment.get(0).and_then(Value::as_str) {
            out.push_str(part);
        }
    }

    // trim допустим для проверки пустоты, но не для результата: отступы
    // и крайние переносы могут быть частью выделенного списка.
    if out.trim().is_empty() {
        return Err(CoreError::Engine("google", "пустой перевод".into()));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multi_segment_response() {
        let json = r#"[[["Привет, "],["мир",null,null,null,10]],null,"en"]"#;
        let value: Value = serde_json::from_str(json).unwrap();
        assert_eq!(parse_response(&value).unwrap(), "Привет, мир");
    }

    #[test]
    fn rejects_malformed_response() {
        let value: Value = serde_json::json!({"unexpected": true});
        assert!(parse_response(&value).is_err());
    }

    #[test]
    fn keeps_layout_across_segments_and_at_edges() {
        let value =
            serde_json::json!([[["  Paragraph\r\n\r\n"], ["* First\n"], ["\t* Second\n  "]]]);
        assert_eq!(
            parse_response(&value).unwrap(),
            "  Paragraph\r\n\r\n* First\n\t* Second\n  "
        );
        assert!(parse_response(&serde_json::json!([[[" \r\n\t"]]])).is_err());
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
                        req_line.len() < 5_500,
                        "GET line too long: {}",
                        req_line.len()
                    );
                    let resp = if fail_on == Some(idx) {
                        "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_string()
                    } else {
                        let body = format!(r#"[[["g-{idx}"]],null,"ru"]"#);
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
        let engine_ok = Google::with_endpoint(crate::engine::http_client(), base_ok);
        let req = Request::new(
            long_text.clone(),
            crate::lang::Lang::auto(),
            crate::lang::Lang::new("en"),
        );
        let out = engine_ok.translate(&req).await.unwrap();
        assert!(out.contains("g-1"));
        assert!(out.contains("g-2"));
        h_ok.abort();

        let (base_err, h_err) = spawn_stub(Some(2)).await;
        let engine_err = Google::with_endpoint(crate::engine::http_client(), base_err);
        assert!(engine_err.translate(&req).await.is_err());
        h_err.abort();
    }
}
