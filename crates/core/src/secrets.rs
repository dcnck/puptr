//! Ключи API в системном хранилище секретов.
//!
//! Ключ никогда не попадает в `config.toml`, в git или в бэкапы: он лежит
//! в системном «сейфе». На Linux это Secret Service (`gnome-keyring`,
//! KWallet), на Windows — Credential Manager. Различия берёт на себя крейт
//! `keyring`, поэтому наш код одинаков на всех платформах.
//!
//! Все функции терпимы к отсутствию хранилища: если сейф недоступен,
//! [`get`] вернёт `None`, а [`set`] — понятную ошибку.

use crate::error::{CoreError, Result};

/// Имя службы в хранилище — под ним лежат все наши секреты.
const SERVICE: &str = "puptr";

/// Прочитать секрет. `None` — если его нет или хранилище недоступно.
pub fn get(name: &str) -> Option<String> {
    let entry = keyring::Entry::new(SERVICE, name).ok()?;
    // «Нет записи» и «сейф недоступен» — это не ошибка, просто `None`.
    entry.get_password().ok()
}

/// Есть ли секрет (значение наружу не отдаём).
pub fn has(name: &str) -> bool {
    get(name).is_some()
}

/// Сохранить секрет.
pub fn set(name: &str, value: &str) -> Result<()> {
    if value.trim().is_empty() {
        return Err(CoreError::Keyring("пустое значение ключа".into()));
    }
    let entry =
        keyring::Entry::new(SERVICE, name).map_err(|err| CoreError::Keyring(format!("{err}")))?;
    entry
        .set_password(value)
        .map_err(|err| CoreError::Keyring(format!("не удалось сохранить: {err}")))?;
    Ok(())
}

/// Удалить секрет.
pub fn delete(name: &str) -> Result<()> {
    let entry =
        keyring::Entry::new(SERVICE, name).map_err(|err| CoreError::Keyring(format!("{err}")))?;
    delete_result(entry.delete_credential())
}

/// Отсутствие записи — не ошибка, а недоступное хранилище — ошибка.
fn delete_result(result: keyring::Result<()>) -> Result<()> {
    match result {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(err) => Err(CoreError::Keyring(format!(
            "не удалось удалить ключ: {err}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_secret_is_not_an_error() {
        // Ключа с таким именем точно нет.
        assert!(get("PUPUTR_TEST_SECRET_THAT_DOES_NOT_EXIST").is_none());
        assert!(!has("PUPUTR_TEST_SECRET_THAT_DOES_NOT_EXIST"));
    }

    #[test]
    fn empty_value_is_rejected() {
        assert!(set("PUPUTR_TEST_EMPTY", "   ").is_err());
    }

    #[test]
    fn delete_distinguishes_missing_entry_from_broken_store() {
        assert!(delete_result(Ok(())).is_ok());
        assert!(delete_result(Err(keyring::Error::NoEntry)).is_ok());
        let broken = keyring::Error::NoDefaultStore;
        assert!(delete_result(Err(broken)).is_err());
    }
}
