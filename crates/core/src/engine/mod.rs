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
}
