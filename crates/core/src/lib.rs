//! # puptr-core — ядро
//!
//! Вся «умная» логика, не зависящая ни от операционной системы, ни от
//! интерфейса. Собирается и тестируется обычными unit-тестами без графики
//! и окон.
//!
//! * [`lang`]    — определение языка текста по компактным языковым пакетам.
//! * [`langpacks`] — установка, удаление и загрузка языковых пакетов (`.lp`).
//! * [`engine`]  — провайдеры перевода за общим трейтом [`Engine`].
//! * [`config`]  — схема `config.toml` и её загрузка/сохранение.
//! * [`cache`]   — LRU-кэш переводов (повтор — мгновенно).
//!
//! Всё платформенное (выделение, буфер, ввод, курсор) живёт в `puptr-platform`.

use std::time::Duration;

/// Общий бюджет попыток перевода. Живёт в корне ядра, чтобы IPC и движки
/// пользовались одним значением без зависимости `ipc` от `reqwest`.
pub const TRANSLATION_TIMEOUT: Duration = Duration::from_secs(70);

#[cfg(feature = "network")]
pub mod cache;
#[cfg(feature = "network")]
pub mod chatgpt;
pub mod config;
#[cfg(feature = "network")]
pub mod credentials;
#[cfg(feature = "network")]
pub mod engine;
pub mod error;
#[cfg(unix)]
pub mod instance;
#[cfg(all(unix, feature = "ipc"))]
pub mod ipc;
pub mod lang;
pub mod langpacks;
#[cfg(feature = "network")]
pub mod models;
#[cfg(feature = "network")]
pub mod secrets;
#[cfg(feature = "network")]
pub mod update;

#[cfg(feature = "network")]
pub use engine::{Engine, Registry, Request};
pub use error::{CoreError, Result};
#[cfg(all(unix, feature = "ipc"))]
pub use ipc::{Req, Resp};
#[cfg(feature = "detect")]
pub use lang::Detector;
pub use lang::{Lang, is_supported_language, languages};
