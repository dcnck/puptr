//! Движки перевода за общим трейтом.
//!
//! Идея: «умный» код (роутинг, гонка, кэш) не должен знать, кто именно
//! переводит — Mozhi, Google, DeepL или нейросеть. Он работает с трейтом
//! [`Engine`]. Новый движок = один новый модуль и одна строка регистрации.
//!
//! Реализованы [`mozhi::Mozhi`], [`google::Google`] и OpenAI-совместимый
//! [`llm::Llm`]. CLI и демон применяют к каждой попытке общий
//! [`TranslationBudget`], чтобы фолбэк не накапливал минуты ожидания.

mod budget;
pub use budget::{
    CONNECT_TIMEOUT, LLM_TIMEOUT, MT_TIMEOUT, TRANSLATION_TIMEOUT, TranslationBudget,
};

pub mod google;
pub mod libretranslate;
pub mod llm;
pub mod mozhi;
pub mod stardict;

use async_trait::async_trait;

use crate::config::Config;
use crate::error::Result;
use crate::lang::Lang;

/// Запрос на перевод.
#[derive(Debug, Clone)]
pub struct Request {
    pub text: String,
    /// Язык-источник; `auto` — определить на стороне движка.
    pub from: Lang,
    pub to: Lang,
}

impl Request {
    pub fn new(text: impl Into<String>, from: Lang, to: Lang) -> Self {
        Self {
            text: text.into(),
            from,
            to,
        }
    }
}

/// Движок перевода. Реализации обязаны быть потокобезопасными
/// (`Send + Sync`), чтобы демон мог вызывать их из нескольких задач.
#[async_trait]
pub trait Engine: Send + Sync {
    /// Короткий идентификатор. Совпадает с именем в конфиге.
    fn id(&self) -> &'static str;

    /// Перевести текст.
    async fn translate(&self, req: &Request) -> Result<String>;
}

/// Набор доступных движков.
#[derive(Default)]
pub struct Registry {
    engines: Vec<Box<dyn Engine>>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Стандартный набор: только бесплатные движки без ключей.
    pub fn with_defaults(client: reqwest::Client) -> Self {
        let mut registry = Self::new();
        registry.register(Box::new(mozhi::Mozhi::new(client.clone())));
        registry.register(Box::new(google::Google::new(client)));
        registry
    }

    /// Набор по конфигу: бесплатные движки плюс нейросеть (`llm`).
    ///
    /// Нейросеть регистрируется всегда — она честно скажет, что нет ключа,
    /// только если её выберут.
    pub fn with_config(client: reqwest::Client, config: &Config) -> Self {
        let mut registry = Self::new();
        registry.register(Box::new(mozhi::Mozhi::new(client.clone())));
        registry.register(Box::new(google::Google::new(client.clone())));
        registry.register(Box::new(libretranslate::LibreTranslate::new(
            client.clone(),
            config.engine.libretranslate.clone(),
        )));
        registry.register(Box::new(stardict::StarDict::new(
            config.engine.stardict.clone(),
        )));
        registry.register(Box::new(llm::Llm::new(client, config.engine.llm.clone())));
        registry
    }

    /// Добавить движок.
    pub fn register(&mut self, engine: Box<dyn Engine>) {
        self.engines.push(engine);
    }

    /// Найти движок по идентификатору.
    pub fn get(&self, id: &str) -> Option<&dyn Engine> {
        self.engines
            .iter()
            .find(|e| e.id() == id)
            .map(|e| e.as_ref())
    }

    /// Идентификаторы всех движков.
    pub fn ids(&self) -> Vec<&'static str> {
        self.engines.iter().map(|e| e.id()).collect()
    }
}

/// Общий HTTP-клиент.
///
/// Важно: он держит **пул соединений** (keep-alive). В демоне один такой
/// клиент живёт всё время, поэтому повторные запросы не платят за TLS-
/// рукопожатие — это и есть та экономия сотни миллисекунд на хоткей.
pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("puptr/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(CONNECT_TIMEOUT)
        // Пул общий, но бюджет каждой попытки отдельно ограничен TranslationBudget.
        .timeout(LLM_TIMEOUT)
        .build()
        .expect("не удалось создать HTTP-клиент")
}

/// Убрать URL из сетевой ошибки.
///
/// У GET-движков текст перевода лежит в query string, а `reqwest::Error`
/// печатает полный URL. Демон пишет ошибку в журнал, поэтому URL нельзя
/// оставлять даже в диагностике.
pub(crate) fn redact_http(err: reqwest::Error) -> crate::error::CoreError {
    crate::error::CoreError::Http(err.without_url())
}

/// Длина строки после percent-кодирования в URL query parameter.
///
/// ASCII-буквы, цифры и `-._~` занимают 1 байт, любой другой байт UTF-8 — 3 (`%XX`).
pub(crate) fn url_encoded_len(s: &str) -> usize {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
                1
            } else {
                3
            }
        })
        .sum()
}

/// Разбить текст на пары `(фрагмент, разделитель)` так, чтобы кодированная длина
/// каждого фрагмента не превышала `max_encoded_len`, а склейка `фрагмент + разделитель`
/// побайтно совпадала с исходным `text`.
pub(crate) fn split_for_url_budget(text: &str, max_encoded_len: usize) -> Vec<(&str, &str)> {
    if text.is_empty() || max_encoded_len == 0 || url_encoded_len(text) <= max_encoded_len {
        return vec![(text, "")];
    }

    let units = split_units_hierarchical(text, max_encoded_len, 0);
    merge_units_to_budget(text, units, max_encoded_len)
}

fn split_units_hierarchical(
    text: &str,
    max_encoded_len: usize,
    level: u8,
) -> Vec<(usize, usize, usize)> {
    if text.is_empty() || url_encoded_len(text) <= max_encoded_len {
        return vec![(0, text.len(), text.len())];
    }
    let raw: Vec<(usize, usize, usize)> = match level {
        0 => split_by_paragraph_breaks(text),
        1 => split_by_line_breaks(text),
        2 => split_by_sentences(text),
        3 => split_by_whitespace(text),
        _ => return split_by_chars(text, max_encoded_len),
    };
    if raw.len() == 1 {
        return split_units_hierarchical(text, max_encoded_len, level + 1);
    }
    let mut out = Vec::new();
    for (start, part_end, end) in raw {
        let part = &text[start..part_end];
        if url_encoded_len(part) <= max_encoded_len {
            out.push((start, part_end, end));
        } else {
            let mut sub: Vec<(usize, usize, usize)> =
                split_units_hierarchical(part, max_encoded_len, level + 1)
                    .into_iter()
                    .map(|(s, pe, e)| (start + s, start + pe, start + e))
                    .collect();
            if let Some(last) = sub.last_mut() {
                // Расширяем только внешний конец `end`, сохраняя внутренний `part_end`
                // (и любые хвостовые пробелы, включая многобайтовый NBSP/CJK space).
                last.2 = end;
            }
            out.extend(sub);
        }
    }
    out
}

fn split_by_paragraph_breaks(text: &str) -> Vec<(usize, usize, usize)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some(first_end) = line_break_end(bytes, i) {
            let mut j = first_end;
            let mut breaks = 1usize;
            while j < bytes.len() {
                let mut ws = j;
                while ws < bytes.len() && matches!(bytes[ws], b' ' | b'\t') {
                    ws += 1;
                }
                if let Some(next_end) = line_break_end(bytes, ws) {
                    breaks += 1;
                    j = next_end;
                } else {
                    break;
                }
            }
            if breaks >= 2 {
                out.push((start, i, j));
                start = j;
                i = j;
                continue;
            }
            i = first_end;
            continue;
        }
        i += 1;
    }
    if start < text.len() {
        out.push((start, text.len(), text.len()));
    }
    out
}

fn line_break_end(bytes: &[u8], i: usize) -> Option<usize> {
    if i >= bytes.len() {
        return None;
    }
    if bytes[i] == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
        Some(i + 2)
    } else if bytes[i] == b'\n' {
        Some(i + 1)
    } else {
        None
    }
}

fn split_by_line_breaks(text: &str) -> Vec<(usize, usize, usize)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some(end) = line_break_end(bytes, i) {
            out.push((start, i, end));
            start = end;
            i = end;
            continue;
        }
        i += 1;
    }
    if start < text.len() {
        out.push((start, text.len(), text.len()));
    }
    out
}

fn split_by_sentences(text: &str) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut chars = text.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        let is_cjk_end = matches!(ch, '。' | '！' | '？');
        if is_cjk_end || matches!(ch, '.' | '!' | '?' | '…') {
            let after_punct = idx + ch.len_utf8();
            let mut ws_end = after_punct;
            while let Some(&(nidx, nch)) = chars.peek() {
                if nch.is_whitespace() {
                    ws_end = nidx + nch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            if (ws_end > after_punct || is_cjk_end) && ws_end < text.len() {
                out.push((start, after_punct, ws_end));
                start = ws_end;
            }
        }
    }
    if start < text.len() {
        out.push((start, text.len(), text.len()));
    }
    out
}

fn split_by_whitespace(text: &str) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut chars = text.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        if ch.is_whitespace() {
            let mut ws_end = idx + ch.len_utf8();
            while let Some(&(nidx, nch)) = chars.peek() {
                if nch.is_whitespace() {
                    ws_end = nidx + nch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            out.push((start, idx, ws_end));
            start = ws_end;
        }
    }
    if start < text.len() {
        out.push((start, text.len(), text.len()));
    }
    out
}

fn split_by_chars(text: &str, max_encoded_len: usize) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut used = 0usize;
    for (idx, ch) in text.char_indices() {
        let len = url_encoded_len(&text[idx..idx + ch.len_utf8()]);
        if used > 0 && used + len > max_encoded_len {
            out.push((start, idx, idx));
            start = idx;
            used = 0;
        }
        used += len;
    }
    if start < text.len() {
        out.push((start, text.len(), text.len()));
    }
    out
}

fn merge_units_to_budget(
    original: &str,
    units: Vec<(usize, usize, usize)>,
    max_encoded_len: usize,
) -> Vec<(&str, &str)> {
    let mut out: Vec<(&str, &str)> = Vec::new();
    let mut cur_start = 0usize;
    let mut cur_part_end = 0usize;
    let mut cur_end = 0usize;
    let mut has_cur = false;

    for (unit_start, unit_part_end, unit_end) in units {
        if !has_cur {
            cur_start = unit_start;
            cur_part_end = unit_part_end;
            cur_end = unit_end;
            has_cur = true;
            continue;
        }
        let candidate = &original[cur_start..unit_part_end];
        if url_encoded_len(candidate) <= max_encoded_len {
            cur_part_end = unit_part_end;
            cur_end = unit_end;
        } else {
            out.push((
                &original[cur_start..cur_part_end],
                &original[cur_part_end..cur_end],
            ));
            cur_start = unit_start;
            cur_part_end = unit_part_end;
            cur_end = unit_end;
        }
    }
    if has_cur {
        out.push((
            &original[cur_start..cur_part_end],
            &original[cur_part_end..cur_end],
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_finds_default_engines() {
        let registry = Registry::with_defaults(http_client());
        assert!(registry.get("mozhi").is_some());
        assert!(registry.get("google").is_some());
        assert!(registry.get("no-such-engine").is_none());
        assert!(registry.ids().contains(&"mozhi"));
    }

    #[test]
    fn registry_with_config_includes_neural_engine() {
        let registry = Registry::with_config(http_client(), &Config::default());
        assert!(
            registry.get("llm").is_some(),
            "движок llm должен быть в наборе"
        );
        assert!(registry.ids().contains(&"llm"));
    }

    #[tokio::test]
    async fn http_errors_do_not_expose_request_url() {
        // Свободный loopback-порт: соединение будет немедленно отклонено.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);

        let error = http_client()
            .get(format!(
                "http://127.0.0.1:{port}/api?text=TOP-SECRET-TRANSLATION"
            ))
            .send()
            .await
            .unwrap_err();
        let redacted = redact_http(error);
        let mut current: Option<&(dyn std::error::Error + 'static)> = Some(&redacted);
        while let Some(error) = current {
            let text = error.to_string();
            assert!(!text.contains("TOP-SECRET"), "{text}");
            current = error.source();
        }
    }

    #[test]
    fn url_budget_splitter_short_text_is_single_chunk() {
        let text = "Привет, мир!";
        assert_eq!(split_for_url_budget(text, 3_000), vec![(text, "")]);
    }

    #[test]
    fn url_budget_splitter_preserves_cyrillic_layout_losslessly() {
        let para = "Это тестовое предложение на русском языке для проверки длинного текста. ";
        let mut text = String::new();
        for p in 0..8 {
            if p > 0 {
                text.push_str("\r\n\r\n");
            }
            text.push_str("  ");
            for _ in 0..9 {
                text.push_str(para);
            }
        }
        assert!(text.chars().count() > 5_000);
        let budget = 3_000;
        let chunks = split_for_url_budget(&text, budget);
        assert!(chunks.len() > 1);
        let mut rebuilt = String::new();
        for (part, sep) in chunks {
            assert!(
                url_encoded_len(part) <= budget,
                "chunk too large: {}",
                url_encoded_len(part)
            );
            rebuilt.push_str(part);
            rebuilt.push_str(sep);
        }
        assert_eq!(rebuilt, text);
    }

    #[test]
    fn url_budget_splitter_handles_overlong_word_and_cjk_sentences() {
        let long_word = "а".repeat(800);
        let chunks = split_for_url_budget(&long_word, 600);
        assert!(chunks.len() >= 8);
        let mut rebuilt = String::new();
        for (part, sep) in chunks {
            assert!(url_encoded_len(part) <= 600);
            rebuilt.push_str(part);
            rebuilt.push_str(sep);
        }
        assert_eq!(rebuilt, long_word);

        let cjk = "今日はいい天気です。 明日も晴れるでしょう。 よろしくお願いします。";
        let cjk_chunks = split_for_url_budget(cjk, 180);
        let mut cjk_rebuilt = String::new();
        for (part, sep) in cjk_chunks {
            assert!(url_encoded_len(part) <= 180);
            cjk_rebuilt.push_str(part);
            cjk_rebuilt.push_str(sep);
        }
        assert_eq!(cjk_rebuilt, cjk);
    }

    #[test]
    fn url_budget_splitter_handles_trailing_multibyte_whitespace_and_preserves_newlines() {
        for ws in ["\u{00A0}", "\u{2003}", "\u{3000}", " "] {
            let line1 = format!("{}{ws}", "word ".repeat(30).trim_end());
            let text = format!("{line1}\nsecond line here");
            let chunks = split_for_url_budget(&text, 60);
            assert!(chunks.len() > 1);
            let mut rebuilt = String::new();
            for (part, sep) in chunks {
                assert!(url_encoded_len(part) <= 60);
                rebuilt.push_str(part);
                rebuilt.push_str(sep);
            }
            assert_eq!(rebuilt, text, "failed for ws={ws:?}");
            assert!(rebuilt.contains(&format!("{ws}\n")));
        }
    }

    #[test]
    fn url_budget_splitter_splits_unspaced_cjk_at_sentence_boundaries() {
        let s1 = "今日はいい天気です。";
        let s2 = "明日も晴れるでしょう。";
        let s3 = "よろしくお願いします。";
        let cjk = format!("{s1}{s2}{s3}");
        let s1_len = url_encoded_len(s1);
        let chunks = split_for_url_budget(&cjk, s1_len + 10);
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[0].0, s1);
        assert_eq!(chunks[1].0, s2);
        assert_eq!(chunks[2].0, s3);
    }
}
