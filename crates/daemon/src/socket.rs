//! Сокет принадлежит ровно одному демону; чужой живой сокет не удаляем.

use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use puptr_core::instance::InstanceGuard;
use tokio::net::{UnixListener, UnixStream};

pub struct DaemonSocket {
    pub listener: UnixListener,
    path: PathBuf,
    identity: (u64, u64),
    _guard: InstanceGuard,
}

impl DaemonSocket {
    pub async fn bind(path: &Path) -> Result<Option<Self>> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let Some(guard) = InstanceGuard::try_acquire(&path.with_extension("daemon.lock"))? else {
            return Ok(None);
        };

        let listener = match UnixListener::bind(path) {
            Ok(listener) => listener,
            Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => {
                // Старые версии ещё не держали lock: одного flock недостаточно.
                match tokio::time::timeout(Duration::from_millis(500), UnixStream::connect(path))
                    .await
                {
                    Ok(Ok(_)) => return Ok(None),
                    Ok(Err(err)) if err.kind() == std::io::ErrorKind::ConnectionRefused => {
                        let meta = std::fs::symlink_metadata(path)?;
                        if !meta.file_type().is_socket() {
                            bail!("путь сокета занят не сокетом: {}", path.display());
                        }
                        std::fs::remove_file(path).context("не удалось убрать мёртвый сокет")?;
                    }
                    Ok(Err(err)) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Ok(Err(err)) => return Err(err.into()),
                    Err(_) => bail!("существующий сокет занят; удалять его небезопасно"),
                }
                UnixListener::bind(path).context("не удалось открыть сокет демона")?
            }
            Err(err) => return Err(err.into()),
        };
        let meta = std::fs::symlink_metadata(path)?;
        Ok(Some(Self {
            listener,
            path: path.to_path_buf(),
            identity: (meta.dev(), meta.ino()),
            _guard: guard,
        }))
    }
}

impl Drop for DaemonSocket {
    fn drop(&mut self) {
        if let Ok(meta) = std::fs::symlink_metadata(&self.path) {
            if (meta.dev(), meta.ino()) == self.identity {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    fn path() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "puptr-socket-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("daemon.sock")
    }

    #[tokio::test]
    async fn second_daemon_does_not_replace_live_socket() {
        let path = path();
        let first = DaemonSocket::bind(&path).await.unwrap().unwrap();
        assert!(DaemonSocket::bind(&path).await.unwrap().is_none());
        let _client = UnixStream::connect(&path).await.unwrap();
        first.listener.accept().await.unwrap();
        drop(first);
        assert!(!path.exists());
        let next = DaemonSocket::bind(&path).await.unwrap().unwrap();
        drop(next);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[tokio::test]
    async fn recovers_socket_left_by_crashed_process() {
        let path = path();
        let stale = std::os::unix::net::UnixListener::bind(&path).unwrap();
        drop(stale);
        let daemon = DaemonSocket::bind(&path).await.unwrap().unwrap();
        let _client = UnixStream::connect(&path).await.unwrap();
        daemon.listener.accept().await.unwrap();
        drop(daemon);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[tokio::test]
    async fn preserves_legacy_daemon_without_lock() {
        let path = path();
        let legacy = UnixListener::bind(&path).unwrap();
        assert!(DaemonSocket::bind(&path).await.unwrap().is_none());
        assert!(path.exists());
        legacy.accept().await.unwrap();
        drop(legacy);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[tokio::test]
    async fn never_deletes_regular_file_at_socket_path() {
        let path = path();
        std::fs::write(&path, "чужие данные").unwrap();
        assert!(DaemonSocket::bind(&path).await.is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "чужие данные");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[tokio::test]
    async fn cleanup_does_not_remove_replacement_socket() {
        let path = path();
        let daemon = DaemonSocket::bind(&path).await.unwrap().unwrap();
        std::fs::remove_file(&path).unwrap();
        let replacement = UnixListener::bind(&path).unwrap();
        drop(daemon);
        assert!(path.exists());
        drop(replacement);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
