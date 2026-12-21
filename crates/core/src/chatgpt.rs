//! Вход ChatGPT по подписке (Sign in with ChatGPT, OSS flow).
//!
//! Поток: PKCE → системный браузер → локальный callback на 127.0.0.1 →
//! обмен кода → проверка ID-токена по JWKS → хранение токенов в keyring.
//! Перевод идёт через Responses API с `store: false` и `stream: true`.
//!
//! Токены и refresh-токен никогда не попадают в конфиг или журнал.

#[cfg(unix)]
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::config::{LlmConnection, LlmSection};
use crate::engine::{Request, http_client, redact_http};
use crate::error::{CoreError, Result};
#[cfg(unix)]
use crate::instance::InstanceGuard;

const AUTH_URL: &str = "https://auth.openai.com/api/accounts/authorize";
const TOKEN_URL: &str = "https://auth.openai.com/api/accounts/oauth/token";
const JWKS_URL: &str = "https://auth.openai.com/.well-known/jwks.json";
const RESPONSES_URL: &str = "https://api.openai.com/v1/responses";
const MODELS_URL: &str = "https://api.openai.com/v1/models";
const ISSUER: &str = "https://auth.openai.com";
const RESOURCE: &str = "https://api.openai.com/v1";
const DYNAMIC_CLIENT: &str = "dynamic_agent_client";
const HOST_KEY: &str = "chatgpt-host-id";
const PLAN_SCOPE: &str = "chatgpt.tokens.use.direct";
const SCOPE: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
#[cfg(unix)]
const REFRESH_LOCK: &str = "puptr-chatgpt-refresh.lock";

/// Сохранённые учётные данные ChatGPT.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub email: String,
    pub subject: String,
    pub client_id: String,
    pub id_token: String,
    pub access_token: String,
    pub refresh_token: String,
    pub scopes: Vec<String>,
    /// Unix-время истечения access-токена.
    pub expires_at: u64,
}

impl Tokens {
    pub fn has_plan_scope(&self) -> bool {
        self.scopes.iter().any(|scope| scope == PLAN_SCOPE)
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    id_token: Option<String>,
    expires_in: Option<u64>,
    scope: Option<String>,
}

/// Запустить вход в браузере и дождаться callback.
///
/// `client_id` — выданный ранее `oaiapp_…` для повторного входа. Для первой
/// регистрации `None`: OpenAI выдаст его в callback.
pub async fn login<F>(client_id: Option<String>, open: F) -> Result<Tokens>
where
    F: FnOnce(&str) -> std::result::Result<(), String>,
{
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|err| CoreError::Engine("llm", format!("не удалось открыть порт входа: {err}")))?;
    let port = listener
        .local_addr()
        .map_err(|err| {
            CoreError::Engine("llm", format!("не удалось определить порт входа: {err}"))
        })?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/auth/callback");
    let state = random_token(32)?;
    let nonce = random_token(32)?;
    let verifier = random_token(64)?;
    let challenge = pkce_challenge(&verifier);
    let host_id = host_id()?;

    let url = authorization_url(
        client_id.as_deref(),
        &host_id,
        &redirect_uri,
        &state,
        &nonce,
        &challenge,
    )?;

    if let Err(error) = open(url.as_str()) {
        return Err(CoreError::Engine(
            "llm",
            format!("не удалось открыть браузер ({error}); откройте вручную: {url}"),
        ));
    }

    let callback = wait_for_callback(listener, port).await?;
    let params: std::collections::HashMap<String, String> =
        callback.query_pairs().into_owned().collect();

    if let Some(error) = params.get("error") {
        let reason = params
            .get("error_description")
            .map(String::as_str)
            .unwrap_or(error);
        return Err(CoreError::Engine(
            "llm",
            format!("вход ChatGPT отклонён: {reason}"),
        ));
    }
    if params.get("state") != Some(&state) {
        return Err(CoreError::Engine(
            "llm",
            "вход ChatGPT: состояние авторизации не совпало".into(),
        ));
    }
    let code = params
        .get("code")
        .ok_or_else(|| CoreError::Engine("llm", "вход ChatGPT: нет кода авторизации".into()))?;

    let issued_client = match (client_id.as_deref(), params.get("client_id")) {
        (Some(expected), Some(returned)) if expected != returned => {
            return Err(CoreError::Engine(
                "llm",
                "вход ChatGPT: сервер вернул другой client_id".into(),
            ));
        }
        (Some(expected), _) => expected.to_string(),
        (None, Some(returned)) => returned.clone(),
        (None, None) => {
            return Err(CoreError::Engine(
                "llm",
                "вход ChatGPT: регистрация клиента не завершена".into(),
            ));
        }
    };

    let client = http_client();
    let tokens = exchange_code(&client, &issued_client, code, &verifier, &redirect_uri).await?;
    let id_token = tokens
        .id_token
        .as_deref()
        .ok_or_else(|| CoreError::Engine("llm", "вход ChatGPT: нет ID-токена".into()))?;
    let claims = validate_id_token(&client, id_token, &issued_client, &nonce).await?;
    let refresh_token = tokens
        .refresh_token
        .clone()
        .ok_or_else(|| CoreError::Engine("llm", "вход ChatGPT: нет refresh-токена".into()))?;
    // Не считаем разрешение выданным, если сервер не прислал scope:
    // отсутствие подтверждения — это не согласие на plan usage.
    let scopes = tokens
        .scope
        .as_deref()
        .map(split_scopes)
        .unwrap_or_default();

    let result = Tokens {
        email: claims.email,
        subject: claims.subject,
        client_id: issued_client,
        id_token: id_token.to_string(),
        access_token: tokens.access_token,
        refresh_token,
        scopes,
        expires_at: now() + tokens.expires_in.unwrap_or(3600),
    };
    if !result.has_plan_scope() {
        return Err(CoreError::Engine(
            "llm",
            "вход выполнен, но ChatGPT plan usage не разрешён для этого аккаунта".into(),
        ));
    }
    Ok(result)
}

fn authorization_url(
    client_id: Option<&str>,
    host_id: &str,
    redirect_uri: &str,
    state: &str,
    nonce: &str,
    challenge: &str,
) -> Result<url::Url> {
    let mut url = url::Url::parse(AUTH_URL)
        .map_err(|err| CoreError::Engine("llm", format!("некорректный адрес входа: {err}")))?;
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("client_id", client_id.unwrap_or(DYNAMIC_CLIENT));
        if client_id.is_none() {
            query.append_pair("agent_name_hint", "puptr");
        }
        query.append_pair("ext_agent_host_id", host_id);
        query.append_pair("response_type", "code");
        query.append_pair("redirect_uri", redirect_uri);
        query.append_pair("scope", SCOPE);
        query.append_pair("resource", RESOURCE);
        query.append_pair("state", state);
        query.append_pair("nonce", nonce);
        query.append_pair("code_challenge_method", "S256");
        query.append_pair("code_challenge", challenge);
    }
    Ok(url)
}

async fn wait_for_callback(listener: tokio::net::TcpListener, port: u16) -> Result<url::Url> {
    let path = tokio::time::timeout(LOGIN_TIMEOUT, async {
        loop {
            let (mut socket, _) = listener.accept().await?;
            let mut buffer = Vec::new();
            loop {
                let mut chunk = [0u8; 2048];
                let size = socket.read(&mut chunk).await?;
                if size == 0 {
                    break;
                }
                buffer.extend_from_slice(&chunk[..size]);
                if buffer.windows(4).any(|window| window == b"\r\n\r\n")
                    || buffer.len() >= 16 * 1024
                {
                    break;
                }
            }
            if buffer.is_empty() {
                continue;
            }
            let request = String::from_utf8_lossy(&buffer);
            let path = request
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");
            if !path.starts_with("/auth/callback") {
                let _ = socket
                    .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await;
                continue;
            }
            let body = "<!doctype html><meta charset=utf-8><title>puptr</title>\
                        <p>Ответ получен. Вернитесь в puptr — он завершит вход и покажет результат.</p>";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(response.as_bytes()).await;
            let _ = socket.shutdown().await;
            return Ok::<String, std::io::Error>(path.to_string());
        }
    })
    .await
    .map_err(|_| CoreError::Engine("llm", "время ожидания входа ChatGPT истекло".into()))??;

    url::Url::parse(&format!("http://127.0.0.1:{port}{path}"))
        .map_err(|err| CoreError::Engine("llm", format!("некорректный callback: {err}")))
}

async fn exchange_code(
    client: &reqwest::Client,
    client_id: &str,
    code: &str,
    verifier: &str,
    redirect_uri: &str,
) -> Result<TokenResponse> {
    let body = form(&[
        ("grant_type", "authorization_code"),
        ("client_id", client_id),
        ("code", code),
        ("code_verifier", verifier),
        ("redirect_uri", redirect_uri),
        ("resource", RESOURCE),
    ]);
    token_request(client, body).await
}

async fn token_request(client: &reqwest::Client, body: String) -> Result<TokenResponse> {
    let response = client
        .post(TOKEN_URL)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .map_err(redact_http)?;
    let status = response.status();
    let text = response.text().await.map_err(redact_http)?;
    if !status.is_success() {
        return Err(token_error(status, &text));
    }
    serde_json::from_str(&text)
        .map_err(|err| CoreError::Engine("llm", format!("ответ входа ChatGPT: {err}")))
}

/// Ошибка токен-эндпоинта без тела ответа: там могут быть чужие данные.
fn token_error(status: reqwest::StatusCode, body: &str) -> CoreError {
    let code = serde_json::from_str::<Value>(body).ok().and_then(|value| {
        value
            .get("error")
            .and_then(|error| {
                error.as_str().map(str::to_string).or_else(|| {
                    error
                        .get("code")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
            })
            .or_else(|| {
                value
                    .get("error_description")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
    });
    let reason = match code.as_deref() {
        Some("invalid_grant") => "код авторизации больше не действует",
        Some("invalid_client") => "неверный client_id",
        Some(
            "invalid_refresh_token"
            | "refresh_token_expired"
            | "refresh_token_invalidated"
            | "refresh_token_reused",
        ) => "сессия ChatGPT истекла — войдите снова",
        Some(other) => other,
        None => "не удалось получить токены",
    };
    CoreError::Engine("llm", format!("вход ChatGPT: HTTP {status} — {reason}"))
}

struct Claims {
    subject: String,
    email: String,
}

/// Проверить подпись, издателя, аудиторию, срок и nonce ID-токена.
async fn validate_id_token(
    client: &reqwest::Client,
    id_token: &str,
    client_id: &str,
    nonce: &str,
) -> Result<Claims> {
    validate_id_token_with(client, id_token, client_id, Some(nonce)).await
}

/// То же без nonce — для обновления уже проверенной сессии.
async fn validate_id_token_with(
    client: &reqwest::Client,
    id_token: &str,
    client_id: &str,
    nonce: Option<&str>,
) -> Result<Claims> {
    let parts: Vec<&str> = id_token.split('.').collect();
    if parts.len() != 3 {
        return Err(CoreError::Engine(
            "llm",
            "ID-токен ChatGPT повреждён".into(),
        ));
    }
    let header: Value = decode_json(parts[0])?;
    let claims: Value = decode_json(parts[1])?;
    let signature = URL_SAFE_NO_PAD
        .decode(parts[2])
        .map_err(|_| CoreError::Engine("llm", "подпись ID-токена повреждена".into()))?;
    if header.get("alg").and_then(Value::as_str) != Some("RS256") {
        return Err(CoreError::Engine(
            "llm",
            "ID-токен подписан неподдерживаемым алгоритмом".into(),
        ));
    }

    validate_claims(&claims, client_id, nonce, now())?;

    let key = jwks_key(client, header.get("kid").and_then(Value::as_str)).await?;
    let components = RsaPublicKeyComponents {
        n: key.0.as_slice(),
        e: key.1.as_slice(),
    };
    let message = format!("{}.{}", parts[0], parts[1]);
    components
        .verify(&RSA_PKCS1_2048_8192_SHA256, message.as_bytes(), &signature)
        .map_err(|_| CoreError::Engine("llm", "подпись ID-токена ChatGPT неверна".into()))?;

    Ok(Claims {
        subject: claims
            .get("sub")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        email: claims
            .get("email")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    })
}

fn validate_claims(claims: &Value, client_id: &str, nonce: Option<&str>, now: u64) -> Result<()> {
    let issuer = claims.get("iss").and_then(Value::as_str);
    if issuer != Some(ISSUER) {
        return Err(CoreError::Engine("llm", "ID-токен выдан не OpenAI".into()));
    }
    let audience_ok = match claims.get("aud") {
        Some(Value::String(audience)) => audience == client_id,
        Some(Value::Array(audiences)) => audiences
            .iter()
            .any(|audience| audience.as_str() == Some(client_id)),
        _ => false,
    };
    if !audience_ok {
        return Err(CoreError::Engine(
            "llm",
            "ID-токен выдан другому клиенту".into(),
        ));
    }
    if let Some(nonce) = nonce {
        if claims.get("nonce").and_then(Value::as_str) != Some(nonce) {
            return Err(CoreError::Engine(
                "llm",
                "ID-токен относится к другому входу".into(),
            ));
        }
    }
    let expires = claims.get("exp").and_then(Value::as_u64).unwrap_or(0);
    if expires <= now {
        return Err(CoreError::Engine("llm", "ID-токен уже истёк".into()));
    }
    if claims
        .get("sub")
        .and_then(Value::as_str)
        .unwrap_or("")
        .is_empty()
    {
        return Err(CoreError::Engine("llm", "ID-токен без пользователя".into()));
    }
    Ok(())
}

/// Найти ключ JWKS по `kid`; возвращает (n, e).
async fn jwks_key(client: &reqwest::Client, kid: Option<&str>) -> Result<(Vec<u8>, Vec<u8>)> {
    let response = client
        .get(JWKS_URL)
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(redact_http)?;
    if !response.status().is_success() {
        return Err(CoreError::Engine(
            "llm",
            format!("ключи OpenAI недоступны (HTTP {})", response.status()),
        ));
    }
    let value: Value = response.json().await.map_err(redact_http)?;
    let keys = value
        .get("keys")
        .and_then(Value::as_array)
        .ok_or_else(|| CoreError::Engine("llm", "OpenAI не вернул JWKS".into()))?;
    let key = keys
        .iter()
        .find(|key| kid.is_none() || key.get("kid").and_then(Value::as_str) == kid)
        .ok_or_else(|| CoreError::Engine("llm", "подходящий ключ OpenAI не найден".into()))?;
    let n = decode_component(key.get("n"))?;
    let e = decode_component(key.get("e"))?;
    Ok((n, e))
}

fn decode_component(value: Option<&Value>) -> Result<Vec<u8>> {
    let encoded = value
        .and_then(Value::as_str)
        .ok_or_else(|| CoreError::Engine("llm", "неполный ключ OpenAI".into()))?;
    URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| CoreError::Engine("llm", "ключ OpenAI повреждён".into()))
}

fn decode_json(part: &str) -> Result<Value> {
    let bytes = URL_SAFE_NO_PAD
        .decode(part)
        .map_err(|_| CoreError::Engine("llm", "ID-токен ChatGPT повреждён".into()))?;
    serde_json::from_slice(&bytes)
        .map_err(|err| CoreError::Engine("llm", format!("ID-токен ChatGPT: {err}")))
}

/// Действующий access-токен; при необходимости обновляет его.
pub async fn access_token(connection: &LlmConnection) -> Result<String> {
    let client = http_client();
    access_token_with_client(&client, connection).await
}

/// Действующий access-токен с переиспользованием HTTP-пула.
pub async fn access_token_with_client(
    client: &reqwest::Client,
    connection: &LlmConnection,
) -> Result<String> {
    let name = secret_name(connection);
    let tokens = load_tokens_async(&name).await?;
    if tokens.expires_at > now() + 60 {
        return Ok(tokens.access_token);
    }
    Ok(refresh_locked(client, &name, false).await?.access_token)
}

/// Принудительно обновить токен (после 401) и вернуть обновлённые токены.
async fn refresh_locked(client: &reqwest::Client, name: &str, force: bool) -> Result<Tokens> {
    let _guard = refresh_guard().await?;
    let mut tokens = load_tokens_async(name).await?;
    if !force && tokens.expires_at > now() + 60 {
        return Ok(tokens);
    }

    let body = form(&[
        ("grant_type", "refresh_token"),
        ("client_id", &tokens.client_id),
        ("refresh_token", &tokens.refresh_token),
        ("resource", RESOURCE),
    ]);
    let response = token_request(client, body).await?;
    tokens.access_token = response.access_token;
    if let Some(refresh) = response.refresh_token {
        tokens.refresh_token = refresh;
    }
    if let Some(id_token) = response.id_token {
        let claims = validate_id_token_with(client, &id_token, &tokens.client_id, None).await?;
        if claims.subject != tokens.subject {
            return Err(CoreError::Engine(
                "llm",
                "обновлённый ID-токен относится к другому аккаунту".into(),
            ));
        }
        tokens.id_token = id_token;
    }
    if let Some(scope) = response.scope {
        tokens.scopes = split_scopes(&scope);
    }
    tokens.expires_at = now() + response.expires_in.unwrap_or(3600);
    if !tokens.has_plan_scope() {
        return Err(CoreError::Engine(
            "llm",
            "ChatGPT plan usage больше не разрешён для аккаунта".into(),
        ));
    }
    save_tokens_async(name, &tokens).await?;
    Ok(tokens)
}

#[cfg(unix)]
async fn refresh_guard() -> Result<InstanceGuard> {
    let path = refresh_lock_path();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        match InstanceGuard::try_acquire(&path) {
            Ok(Some(guard)) => return Ok(guard),
            Ok(None) => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(CoreError::Engine(
                        "llm",
                        "не удалось обновить токен ChatGPT: занято другим процессом".into(),
                    ));
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(err) => {
                return Err(CoreError::Engine(
                    "llm",
                    format!("не удалось заблокировать обновление токена: {err}"),
                ));
            }
        }
    }
}

#[cfg(not(unix))]
async fn refresh_guard() -> Result<tokio::sync::MutexGuard<'static, ()>> {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    let lock = LOCK.get_or_init(|| tokio::sync::Mutex::new(()));
    Ok(lock.lock().await)
}

#[cfg(unix)]
fn refresh_lock_path() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(REFRESH_LOCK)
}

/// Перевести текст через Responses API.
pub async fn translate(
    connection: &LlmConnection,
    config: &LlmSection,
    request: &Request,
) -> Result<String> {
    let client = http_client();
    let cache = Mutex::new(None);
    translate_cached(&client, &cache, connection, config, request).await
}

/// Перевести текст через Responses API с общим HTTP-пулом и кэшем токенов в памяти.
///
/// Избавляет горячий путь от повторных TLS-рукопожатий и обращений к keyring
/// (D-Bus) на каждый хоткей. Кэш сбрасывается при истечении токена и на 401.
pub(crate) async fn translate_cached(
    client: &reqwest::Client,
    cache: &Mutex<Option<Tokens>>,
    connection: &LlmConnection,
    config: &LlmSection,
    request: &Request,
) -> Result<String> {
    let name = secret_name(connection);
    let mut forced = false;
    loop {
        let token = if forced {
            let refreshed = refresh_locked(client, &name, true).await?;
            let access = refreshed.access_token.clone();
            if let Ok(mut guard) = cache.lock() {
                *guard = Some(refreshed);
            }
            access
        } else {
            cached_access_token(client, cache, &name).await?
        };
        match responses(client, &token, connection, config, request).await {
            Ok(text) => return Ok(text),
            Err(error) if !forced && is_unauthorized(&error) => {
                if let Ok(mut guard) = cache.lock() {
                    *guard = None;
                }
                forced = true;
            }
            Err(error) => return Err(error),
        }
    }
}

async fn cached_access_token(
    client: &reqwest::Client,
    cache: &Mutex<Option<Tokens>>,
    name: &str,
) -> Result<String> {
    if let Ok(guard) = cache.lock() {
        if let Some(tokens) = guard.as_ref() {
            if tokens.expires_at > now() + 60 {
                return Ok(tokens.access_token.clone());
            }
        }
    }
    let loaded = load_tokens_async(name).await?;
    let fresh = if loaded.expires_at > now() + 60 {
        loaded
    } else {
        refresh_locked(client, name, false).await?
    };
    let access = fresh.access_token.clone();
    if let Ok(mut guard) = cache.lock() {
        *guard = Some(fresh);
    }
    Ok(access)
}

fn responses_body(connection: &LlmConnection, config: &LlmSection, request: &Request) -> Value {
    json!({
        "model": connection.model,
        "instructions": crate::engine::llm::instructions(
            config,
            request.from.code(),
            request.to.code(),
        ),
        "input": [{ "role": "user", "content": request.text }],
        "store": false,
        "stream": true,
    })
}

async fn responses(
    client: &reqwest::Client,
    token: &str,
    connection: &LlmConnection,
    config: &LlmSection,
    request: &Request,
) -> Result<String> {
    let body = responses_body(connection, config, request);
    let response = client
        .post(RESPONSES_URL)
        .bearer_auth(token)
        .json(&body)
        .send()
        .await
        .map_err(redact_http)?;
    let status = response.status();
    let text = response.text().await.map_err(redact_http)?;
    if !status.is_success() {
        return Err(response_error(status, &text));
    }
    parse_sse(&text)
}

fn is_unauthorized(error: &CoreError) -> bool {
    matches!(error, CoreError::Engine("llm", message) if message.contains("HTTP 401"))
}

fn response_error(status: reqwest::StatusCode, body: &str) -> CoreError {
    let code = serde_json::from_str::<Value>(body).ok().and_then(|value| {
        value
            .get("error")
            .and_then(|error| {
                error
                    .get("code")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .or_else(|| {
                value
                    .get("detail")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
    });
    let reason = match code.as_deref() {
        Some("subscription_sharing_usage_limit_exceeded") => {
            "лимит ChatGPT исчерпан — откройте chatgpt.com/settings/usage"
        }
        Some("subscription_sharing_user_not_eligible") => {
            "ChatGPT plan usage недоступен для этого аккаунта"
        }
        Some("subscription_sharing_usage_unavailable") => {
            "использование ChatGPT временно недоступно, повторите позже"
        }
        Some("subscription_sharing_route_not_supported") => {
            "этот запрос не разрешён для ChatGPT plan usage"
        }
        Some("subscription_sharing_unsupported_capability") => {
            "модель или параметр не поддерживаются для ChatGPT plan usage"
        }
        Some(other) => other,
        None => "запрос к ChatGPT отклонён",
    };
    CoreError::Engine("llm", format!("HTTP {status} — {reason}"))
}

/// Текст из финального события, если провайдер не присылал deltas.
fn completed_text(event: &Value) -> Option<String> {
    let output = event
        .get("response")
        .and_then(|response| response.get("output"))
        .and_then(Value::as_array)?;
    let mut text = String::new();
    for item in output {
        let Some(parts) = item.get("content").and_then(Value::as_array) else {
            continue;
        };
        for part in parts {
            if part.get("type").and_then(Value::as_str) == Some("output_text") {
                if let Some(value) = part.get("text").and_then(Value::as_str) {
                    text.push_str(value);
                }
            }
        }
    }
    (!text.is_empty()).then_some(text)
}

/// Разобрать SSE Responses API. Успех — только после `response.completed`.
fn parse_sse(text: &str) -> Result<String> {
    let mut output = String::new();
    let mut completed = false;
    for line in text.lines() {
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            continue;
        }
        let Ok(event) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        match event.get("type").and_then(Value::as_str) {
            Some("response.output_text.delta") => {
                if let Some(delta) = event.get("delta").and_then(Value::as_str) {
                    output.push_str(delta);
                }
            }
            Some("response.completed") => {
                completed = true;
                if output.is_empty() {
                    if let Some(text) = completed_text(&event) {
                        output.push_str(&text);
                    }
                }
            }
            Some("response.failed") => {
                let code = event
                    .get("response")
                    .and_then(|response| response.get("error"))
                    .and_then(|error| error.get("code"))
                    .and_then(Value::as_str)
                    .unwrap_or("unknown_error");
                let reason = match code {
                    "subscription_sharing_usage_limit_exceeded" => {
                        "лимит ChatGPT исчерпан — откройте chatgpt.com/settings/usage"
                    }
                    "subscription_sharing_usage_unavailable" => {
                        "использование ChatGPT временно недоступно"
                    }
                    "subscription_sharing_user_not_eligible" => {
                        "ChatGPT plan usage недоступен для аккаунта"
                    }
                    other => other,
                };
                return Err(CoreError::Engine(
                    "llm",
                    format!("ChatGPT не завершил ответ: {reason}"),
                ));
            }
            Some("response.incomplete") => {
                return Err(CoreError::Engine(
                    "llm",
                    "ответ ChatGPT неполный и не будет вставлен".into(),
                ));
            }
            Some("error") => {
                return Err(CoreError::Engine("llm", "ошибка потока ChatGPT".into()));
            }
            _ => {}
        }
    }
    if !completed {
        return Err(CoreError::Engine(
            "llm",
            "поток ChatGPT завершился без response.completed".into(),
        ));
    }
    if output.trim().is_empty() {
        return Err(CoreError::Engine("llm", "пустой ответ ChatGPT".into()));
    }
    Ok(output)
}

/// Каталог моделей аккаунта. Используется интерфейсом через access_token.
pub async fn models(token: &str) -> Result<Vec<crate::models::ModelInfo>> {
    let client = http_client();
    models_with_client(&client, token).await
}

/// То же с готовым HTTP-клиентом.
pub async fn models_with_client(
    client: &reqwest::Client,
    token: &str,
) -> Result<Vec<crate::models::ModelInfo>> {
    let response = client
        .get(MODELS_URL)
        .bearer_auth(token)
        .send()
        .await
        .map_err(redact_http)?;
    let status = response.status();
    let text = response.text().await.map_err(redact_http)?;
    if !status.is_success() {
        return Err(response_error(status, &text));
    }
    let value: Value = serde_json::from_str(&text)
        .map_err(|err| CoreError::Engine("llm", format!("каталог ChatGPT: {err}")))?;
    Ok(crate::models::parse_account_models(&value))
}

pub fn save_tokens(name: &str, tokens: &Tokens) -> Result<()> {
    let json = serde_json::to_string(tokens)?;
    crate::secrets::set(name, &json)
}

/// Удалить локальную запись входа (при удалении подключения).
pub fn delete_tokens(name: &str) -> Result<()> {
    crate::secrets::delete(name)
}

pub fn load_tokens(name: &str) -> Result<Tokens> {
    let json = crate::secrets::get(name).ok_or_else(|| {
        CoreError::Engine(
            "llm",
            "нет сохранённого входа ChatGPT — войдите снова".into(),
        )
    })?;
    serde_json::from_str(&json)
        .map_err(|_| CoreError::Engine("llm", "сохранённый вход ChatGPT повреждён".into()))
}

async fn load_tokens_async(name: &str) -> Result<Tokens> {
    let name = name.to_string();
    tokio::task::spawn_blocking(move || load_tokens(&name))
        .await
        .map_err(|err| CoreError::Engine("llm", format!("ошибка чтения входа: {err}")))?
}

async fn save_tokens_async(name: &str, tokens: &Tokens) -> Result<()> {
    let name = name.to_string();
    let tokens = tokens.clone();
    tokio::task::spawn_blocking(move || save_tokens(&name, &tokens))
        .await
        .map_err(|err| CoreError::Engine("llm", format!("ошибка сохранения входа: {err}")))?
}

fn secret_name(connection: &LlmConnection) -> String {
    let name = connection.api_key_env.trim();
    if name.is_empty() {
        format!("chatgpt:{}", connection.label.trim())
    } else {
        name.to_string()
    }
}

fn host_id() -> Result<String> {
    if let Some(value) = crate::secrets::get(HOST_KEY) {
        if value.starts_with("urn:uuid:") {
            return Ok(value);
        }
    }
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|err| CoreError::Engine("llm", format!("нет источника случайности: {err}")))?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let id = format!(
        "urn:uuid:{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    );
    crate::secrets::set(HOST_KEY, &id)?;
    Ok(id)
}

fn random_token(bytes: usize) -> Result<String> {
    let mut buffer = vec![0u8; bytes];
    getrandom::fill(&mut buffer)
        .map_err(|err| CoreError::Engine("llm", format!("нет источника случайности: {err}")))?;
    Ok(URL_SAFE_NO_PAD.encode(buffer))
}

fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn split_scopes(scope: &str) -> Vec<String> {
    scope
        .split_whitespace()
        .map(str::to_string)
        .filter(|scope| !scope.is_empty())
        .collect()
}

fn form(pairs: &[(&str, &str)]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in pairs {
        serializer.append_pair(key, value);
    }
    serializer.finish()
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_matches_the_rfc_example() {
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn authorization_url_carries_required_parameters() {
        let url = authorization_url(
            None,
            "urn:uuid:host",
            "http://127.0.0.1:1455/auth/callback",
            "state-value",
            "nonce-value",
            "challenge-value",
        )
        .unwrap();
        let params: std::collections::HashMap<String, String> =
            url.query_pairs().into_owned().collect();
        assert_eq!(params["client_id"], DYNAMIC_CLIENT);
        assert_eq!(params["agent_name_hint"], "puptr");
        assert_eq!(params["ext_agent_host_id"], "urn:uuid:host");
        assert_eq!(
            params["redirect_uri"],
            "http://127.0.0.1:1455/auth/callback"
        );
        assert_eq!(params["scope"], SCOPE);
        assert_eq!(params["resource"], RESOURCE);
        assert_eq!(params["state"], "state-value");
        assert_eq!(params["nonce"], "nonce-value");
        assert_eq!(params["code_challenge_method"], "S256");
        assert_eq!(params["code_challenge"], "challenge-value");

        let returning = authorization_url(
            Some("oaiapp_test"),
            "urn:uuid:host",
            "http://127.0.0.1:1455/auth/callback",
            "s",
            "n",
            "c",
        )
        .unwrap();
        let returning: std::collections::HashMap<String, String> =
            returning.query_pairs().into_owned().collect();
        assert_eq!(returning["client_id"], "oaiapp_test");
        assert!(!returning.contains_key("agent_name_hint"));
    }

    #[test]
    fn claims_require_issuer_audience_nonce_and_expiry() {
        let now = 1_000;
        let good = json!({
            "iss": ISSUER,
            "aud": ["oaiapp_test"],
            "nonce": "n",
            "exp": 2_000,
            "sub": "user"
        });
        assert!(validate_claims(&good, "oaiapp_test", Some("n"), now).is_ok());
        assert!(validate_claims(&good, "other", Some("n"), now).is_err());
        assert!(validate_claims(&good, "oaiapp_test", Some("x"), now).is_err());
        // При обновлении сессии nonce уже нет, но остальные проверки остаются.
        assert!(validate_claims(&good, "oaiapp_test", None, now).is_ok());
        let expired = json!({
            "iss": ISSUER,
            "aud": "oaiapp_test",
            "nonce": "n",
            "exp": 500,
            "sub": "user"
        });
        assert!(validate_claims(&expired, "oaiapp_test", Some("n"), now).is_err());
    }

    #[tokio::test]
    async fn unsigned_or_foreign_tokens_are_rejected() {
        // Валидные остальные claims не должны маскировать проверку alg/iss.
        // Оба отказа обязаны произойти до обращения к внешнему JWKS.
        for (alg, issuer) in [("none", ISSUER), ("RS256", "https://attacker.invalid")] {
            let token = format!(
                "{}.{}.{}",
                URL_SAFE_NO_PAD.encode(json!({"alg": alg}).to_string()),
                URL_SAFE_NO_PAD.encode(
                    json!({
                        "iss": issuer,
                        "aud": "audit-client",
                        "nonce": "audit-nonce",
                        "exp": now() + 3600,
                        "sub": "audit-user",
                    })
                    .to_string()
                ),
                URL_SAFE_NO_PAD.encode(b"signature")
            );
            let client = http_client();
            let error = tokio::time::timeout(
                Duration::from_secs(1),
                validate_id_token_with(&client, &token, "audit-client", Some("audit-nonce")),
            )
            .await
            .expect("недоверенный токен отклоняется до сети")
            .err()
            .expect("валидатор не должен принимать токен")
            .to_string();
            assert!(
                error.contains(if alg == "none" {
                    "алгоритмом"
                } else {
                    "не OpenAI"
                }),
                "{error}"
            );
        }
    }

    #[test]
    fn responses_body_uses_required_streaming_fields_only() {
        let config = LlmSection {
            prompt: "Добавляй уместные эмодзи.".into(),
            ..LlmSection::default()
        };
        let mut connection =
            LlmConnection::from_preset(crate::config::provider_preset("chatgpt").unwrap());
        connection.model = "gpt-6.1-sol".into();
        let request = Request::new(
            "Привет",
            crate::lang::Lang::new("ru"),
            crate::lang::Lang::new("en"),
        );
        let body = responses_body(&connection, &config, &request);

        assert_eq!(body["model"], "gpt-6.1-sol");
        assert_eq!(body["store"], false);
        assert_eq!(body["stream"], true);
        assert!(body.get("temperature").is_none());
        assert!(body.get("max_tokens").is_none());
        assert!(body.get("max_output_tokens").is_none());
        let instructions = body["instructions"].as_str().unwrap();
        assert!(instructions.contains("«en»"));
        assert!(instructions.contains("Добавляй уместные эмодзи."));
    }

    #[test]
    fn parses_sse_only_after_completed() {
        let ok = concat!(
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"При\"}\n\n",
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"вет\"}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{}}\n\n"
        );
        assert_eq!(parse_sse(ok).unwrap(), "Привет");

        let fallback = concat!(
            "data: {\"type\":\"response.completed\",\"response\":{\"output\":[",
            "{\"content\":[{\"type\":\"output_text\",\"text\":\"Готово\"}]}]}}\n\n"
        );
        assert_eq!(parse_sse(fallback).unwrap(), "Готово");

        let truncated = "data: {\"type\":\"response.output_text.delta\",\"delta\":\"При\"}\n\n";
        assert!(parse_sse(truncated).is_err());

        let failed = "data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"subscription_sharing_usage_limit_exceeded\"}}}\n\n";
        let error = parse_sse(failed).unwrap_err().to_string();
        assert!(error.contains("лимит"), "{error}");
    }

    #[test]
    fn token_error_does_not_leak_body() {
        let error = token_error(
            reqwest::StatusCode::BAD_REQUEST,
            r#"{"error":"invalid_grant","secret":"do-not-leak"}"#,
        )
        .to_string();
        assert!(error.contains("код авторизации"), "{error}");
        assert!(!error.contains("do-not-leak"), "{error}");
    }

    #[test]
    fn plan_scope_is_required() {
        let tokens = Tokens {
            email: String::new(),
            subject: String::new(),
            client_id: String::new(),
            id_token: String::new(),
            access_token: String::new(),
            refresh_token: String::new(),
            scopes: vec!["openid".into()],
            expires_at: 0,
        };
        assert!(!tokens.has_plan_scope());
        let with_plan = Tokens {
            scopes: vec![PLAN_SCOPE.into()],
            ..tokens
        };
        assert!(with_plan.has_plan_scope());
    }
}
