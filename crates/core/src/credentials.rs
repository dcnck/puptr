//! Разрешение ключа API для подключения.
//!
//! Вынесено из движка: тот же ключ нужен каталогу моделей, поэтому правила
//! поиска должны быть одни. Порядок: переменная окружения → системное
//! хранилище секретов → для локальных адресов ключ не обязателен.

use crate::config::{AuthMethod, LlmConnection};
use crate::error::{CoreError, Result};

/// Локальный ли адрес. Локальным моделям (Ollama, LM Studio) ключ не нужен.
pub fn is_local(base_url: &str) -> bool {
    // Разбираем именно URL: логин и пароль до `@` не должны выдавать
    // удалённый сервер за локальный. Адрес без схемы считаем http.
    let candidate = if base_url.contains("://") {
        base_url.to_string()
    } else {
        format!("http://{base_url}")
    };
    let Ok(url) = url::Url::parse(&candidate) else {
        return false;
    };
    let Some(host) = url.host() else {
        return false;
    };
    match host {
        // `host_str()` для IPv6 возвращает скобки, поэтому сверяем адрес,
        // а не строку: `[::1]` и `::1` должны вести себя одинаково.
        url::Host::Ipv4(address) => address.is_loopback(),
        url::Host::Ipv6(address) => address.is_loopback(),
        url::Host::Domain(domain) => {
            let domain = domain.trim_end_matches('.');
            matches!(domain, "localhost" | "host.docker.internal") || domain.ends_with(".local")
        }
    }
}

/// Проверить, что два URL относятся к одному origin (scheme + host + port).
///
/// Используется перед подстановкой сохранённого ключа из системного хранилища,
/// чтобы правка `base_url` в настройках не отправила старый ключ на другой хост.
pub fn same_origin(a: &str, b: &str) -> bool {
    let parse = |raw: &str| {
        let trimmed = raw.trim();
        let candidate = if trimmed.contains("://") {
            trimmed.to_string()
        } else {
            format!("http://{trimmed}")
        };
        url::Url::parse(&candidate).ok()
    };
    let (Some(ua), Some(ub)) = (parse(a), parse(b)) else {
        return false;
    };
    let oa = ua.origin();
    let ob = ub.origin();
    oa.is_tuple() && oa == ob
}

/// Найти ключ API для подключения.
///
/// Порядок поиска:
/// 1. **переменная окружения** — удобно для разового запуска и CI;
/// 2. **системное хранилище секретов** — основной способ, ключ не в файлах;
/// 3. для локальных адресов (Ollama, LM Studio) ключ не нужен вовсе.
pub fn resolve_key(connection: &LlmConnection) -> Result<Option<String>> {
    if connection.auth == AuthMethod::None {
        return Ok(None);
    }

    let name = connection.api_key_env.trim();
    let from_env = || {
        std::env::var(name)
            .ok()
            .filter(|value| !value.trim().is_empty())
    };

    if name.is_empty() {
        if is_local(&connection.base_url) {
            return Ok(None);
        }
        return Err(CoreError::Engine(
            "llm",
            format!(
                "у подключения «{}» не указано имя ключа API",
                connection.label
            ),
        ));
    }

    if let Some(value) = from_env() {
        return Ok(Some(value));
    }

    // Явный режим «только окружение» не должен ходить в keyring: так
    // пользователь может гарантировать, что секрет берётся из процесса.
    if connection.auth != AuthMethod::Environment {
        if let Some(value) = crate::secrets::get(name) {
            return Ok(Some(value));
        }
    }

    if is_local(&connection.base_url) {
        return Ok(None);
    }

    Err(CoreError::Engine(
        "llm",
        format!(
            "нет ключа API «{name}» для подключения «{}»: сохраните его \
             командой «puptr key set {name}» или задайте переменную окружения {name}",
            connection.label
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{LlmConnection, LlmSection, provider_preset};

    fn section(preset_id: &str) -> LlmSection {
        let mut section = LlmSection::default();
        let preset = provider_preset(preset_id).expect("пресет существует");
        section
            .connections
            .insert(preset.id.to_string(), LlmConnection::from_preset(preset));
        section.active = preset.id.to_string();
        section
    }

    #[test]
    fn missing_key_is_reported_clearly() {
        let mut config = section("openai");
        config.active_connection_mut().unwrap().api_key_env =
            "PUPUTR_TEST_KEY_THAT_DOES_NOT_EXIST".into();
        let message = resolve_key(config.active_connection().unwrap())
            .unwrap_err()
            .to_string();
        assert!(
            message.contains("PUPUTR_TEST_KEY_THAT_DOES_NOT_EXIST"),
            "{message}"
        );
    }

    #[test]
    fn connection_without_auth_sends_no_key() {
        let mut config = section("openai");
        config.active_connection_mut().unwrap().auth = AuthMethod::None;
        assert!(
            resolve_key(config.active_connection().unwrap())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn local_address_needs_no_key() {
        assert!(is_local("http://localhost:11434/v1"));
        assert!(is_local("http://127.0.0.1:18080/v1"));
        assert!(!is_local("https://api.openai.com/v1"));

        let mut config = section("ollama");
        {
            let connection = config.active_connection_mut().unwrap();
            connection.base_url = "http://localhost:11434/v1".into();
            connection.api_key_env = "PUPUTR_TEST_KEY_THAT_DOES_NOT_EXIST".into();
        }
        assert!(
            resolve_key(config.active_connection().unwrap())
                .unwrap()
                .is_none(),
            "локально ключ не обязателен"
        );
    }

    #[test]
    fn local_address_detection_handles_scheme_and_port() {
        assert!(is_local("http://localhost/v1"));
        assert!(is_local("http://my-box.local:8080/v1"));
        assert!(!is_local("http://example.com/v1"));
        assert!(is_local("http://[::1]:11434/v1"));
        assert!(is_local("http://127.0.0.2:8080/v1"));
        assert!(is_local("http://host.docker.internal:11434/v1"));
    }

    #[test]
    fn userinfo_and_lookalike_hosts_are_not_local() {
        // До `@` — логин, а не сервер. Такое исключение не должно
        // отключать требование ключа для удалённого адреса.
        assert!(!is_local("https://localhost:password@remote.invalid/v1"));
        assert!(!is_local("https://127.0.0.1:password@remote.invalid/v1"));
        assert!(!is_local("https://localhost.attacker.invalid/v1"));
        assert!(!is_local("http://example.local.attacker.invalid/v1"));
    }

    #[test]
    fn same_origin_checks_scheme_host_and_port() {
        assert!(same_origin(
            "https://api.openai.com/v1",
            "https://api.openai.com:443/v2/models"
        ));
        assert!(same_origin(
            "http://127.0.0.1:5000",
            "http://127.0.0.1:5000/translate"
        ));
        assert!(!same_origin(
            "https://api.openai.com/v1",
            "https://evil.example/v1"
        ));
        assert!(!same_origin(
            "https://api.openai.com/v1",
            "http://api.openai.com/v1"
        ));
        assert!(!same_origin(
            "http://127.0.0.1:8080/v1",
            "http://127.0.0.1:8081/v1"
        ));
    }
}
