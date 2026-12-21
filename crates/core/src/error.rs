//! Ошибки ядра.

use thiserror::Error;

/// Единый тип ошибок ядра.
#[derive(Debug, Error)]
pub enum CoreError {
    /// Язык не удалось определить (пустой или неоднозначный текст).
    #[error("не удалось определить язык текста")]
    LanguageUnknown,

    /// Запрошен движок, которого нет в наборе.
    #[error("неизвестный движок: {0}")]
    UnknownEngine(String),

    /// Движок вернул ошибку (сеть, формат ответа, отказ сервиса).
    #[error("движок «{0}»: {1}")]
    Engine(&'static str, String),

    /// Ошибка HTTP-слоя.
    #[cfg(feature = "network")]
    #[error("ошибка сети: {0}")]
    Http(#[from] reqwest::Error),

    /// Ошибка разбора JSON.
    #[error("ошибка разбора JSON: {0}")]
    Json(#[from] serde_json::Error),

    /// Ошибка работы с файлами.
    #[error("ошибка ввода-вывода: {0}")]
    Io(#[from] std::io::Error),

    /// Ошибка чтения TOML.
    #[error("ошибка разбора конфига: {0}")]
    TomlDe(#[from] toml::de::Error),

    /// Ошибка записи TOML.
    #[error("ошибка записи конфига: {0}")]
    TomlSer(#[from] toml::ser::Error),

    /// Ошибка системного хранилища секретов.
    #[error("хранилище секретов: {0}")]
    Keyring(String),
}

/// Укороченный псевдоним результата ядра.
pub type Result<T> = std::result::Result<T, CoreError>;
