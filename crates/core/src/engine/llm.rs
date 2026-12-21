//! Нейросетевой перевод по **OpenAI-совместимому** API.
//!
//! Один движок закрывает и облако, и локальные модели: у OpenAI, Ollama,
//! LM Studio, vLLM и прочих один и тот же протокол `/chat/completions`.
//! Отличается только `base_url`.
//!
//! Ключ API берём из **переменной окружения** (её имя настраивается),
//! а не из файла конфига — так секрет не попадает в git и бэкапы.
//!
//! Стиль и подача перевода задаются системной инструкцией (`prompt`) —
//! это то самое «преднастроить подачу и стиль» из требований.

use std::sync::Mutex;

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::chatgpt::Tokens;
use crate::config::{AuthMethod, LlmConnection, LlmSection, Wire};
use crate::credentials::resolve_key;
use crate::engine::{Engine, Request, redact_http};
use crate::error::{CoreError, Result};

/// Движок нейросетевого перевода.
pub struct Llm {
    client: reqwest::Client,
    config: LlmSection,
    /// Кэш ключа API в памяти: демон пересоздаёт `Llm` при смене конфига,
    /// а на 401/403 ключ перечитывается из keyring.
    cached_key: Mutex<Option<Option<String>>>,
    /// Кэш OAuth-токенов ChatGPT в памяти до истечения срока или 401.
    cached_tokens: Mutex<Option<Tokens>>,
}

impl Llm {
    pub fn new(client: reqwest::Client, config: LlmSection) -> Self {
        Self {
            client,
            config,
            cached_key: Mutex::new(None),
            cached_tokens: Mutex::new(None),
        }
    }

    async fn resolve_cached_key(
        &self,
        connection: &LlmConnection,
    ) -> Result<(Option<String>, bool)> {
        if matches!(connection.auth, AuthMethod::None | AuthMethod::Environment) {
            return Ok((resolve_key(connection)?, false));
        }
        if let Ok(guard) = self.cached_key.lock() {
            if let Some(cached) = guard.as_ref() {
                return Ok((cached.clone(), true));
            }
        }
        let fresh = self.resolve_fresh_key(connection).await?;
        Ok((fresh, false))
    }

    async fn resolve_fresh_key(&self, connection: &LlmConnection) -> Result<Option<String>> {
        // Secret Service может ждать разблокировки хранилища. Это не должно
        // занимать поток Tokio и мешать таймаутам других переводов.
        let owned = connection.clone();
        let key = tokio::task::spawn_blocking(move || resolve_key(&owned))
            .await
            .map_err(|err| CoreError::Engine("llm", format!("ошибка чтения ключа: {err}")))??;
        if let Ok(mut guard) = self.cached_key.lock() {
            *guard = Some(key.clone());
        }
        Ok(key)
    }

    async fn send_chat(
        &self,
        url: &str,
        body: &Value,
        key: Option<&str>,
        provider: &str,
    ) -> Result<reqwest::Response> {
        let mut request = self.client.post(url).json(body);
        if let Some(key) = key {
            request = request.bearer_auth(key);
        }
        // OpenCode Go / Zen требуют заголовок сессии, иначе шлюз отвечает 400.
        if provider == "opencode"
            || provider == "opencode-go"
            || url.starts_with("https://opencode.ai/")
        {
            request = request.header("x-opencode-session", "puptr-translate");
        }
        request.send().await.map_err(redact_http)
    }
}

#[async_trait]
impl Engine for Llm {
    fn id(&self) -> &'static str {
        "llm"
    }

    async fn translate(&self, req: &Request) -> Result<String> {
        let connection = self.config.active_connection().cloned().ok_or_else(|| {
            CoreError::Engine(
                "llm",
                "не выбрано подключение: откройте настройки нейросети".into(),
            )
        })?;

        // Вход по подписке ChatGPT использует Responses API и токены из
        // системного сейфа — отдельный путь, без ключа API.
        if connection.auth == AuthMethod::OAuth {
            return crate::chatgpt::translate_cached(
                &self.client,
                &self.cached_tokens,
                &connection,
                &self.config,
                req,
            )
            .await;
        }

        if connection.wire == Wire::Responses {
            return Err(CoreError::Engine(
                "llm",
                "протокол Responses доступен только для входа ChatGPT".into(),
            ));
        }

        let (key, from_cache) = self.resolve_cached_key(&connection).await?;
        let url = endpoint(&connection.base_url);
        let body = build_body(
            &self.config,
            &connection,
            &req.text,
            req.from.code(),
            req.to.code(),
        );

        let mut response = self
            .send_chat(&url, &body, key.as_deref(), &connection.provider)
            .await?;
        if from_cache && matches!(response.status().as_u16(), 401 | 403) {
            if let Ok(mut guard) = self.cached_key.lock() {
                *guard = None;
            }
            let refreshed = self.resolve_fresh_key(&connection).await?;
            if refreshed != key {
                response = self
                    .send_chat(&url, &body, refreshed.as_deref(), &connection.provider)
                    .await?;
            }
        }

        let status = response.status();
        if !status.is_success() {
            return Err(CoreError::Engine("llm", status_message(status)));
        }

        let value: Value = response.json().await.map_err(redact_http)?;
        parse_content(&value)
    }
}

/// Понятное сообщение по коду ответа без тела ответа: провайдер или прокси
/// может отразить в теле ошибки приватный текст или фрагмент ключа.
fn status_message(status: reqwest::StatusCode) -> String {
    match status.as_u16() {
        400 => format!("провайдер отклонил запрос — проверьте модель и адрес API (HTTP {status})"),
        401 | 403 => format!("ключ API не принят провайдером (HTTP {status})"),
        402 => format!("требуется оплата или другой тариф/подписка провайдера (HTTP {status})"),
        404 => format!("модель или адрес API не найдены (HTTP {status})"),
        429 => format!("превышен лимит запросов провайдера (HTTP {status})"),
        500..=599 => format!("сервер провайдера временно недоступен (HTTP {status})"),
        _ => format!("ошибка ответа провайдера (HTTP {status})"),
    }
}

/// Полный адрес метода: `{base_url}/chat/completions`.
fn endpoint(base_url: &str) -> String {
    format!("{}/chat/completions", base_url.trim_end_matches('/'))
}

/// Собрать тело запроса к API.
///
/// Системная инструкция = пользовательский «характер» перевода + строгие
/// указания по языку, чтобы модель отвечала только переводом.
/// Системная инструкция перевода. Общая для Chat Completions и Responses.
pub(crate) fn instructions(config: &LlmSection, from: &str, to: &str) -> String {
    let mut instructions = config.prompt.trim().to_string();
    if !instructions.is_empty() {
        instructions.push_str("\n\n");
    }
    instructions.push_str(&format!("Переведи текст на язык «{to}»."));
    if from != "auto" {
        instructions.push_str(&format!(" Язык оригинала: «{from}»."));
    }
    instructions.push_str(" Ответь только переводом, без пояснений и кавычек.");
    instructions.push_str(" Сохрани число и порядок строк, пустые строки, отступы, маркеры и нумерацию списков. Не добавляй обрамление Markdown, если его нет в оригинале.");
    instructions
}

fn build_body(
    config: &LlmSection,
    connection: &LlmConnection,
    text: &str,
    from: &str,
    to: &str,
) -> Value {
    let instructions = instructions(config, from, to);

    let mut body = json!({
        "model": connection.model,
        "messages": [
            { "role": "system", "content": instructions },
            { "role": "user", "content": text },
        ],
    });

    // Не отправляем поля, которые провайдер не принимает: иначе запрос
    // падает с 400 вместо того, чтобы просто работать без настройки.
    let capabilities = connection.capabilities();
    if capabilities.temperature {
        body["temperature"] = json!(config.temperature);
    }
    if capabilities.max_tokens {
        body["max_tokens"] = json!(config.max_tokens);
    }
    body
}

/// Достать текст ответа из `choices[0].message.content`.
fn parse_content(value: &Value) -> Result<String> {
    let choice = value
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .ok_or_else(|| CoreError::Engine("llm", "неожиданный формат ответа".into()))?;

    // Вызов инструмента — не перевод, даже если рядом оказался текст.
    // Иначе такой ответ можно принять за результат и вставить в черновик.
    let calls_tool = choice
        .get("message")
        .map(|message| {
            message
                .get("tool_calls")
                .and_then(Value::as_array)
                .is_some_and(|calls| !calls.is_empty())
                || message
                    .get("function_call")
                    .is_some_and(|call| !call.is_null())
        })
        .unwrap_or(false);
    if calls_tool {
        return Err(CoreError::Engine(
            "llm",
            "модель вернула вызов инструмента вместо перевода".into(),
        ));
    }

    // Обрезанный по лимиту ответ выглядит как обычный текст и может заменить
    // черновик недопереводом. Лучше честная ошибка, чем молчаливая потеря.
    match choice.get("finish_reason").and_then(Value::as_str) {
        Some("length") => {
            return Err(CoreError::Engine(
                "llm",
                "ответ модели обрезан по лимиту токенов; увеличьте max_tokens".into(),
            ));
        }
        Some("content_filter") => {
            return Err(CoreError::Engine(
                "llm",
                "провайдер отклонил ответ фильтром содержимого".into(),
            ));
        }
        // Некоторые локальные серверы не присылают причину вовсе. Это
        // единственное исключение: явную незнакомую причину не угадываем.
        None => {}
        Some("stop") => {}
        Some(other) => {
            return Err(CoreError::Engine(
                "llm",
                format!("модель завершила ответ причиной «{other}», а не текстом"),
            ));
        }
    }

    let content = choice
        .get("message")
        .and_then(|message| message.get("content"))
        .and_then(Value::as_str)
        .ok_or_else(|| CoreError::Engine("llm", "неожиданный формат ответа".into()))?;

    if content.trim().is_empty() {
        return Err(CoreError::Engine("llm", "пустой ответ".into()));
    }
    Ok(content.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{LlmConnection, provider_preset};

    fn section_with(model: &str, prompt: &str) -> LlmSection {
        let preset = provider_preset("openai").expect("пресет существует");
        let mut section = LlmSection {
            prompt: prompt.into(),
            ..LlmSection::default()
        };
        let mut connection = LlmConnection::from_preset(preset);
        connection.model = model.into();
        section.connections.insert(preset.id.into(), connection);
        section.active = preset.id.into();
        section
    }

    #[test]
    fn endpoint_avoids_double_slash() {
        assert_eq!(
            endpoint("https://api.openai.com/v1/"),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            endpoint("http://localhost:11434/v1"),
            "http://localhost:11434/v1/chat/completions"
        );
    }

    #[test]
    fn body_carries_style_and_target_language() {
        let mut config = section_with("test-model", "Переведи в стиле аниме-локализации.");
        config.temperature = 0.7;
        config.max_tokens = 512;
        let connection = config.active_connection().unwrap();
        let body = build_body(&config, connection, "Hello", "en", "ru");

        assert_eq!(body["model"], "test-model");
        assert_eq!(body["temperature"], 0.7);
        assert_eq!(body["max_tokens"], 512);
        let system = body["messages"][0]["content"].as_str().unwrap();
        assert!(
            system.contains("аниме-локализации"),
            "стиль должен попасть в запрос: {system}"
        );
        assert!(
            system.contains("«ru»"),
            "целевой язык должен быть указан: {system}"
        );
        assert_eq!(body["messages"][1]["content"], "Hello");
    }

    #[test]
    fn body_mentions_source_when_known() {
        let config = section_with("test-model", "");
        let connection = config.active_connection().unwrap();
        let body = build_body(&config, connection, "Hello", "en", "ru");
        let system = body["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("«en»"));
    }

    #[test]
    fn parses_openai_response_shape() {
        let value = json!({
            "choices": [ { "message": { "role": "assistant", "content": "  Привет  " } } ]
        });
        assert_eq!(parse_content(&value).unwrap(), "  Привет  ");
    }

    #[test]
    fn keeps_multiline_layout_and_requests_it_even_with_custom_prompt() {
        let text = "  Paragraph\r\n\r\n* First\n\t* Second\n  ";
        let response = json!({"choices": [{"message": {"content": text}}]});
        assert_eq!(parse_content(&response).unwrap(), text);
        let config = section_with("test-model", "Деловой стиль.");
        let connection = config.active_connection().unwrap();
        let body = build_body(&config, connection, text, "ru", "en");
        assert_eq!(body["messages"][1]["content"], text);
        assert!(
            body["messages"][0]["content"]
                .as_str()
                .unwrap()
                .contains("пустые строки, отступы, маркеры")
        );
    }

    #[test]
    fn rejects_malformed_response() {
        assert!(parse_content(&json!({ "error": "nope" })).is_err());
        assert!(parse_content(&json!({ "choices": [] })).is_err());
    }

    #[test]
    fn rejects_tool_calls_and_unknown_finish_reasons() {
        let tool_call = json!({
            "choices": [{
                "message": {
                    "content": "Сейчас вызову инструмент",
                    "tool_calls": [{
                        "id": "call-1",
                        "type": "function",
                        "function": { "name": "translate", "arguments": "{}" }
                    }]
                },
                "finish_reason": "tool_calls",
            }]
        });
        assert!(parse_content(&tool_call).is_err());

        // Даже противоречивый `stop` рядом с вызовом не делает ответ переводом.
        let mixed = json!({
            "choices": [{
                "message": {
                    "content": "Сейчас вызову инструмент",
                    "function_call": { "name": "translate", "arguments": "{}" }
                },
                "finish_reason": "stop",
            }]
        });
        assert!(parse_content(&mixed).is_err());

        for reason in ["tool_calls", "function_call", "something_new"] {
            let value = json!({
                "choices": [{
                    "message": { "content": "Недоперевод" },
                    "finish_reason": reason,
                }]
            });
            assert!(parse_content(&value).is_err(), "{reason}");
        }
    }

    #[test]
    fn accepts_only_confirmed_text_completion() {
        for reason in [json!("stop"), json!(null)] {
            let value = json!({
                "choices": [{
                    "message": { "content": "Готово" },
                    "finish_reason": reason,
                }]
            });
            // `null` — локальные серверы, которые не присылают причину.
            assert_eq!(parse_content(&value).unwrap(), "Готово", "{reason}");
        }
        // Пустой массив tool_calls не означает вызов инструмента.
        let empty_calls = json!({
            "choices": [{
                "message": { "content": "Готово", "tool_calls": [] },
                "finish_reason": "stop",
            }]
        });
        assert_eq!(parse_content(&empty_calls).unwrap(), "Готово");
    }

    #[test]
    fn rejects_truncated_and_filtered_answers() {
        for reason in ["length", "content_filter"] {
            let value = json!({
                "choices": [{
                    "message": { "role": "assistant", "content": "Недоперевод" },
                    "finish_reason": reason,
                }]
            });
            let error = parse_content(&value).unwrap_err().to_string();
            assert!(
                error.contains("обрезан") || error.contains("фильтр"),
                "{error}"
            );
        }
        let complete = json!({
            "choices": [{
                "message": { "content": "Готово" },
                "finish_reason": "stop",
            }]
        });
        assert_eq!(parse_content(&complete).unwrap(), "Готово");
        // Некоторые локальные модели не присылают finish_reason вовсе.
        assert_eq!(
            parse_content(&json!({"choices": [{"message": {"content": "Готово"}}]})).unwrap(),
            "Готово"
        );
    }

    #[tokio::test]
    async fn caches_resolved_key_and_retries_after_unauthorized() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let mut headers = Vec::new();
            for step in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap();
                headers.push(String::from_utf8_lossy(&buf[..n]).to_string());
                let response = if step == 0 {
                    "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_string()
                } else {
                    let body = r#"{"choices":[{"message":{"content":"Hello"}}]}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                };
                socket.write_all(response.as_bytes()).await.unwrap();
            }
            headers
        });

        let mut config = section_with("test-model", "");
        {
            let conn = config.active_connection_mut().unwrap();
            conn.base_url = format!("http://{addr}/v1");
            conn.auth = AuthMethod::ApiKey;
            conn.api_key_env = "PUPUTR_TEST_CACHED_KEY_MISSING".into();
        }
        let llm = Llm::new(crate::engine::http_client(), config);
        // Предзаполняем кэш устаревшим ключом; на 401 он должен сброситься
        // и перечитаться (для localhost resolve_key вернёт None, отличающийся
        // от Some("stale-key"), поэтому запрос повторится без ключа и пройдёт).
        *llm.cached_key.lock().unwrap() = Some(Some("stale-key".into()));

        let req = Request::new(
            "Привет",
            crate::lang::Lang::new("ru"),
            crate::lang::Lang::new("en"),
        );
        let translated = llm.translate(&req).await.unwrap();
        assert_eq!(translated, "Hello");

        let captured = server.await.unwrap();
        assert!(captured[0].to_lowercase().contains("bearer stale-key"));
        assert!(!captured[1].to_lowercase().contains("authorization:"));
    }

    #[test]
    fn status_messages_explain_common_errors_without_response_body() {
        assert!(status_message(reqwest::StatusCode::UNAUTHORIZED).contains("401"));
        assert!(status_message(reqwest::StatusCode::PAYMENT_REQUIRED).contains("402"));
        assert!(status_message(reqwest::StatusCode::TOO_MANY_REQUESTS).contains("429"));
        assert!(status_message(reqwest::StatusCode::INTERNAL_SERVER_ERROR).contains("500"));
    }

    #[tokio::test]
    async fn opencode_go_sends_session_header() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = socket.read(&mut buf).await.unwrap();
            let raw = String::from_utf8_lossy(&buf[..n]).to_string();
            let body = r#"{"choices":[{"message":{"content":"Hello"}}]}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            raw
        });

        let preset = provider_preset("opencode-go").expect("пресет существует");
        let mut connection = LlmConnection::from_preset(preset);
        connection.base_url = format!("http://{addr}/v1");
        connection.auth = AuthMethod::None;
        let mut config = LlmSection::default();
        config.connections.insert("opencode-go".into(), connection);
        config.active = "opencode-go".into();

        let llm = Llm::new(crate::engine::http_client(), config);
        let req = Request::new(
            "Привет",
            crate::lang::Lang::new("ru"),
            crate::lang::Lang::new("en"),
        );
        assert_eq!(llm.translate(&req).await.unwrap(), "Hello");

        let request = server.await.unwrap().to_lowercase();
        assert!(
            request.contains("x-opencode-session: puptr-translate"),
            "{request}"
        );
    }
}
