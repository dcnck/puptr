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

/// Движок Google.
pub struct Google {
    client: reqwest::Client,
}

impl Google {
    pub fn new(client: reqwest::Client) -> Self {
        Self { client }
    }
}

#[async_trait]
impl Engine for Google {
    fn id(&self) -> &'static str {
        "google"
    }

    async fn translate(&self, req: &Request) -> Result<String> {
        let value: Value = self
            .client
            .get(ENDPOINT)
            .query(&[
                ("client", "gtx"),
                ("sl", req.from.code()),
                ("tl", req.to.code()),
                ("dt", "t"),
                ("q", req.text.as_str()),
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
}
