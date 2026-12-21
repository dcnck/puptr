//! Каталог моделей подключения.
//!
//! OpenAI-совместимые сервисы отдают `GET {base_url}/models`; Ollama умеет
//! и его, и свой `/api/tags`. Каталог нужен интерфейсу, чтобы показывать
//! реальные модели вместо ручного ввода. Это не гарантия доступа: список
//! может содержать модели, которые аккаунту ещё не разрешены.

use std::time::Duration;

use serde_json::Value;

use crate::config::LlmConnection;
use crate::engine::redact_http;
use crate::error::{CoreError, Result};

/// Каталог не должен задерживать настройки: 10 секунд достаточно.
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(10);

/// Модель, пригодная для выбора в интерфейсе.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelInfo {
    /// Идентификатор, который отправляется провайдеру.
    pub id: String,
    /// Понятное название, если провайдер его прислал.
    pub name: String,
}

impl ModelInfo {
    /// Подпись для списка: название и id, если они различаются.
    pub fn label(&self) -> String {
        if self.name.trim().is_empty() || self.name == self.id {
            self.id.clone()
        } else {
            format!("{} — {}", self.name, self.id)
        }
    }
}

/// Получить список моделей подключения.
pub async fn fetch(connection: &LlmConnection, key: Option<&str>) -> Result<Vec<ModelInfo>> {
    let client = crate::engine::http_client();
    fetch_with_client(&client, connection, key).await
}

/// То же с готовым HTTP-клиентом — для тестов и переиспользования пула.
pub async fn fetch_with_client(
    client: &reqwest::Client,
    connection: &LlmConnection,
    key: Option<&str>,
) -> Result<Vec<ModelInfo>> {
    let base_url = connection.base_url.trim();
    if base_url.is_empty() {
        return Err(CoreError::Engine(
            "llm",
            "не указан адрес API: каталог моделей недоступен".into(),
        ));
    }

    match request(client, &models_url(connection), key).await {
        Ok(models) => Ok(normalize(models)),
        Err(primary) => {
            // Ollama исторически отдаёт модели в `/api/tags`; пробуем его,
            // только если основной адрес не сработал.
            if connection.provider == "ollama" {
                if let Some(url) = ollama_tags_url(base_url) {
                    if let Ok(models) = request(client, &url, key).await {
                        return Ok(normalize(models));
                    }
                }
            }
            Err(primary)
        }
    }
}

/// Адрес каталога моделей.
///
/// У OpenCode каталог живёт не рядом с Chat Completions: при базе
/// `…/inference/openai/v1` он находится по `…/inference/v1/models` (а у Go —
/// по `…/inference/go/v1/models`). Для остальных сервисов — `{base}/models`.
fn models_url(connection: &LlmConnection) -> String {
    let base_url = connection.base_url.trim_end_matches('/');
    if connection.provider == "opencode" || connection.provider == "opencode-go" {
        if let Some(prefix) = base_url.strip_suffix("/openai/v1") {
            return format!("{prefix}/v1/models");
        }
    }
    format!("{base_url}/models")
}

/// `{scheme}://{host}/api/tags` из адреса вида `http://localhost:11434/v1`.
fn ollama_tags_url(base_url: &str) -> Option<String> {
    let (scheme, rest) = base_url.split_once("://")?;
    let authority = rest.split('/').next()?;
    if authority.is_empty() {
        return None;
    }
    Some(format!("{scheme}://{authority}/api/tags"))
}

async fn request(client: &reqwest::Client, url: &str, key: Option<&str>) -> Result<Vec<ModelInfo>> {
    let mut request = client.get(url).timeout(DISCOVERY_TIMEOUT);
    if let Some(key) = key {
        request = request.bearer_auth(key);
    }

    let response = request.send().await.map_err(redact_http)?;
    let status = response.status();
    if !status.is_success() {
        return Err(CoreError::Engine("llm", status_message(status)));
    }

    let body = response.text().await.map_err(redact_http)?;
    let value: Value = serde_json::from_str(&body)
        .map_err(|err| CoreError::Engine("llm", format!("каталог моделей: {err}")))?;
    Ok(parse(&value))
}

/// Понятная ошибка без тела ответа: там может быть HTML или чужая диагностика.
fn status_message(status: reqwest::StatusCode) -> String {
    match status.as_u16() {
        401 | 403 => format!("ключ не принят провайдером (HTTP {status})"),
        404 => format!("провайдер не отдаёт каталог моделей (HTTP {status})"),
        _ => format!("каталог моделей недоступен (HTTP {status})"),
    }
}

/// Каталог аккаунта ChatGPT: поле `slug` и фильтр `visibility == "list"`.
pub fn parse_account_models(value: &Value) -> Vec<ModelInfo> {
    let items = value
        .get("models")
        .and_then(Value::as_array)
        .or_else(|| value.get("data").and_then(Value::as_array));
    let Some(items) = items else {
        return Vec::new();
    };
    let models = items
        .iter()
        .filter(|item| {
            item.get("visibility")
                .and_then(Value::as_str)
                .map(|visibility| visibility == "list")
                .unwrap_or(true)
        })
        .filter_map(|item| {
            let id = item
                .get("slug")
                .and_then(Value::as_str)
                .or_else(|| item.get("id").and_then(Value::as_str))?
                .trim();
            if id.is_empty() {
                return None;
            }
            let name = item
                .get("display_name")
                .and_then(Value::as_str)
                .unwrap_or(id)
                .trim()
                .to_string();
            Some(ModelInfo {
                id: id.to_string(),
                name,
            })
        })
        .collect();
    normalize(models)
}

/// Разобрать ответ OpenAI (`data`) или Ollama (`models`).
fn parse(value: &Value) -> Vec<ModelInfo> {
    let items = value
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| value.get("models").and_then(Value::as_array));

    let Some(items) = items else {
        return Vec::new();
    };

    items
        .iter()
        .filter_map(|item| {
            let id = item
                .get("id")
                .and_then(Value::as_str)
                .or_else(|| item.get("model").and_then(Value::as_str))
                .or_else(|| item.get("name").and_then(Value::as_str))?
                .trim();
            if id.is_empty() {
                return None;
            }
            let name = item
                .get("display_name")
                .and_then(Value::as_str)
                .or_else(|| item.get("name").and_then(Value::as_str))
                .unwrap_or(id)
                .trim()
                .to_string();
            Some(ModelInfo {
                id: id.to_string(),
                name,
            })
        })
        .collect()
}

/// Убрать дубликаты и модели, которые заведомо не переводят текст.
fn normalize(models: Vec<ModelInfo>) -> Vec<ModelInfo> {
    let mut unique = Vec::new();
    for model in models {
        if !is_text_model(&model.id) {
            continue;
        }
        if unique
            .iter()
            .any(|existing: &ModelInfo| existing.id == model.id)
        {
            continue;
        }
        unique.push(model);
    }
    // Сортируем по id: это стабильный ключ, а подписи провайдеров иногда
    // отличаются только суффиксом, который плохо влияет на алфавит.
    unique.sort_by(|left, right| {
        left.id
            .to_lowercase()
            .cmp(&right.id.to_lowercase())
            .then_with(|| left.name.cmp(&right.name))
    });
    unique
}

/// Отсечь заведомо неречевые модели: embeddings, изображения, аудио и т.п.
fn is_text_model(id: &str) -> bool {
    const EXCLUDED: &[&str] = &[
        "embed",
        "whisper",
        "tts",
        "dall-e",
        "moderation",
        "realtime",
        "transcribe",
        "sora",
        "rerank",
        "image",
        "video",
        "audio",
    ];
    let id = id.to_lowercase();
    !EXCLUDED.iter().any(|needle| id.contains(needle))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AuthMethod, provider_preset};
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn connection(base_url: impl Into<String>, provider: &str) -> LlmConnection {
        let preset = provider_preset(provider)
            .or_else(|| provider_preset("custom"))
            .expect("пресет существует");
        let mut connection = LlmConnection::from_preset(preset);
        connection.base_url = base_url.into();
        connection.provider = provider.into();
        connection.auth = AuthMethod::ApiKey;
        connection
    }

    #[test]
    fn parses_openai_shape_and_keeps_display_names() {
        let value = serde_json::json!({
            "data": [
                {"id": "gpt-4o-mini", "display_name": "GPT-4o mini"},
                {"id": "text-embedding-3-small"},
                {"id": "gpt-4o-mini"},
                {"id": "gpt-4o", "name": "GPT-4o"}
            ]
        });
        let models = normalize(parse(&value));
        assert_eq!(
            models
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            vec!["gpt-4o", "gpt-4o-mini"]
        );
        assert_eq!(models[0].label(), "GPT-4o — gpt-4o");
    }

    #[test]
    fn parses_ollama_tags_shape() {
        let value = serde_json::json!({
            "models": [
                {"name": "qwen2.5:latest", "model": "qwen2.5:latest"},
                {"name": "nomic-embed-text:latest"}
            ]
        });
        let models = normalize(parse(&value));
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "qwen2.5:latest");
    }

    #[test]
    fn parses_chatgpt_account_models_by_slug_and_visibility() {
        let value = serde_json::json!({
            "models": [
                {"slug": "gpt-6.1-sol", "display_name": "GPT-6.1 Sol", "visibility": "list"},
                {"slug": "hidden-model", "display_name": "Hidden", "visibility": "hide"},
                {"slug": "gpt-5.6-luna", "display_name": "GPT-5.6 Luna"}
            ]
        });
        let models = parse_account_models(&value);
        assert_eq!(
            models
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            vec!["gpt-5.6-luna", "gpt-6.1-sol"]
        );
        assert_eq!(models[1].name, "GPT-6.1 Sol");
    }

    #[test]
    fn urls_are_built_without_double_slash() {
        assert_eq!(
            models_url(&connection("https://api.openai.com/v1/", "openai")),
            "https://api.openai.com/v1/models"
        );
        assert_eq!(
            ollama_tags_url("http://localhost:11434/v1").as_deref(),
            Some("http://localhost:11434/api/tags")
        );
    }

    #[test]
    fn opencode_catalog_is_not_under_chat_completions() {
        assert_eq!(
            models_url(&connection(
                "https://opencode.ai/inference/openai/v1",
                "opencode"
            )),
            "https://opencode.ai/inference/v1/models"
        );
        assert_eq!(
            models_url(&connection(
                "https://opencode.ai/inference/go/openai/v1",
                "opencode"
            )),
            "https://opencode.ai/inference/go/v1/models"
        );
        assert_eq!(
            models_url(&connection("https://opencode.ai/zen/go/v1", "opencode-go")),
            "https://opencode.ai/zen/go/v1/models"
        );
    }

    /// Одноразовый HTTP-сервер: запоминает запрос и отвечает заданным текстом.
    async fn serve_once(
        body: &'static str,
        status: &'static str,
        captured: Arc<Mutex<String>>,
    ) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = vec![0u8; 8192];
            let size = socket.read(&mut buffer).await.unwrap();
            *captured.lock().unwrap() = String::from_utf8_lossy(&buffer[..size]).into();
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        });
        format!("http://{address}/v1")
    }

    #[tokio::test]
    async fn sends_bearer_key_and_reads_models() {
        let captured = Arc::new(Mutex::new(String::new()));
        let base_url = serve_once(
            r#"{"data":[{"id":"gpt-4o-mini"}]}"#,
            "200 OK",
            captured.clone(),
        )
        .await;

        let models = fetch(&connection(base_url, "openai"), Some("sk-test"))
            .await
            .unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "gpt-4o-mini");

        let request = captured.lock().unwrap().to_lowercase();
        assert!(
            request.contains("authorization: bearer sk-test"),
            "{request}"
        );
        assert!(request.starts_with("get /v1/models"), "{request}");
    }

    #[tokio::test]
    async fn reports_rejected_key_without_body() {
        let captured = Arc::new(Mutex::new(String::new()));
        let base_url = serve_once(
            r#"{"error":"secret diagnostics"}"#,
            "401 Unauthorized",
            captured,
        )
        .await;

        let error = fetch(&connection(base_url, "openai"), Some("bad"))
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("ключ не принят"), "{error}");
        assert!(!error.contains("secret diagnostics"), "{error}");
    }
}
