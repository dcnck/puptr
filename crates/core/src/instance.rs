//! Межпроцессная блокировка: освобождается ядром даже после аварийного выхода.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use rustix::fs::{FlockOperation, OFlags, flock};

pub struct InstanceGuard {
    _file: File,
}

impl InstanceGuard {
    pub fn try_acquire(path: &Path) -> io::Result<Option<Self>> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(OFlags::NOFOLLOW.bits() as i32)
            .open(path)?;

        match flock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(Some(Self { _file: file })),
            Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }
}

// Файл намеренно не удаляем: иначе ожидающий и новый клиент могут открыть
// разные inode и одновременно получить «одну и ту же» блокировку.

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    #[test]
    fn excludes_another_owner_and_releases_on_drop() {
        let path = std::env::temp_dir().join(format!(
            "puptr-lock-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let first = InstanceGuard::try_acquire(&path).unwrap().unwrap();
        assert!(InstanceGuard::try_acquire(&path).unwrap().is_none());
        drop(first);
        let next = InstanceGuard::try_acquire(&path).unwrap().unwrap();
        drop(next);
        std::fs::remove_file(path).unwrap();
    }
}
