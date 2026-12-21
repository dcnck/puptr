//! Протокол общения клиента с демоном.
//!
//! Обмен идёт по Unix-сокету (`$XDG_RUNTIME_DIR/puptr.sock`). Сообщения —
//! это JSON, но не «строка на строку» (переводы содержат переносы строк),
//! а **кадры с префиксом длины**: 4 байта длины (big-endian) + сам JSON.
//!
//! Зачем демон вообще: он держит тёплые HTTP-соединения и кэш, поэтому
//! клиент в горячем пути лишь передаёт текст и получает готовый перевод.

use std::path::PathBuf;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

use crate::error::Result;

pub const MAX_FRAME_BYTES: usize = 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_millis(500);
// Общий сетевой бюджет плюс запас на детектор и локальную передачу результата.
const REQUEST_TIMEOUT: Duration = crate::TRANSLATION_TIMEOUT.saturating_add(Duration::from_secs(5));

fn checked_len(len: usize) -> std::io::Result<usize> {
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "недопустимый размер сообщения IPC",
        ));
    }
    Ok(len)
}

fn timed_out() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::TimedOut, "демон не ответил вовремя")
}

/// Запрос от клиента к демону.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Req {
    /// Проверка, что демон жив.
    Ping,
    /// Перевести текст.
    Translate {
        text: String,
        /// Язык-источник (`"auto"` — определить на стороне движка).
        from: String,
        to: String,
        /// Конкретный движок; `None` — взять порядок из конфига.
        #[serde(default)]
        engine: Option<String>,
    },
    /// Определить язык текста (делает демон: модели языка живут в нём).
    Detect { text: String },
    /// Умный перевод: демон сам решает направление по языку текста.
    Smart { text: String },
    /// Повторный хоткей: только краткоживущий кэш, никогда сеть.
    Recall { token: String },
}

/// Ответ демона.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Resp {
    /// Ответ на [`Req::Ping`].
    Pong {
        /// Версия демона. Пустая строка — у старой сборки, которая ещё не
        /// умела сообщать версию (тогда клиент советует перезапуск).
        #[serde(default)]
        version: String,
    },
    /// Успешный перевод.
    Ok {
        text: String,
        /// Движок, который реально ответил (с учётом фолбэка).
        #[serde(default)]
        engine: String,
    },
    /// Результат [`Req::Detect`].
    Detected {
        /// Код языка (ISO 639-1) или `None`, если не определился.
        lang: Option<String>,
        /// Текст написан на родном языке пользователя.
        native: bool,
    },
    /// Результат [`Req::Smart`].
    Smart {
        /// Готовый перевод.
        translated: String,
        /// Родной язык распознан достаточно уверенно для автовставки.
        /// Неоднозначный текст переводится, но показывается облачком.
        native: bool,
        /// Язык, на который перевели.
        target: String,
        /// Определённый язык-источник (код), если удалось.
        #[serde(default)]
        source: Option<String>,
        /// Движок, который реально ответил.
        #[serde(default)]
        engine: String,
        #[serde(default)]
        recall_token: Option<String>,
    },
    CacheMiss,
    /// Ошибка (человекочитаемое сообщение).
    Error {
        message: String,
    },
}

/// Путь к сокету демона.
pub fn socket_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    dir.join("puptr.sock")
}

/// Записать кадр: длина (4 байта BE) + JSON.
pub async fn write_frame<T: Serialize>(stream: &mut UnixStream, value: &T) -> Result<()> {
    let payload = serde_json::to_vec(value)?;
    checked_len(payload.len())?;
    let len = u32::try_from(payload.len()).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "сообщение слишком велико")
    })?;
    stream.write_all(&len.to_be_bytes()).await?;
    stream.write_all(&payload).await?;
    stream.flush().await?;
    Ok(())
}

/// Прочитать кадр, записанный [`write_frame`].
pub async fn read_frame<T: DeserializeOwned>(stream: &mut UnixStream) -> Result<T> {
    let mut len_buf = [0u8; 4];
    stream.read_exact(&mut len_buf).await?;
    let len = checked_len(u32::from_be_bytes(len_buf) as usize)?;
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf).await?;
    Ok(serde_json::from_slice(&buf)?)
}

/// Обратиться к демону: подключиться, отправить запрос, получить ответ.
pub async fn call(req: Req) -> Result<Resp> {
    let mut stream = connect().await?;
    exchange(&mut stream, &req).await
}

/// Подключение отделено от отправки: только его можно безопасно повторять.
pub async fn connect() -> Result<UnixStream> {
    Ok(
        tokio::time::timeout(CONNECT_TIMEOUT, UnixStream::connect(socket_path()))
            .await
            .map_err(|_| timed_out())??,
    )
}

pub async fn exchange(stream: &mut UnixStream, req: &Req) -> Result<Resp> {
    let timeout = if matches!(req, Req::Ping | Req::Recall { .. }) {
        Duration::from_secs(2)
    } else {
        REQUEST_TIMEOUT
    };
    exchange_with_timeout(stream, req, timeout).await
}

async fn exchange_with_timeout(
    stream: &mut UnixStream,
    req: &Req,
    timeout: Duration,
) -> Result<Resp> {
    tokio::time::timeout(timeout, async {
        write_frame(stream, req).await?;
        read_frame(stream).await
    })
    .await
    .map_err(|_| timed_out())?
}

/// То же, что [`call`], но **синхронно** — для процессов без async-рантайма
/// (например, облачка, у которого свой цикл событий Wayland).
pub fn call_blocking(req: Req) -> Result<Resp> {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream as BlockingStream;

    let mut stream = BlockingStream::connect(socket_path())?;
    stream.set_read_timeout(Some(REQUEST_TIMEOUT))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;

    let payload = serde_json::to_vec(&req)?;
    checked_len(payload.len())?;
    let len = u32::try_from(payload.len()).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "сообщение слишком велико")
    })?;
    stream.write_all(&len.to_be_bytes())?;
    stream.write_all(&payload)?;
    stream.flush()?;

    let mut len_buf = [0u8; 4];
    stream.read_exact(&mut len_buf)?;
    let len = checked_len(u32::from_be_bytes(len_buf) as usize)?;
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf)?;
    Ok(serde_json::from_slice(&buf)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn framing_roundtrip() {
        let (mut a, mut b) = UnixStream::pair().unwrap();
        let req = Req::Translate {
            text: "привет\nмир".into(),
            from: "auto".into(),
            to: "en".into(),
            engine: None,
        };
        let sent = req.clone();

        let writer = tokio::spawn(async move {
            write_frame(&mut a, &sent).await.unwrap();
        });

        let got: Req = read_frame(&mut b).await.unwrap();
        writer.await.unwrap();

        match got {
            Req::Translate { text, .. } => assert_eq!(text, "привет\nмир"),
            _ => panic!("ожидался Translate"),
        }
    }

    #[tokio::test]
    async fn response_roundtrip() {
        let (mut a, mut b) = UnixStream::pair().unwrap();
        let writer = tokio::spawn(async move {
            write_frame(
                &mut a,
                &Resp::Error {
                    message: "нет сети".into(),
                },
            )
            .await
            .unwrap();
        });
        let got: Resp = read_frame(&mut b).await.unwrap();
        writer.await.unwrap();
        match got {
            Resp::Error { message } => assert_eq!(message, "нет сети"),
            _ => panic!("ожидался Error"),
        }
    }

    #[test]
    fn socket_path_ends_with_name() {
        assert!(socket_path().ends_with("puptr.sock"));
    }

    #[tokio::test]
    async fn rejects_oversized_frame_before_allocating_payload() {
        let (mut sender, mut receiver) = UnixStream::pair().unwrap();
        sender.write_all(&u32::MAX.to_be_bytes()).await.unwrap();
        let result: Result<Req> = read_frame(&mut receiver).await;
        assert!(matches!(result, Err(crate::CoreError::Io(err))
            if err.kind() == std::io::ErrorKind::InvalidData));
    }

    #[test]
    fn frame_size_is_bounded_in_both_directions() {
        assert!(checked_len(0).is_err());
        assert!(checked_len(MAX_FRAME_BYTES).is_ok());
        assert!(checked_len(MAX_FRAME_BYTES + 1).is_err());
    }

    #[tokio::test]
    async fn unresponsive_peer_has_a_deadline() {
        let (mut client, _server) = UnixStream::pair().unwrap();
        let result =
            exchange_with_timeout(&mut client, &Req::Ping, Duration::from_millis(20)).await;
        assert!(matches!(result, Err(crate::CoreError::Io(err))
            if err.kind() == std::io::ErrorKind::TimedOut));
    }
}
