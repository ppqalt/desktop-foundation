//! Durable private journals; inspect through the descriptor that was opened.
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const LIMIT: u64 = 16 * 1024 * 1024;
static NEXT: AtomicU64 = AtomicU64::new(0);

/// Refuse existing symlink ancestors. Path-based operations require callers to
/// retain the private transaction lock; this is not a hostile-user sandbox.
pub(crate) fn guard_parents(path: &Path) -> Result<(), String> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err(format!(
            "Recovery path must be absolute and normalized: {}",
            path.display()
        ));
    }
    let mut prefix = PathBuf::new();
    for component in path.parent().ok_or("Path has no parent")?.components() {
        prefix.push(component);
        match fs::symlink_metadata(&prefix) {
            Ok(m) if !m.is_dir() => {
                return Err(format!(
                    "Recovery parent is not a real directory: {}",
                    prefix.display()
                ));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Inspect {}: {e}", prefix.display())),
        }
    }
    Ok(())
}

pub(crate) fn sync_directory(path: &Path) -> Result<(), String> {
    guard_parents(path)?;
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .and_then(|f| f.sync_all())
        .map_err(|e| format!("Synchronize {}: {e}", path.display()))
}

pub fn private_directory(path: &Path) -> Result<(), String> {
    guard_parents(path)?;
    let mut prefix = PathBuf::new();
    for component in path.components() {
        prefix.push(component);
        match fs::symlink_metadata(&prefix) {
            Ok(m) if !m.is_dir() => {
                return Err(format!(
                    "Recovery parent is not a real directory: {}",
                    prefix.display()
                ));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                fs::DirBuilder::new()
                    .mode(0o700)
                    .create(&prefix)
                    .map_err(|e| format!("Create {}: {e}", prefix.display()))?;
                sync_directory(prefix.parent().ok_or("Directory has no parent")?)?;
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    let m = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    // SAFETY: geteuid takes no pointers and cannot modify memory.
    if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 {
        return Err(format!(
            "Recovery directory must be a private, user-owned real directory: {}",
            path.display()
        ));
    }
    Ok(())
}

fn validate_file(file: &File, path: &Path) -> Result<(), String> {
    let m = file.metadata().map_err(|e| e.to_string())?;
    // SAFETY: geteuid takes no pointers and cannot modify memory.
    if !m.is_file()
        || m.nlink() != 1
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o077 != 0
        || m.len() > LIMIT
    {
        return Err(format!("Unsafe private journal file: {}", path.display()));
    }
    Ok(())
}

pub fn atomic_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let parent = path.parent().ok_or("Journal has no parent")?;
    private_directory(parent)?;
    match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
    {
        Ok(file) => validate_file(&file, path)?,
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound && fs::symlink_metadata(path).is_err() => {}
        Err(e) => return Err(format!("Inspect journal {}: {e}", path.display())),
    }
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > LIMIT {
        return Err("Journal exceeds 16 MiB".into());
    }
    let (mut file, temporary) = loop {
        let p = parent.join(format!(
            ".{}.{}-{}.tmp",
            path.file_name()
                .ok_or("Missing journal name")?
                .to_string_lossy(),
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&p)
        {
            Ok(f) => break (f, p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Create journal temporary: {e}")),
        }
    };
    let result = (|| {
        file.write_all(&bytes).map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        guard_parents(path)?;
        if fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink()) {
            return Err("Journal replaced by a symlink".into());
        }
        fs::rename(&temporary, path).map_err(|e| e.to_string())?;
        sync_directory(parent)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    guard_parents(path)?;
    let parent = path.parent().ok_or("Journal has no parent")?;
    let parent_metadata = fs::symlink_metadata(parent).map_err(|e| e.to_string())?;
    // SAFETY: geteuid takes no pointers and cannot modify memory.
    if !parent_metadata.is_dir()
        || parent_metadata.uid() != unsafe { libc::geteuid() }
        || parent_metadata.mode() & 0o077 != 0
    {
        return Err("Journal parent must be a private user-owned directory".into());
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
        .map_err(|e| format!("Read {}: {e}", path.display()))?;
    validate_file(&file, path)?;
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > LIMIT {
        return Err("Journal grew beyond 16 MiB".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("Invalid {}: {e}", path.display()))
}

/// Existing adapter/config files predate the installer's private journal format.
/// Permit readable modes, while refusing links, other owners and writable aliases.
pub fn read_owned_json<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    guard_parents(path)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
        .map_err(|e| format!("Read {}: {e}", path.display()))?;
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file()
        || metadata.nlink() != 1
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o022 != 0
        || metadata.len() > LIMIT
    {
        return Err(format!("Unsafe owned config {}", path.display()));
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > LIMIT {
        return Err("Config exceeds 16 MiB".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("Invalid {}: {e}", path.display()))
}

pub struct Lock {
    file: File,
    pub directory: PathBuf,
}
impl Lock {
    pub fn acquire(directory: &Path) -> Result<Self, String> {
        private_directory(directory)?;
        let path = directory.join("lock");
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(&path)
            .map_err(|e| e.to_string())?;
        validate_file(&file, &path)?;
        // SAFETY: this descriptor remains owned by Lock for the flock lifetime.
        if unsafe {
            libc::flock(
                std::os::fd::AsRawFd::as_raw_fd(&file),
                libc::LOCK_EX | libc::LOCK_NB,
            )
        } != 0
        {
            return Err("Another installer owns the recovery lock".into());
        }
        sync_directory(directory)?;
        Ok(Self {
            file,
            directory: directory.into(),
        })
    }
}
impl Drop for Lock {
    fn drop(&mut self) {
        // SAFETY: file is valid until this destructor completes.
        unsafe {
            libc::flock(std::os::fd::AsRawFd::as_raw_fd(&self.file), libc::LOCK_UN);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    fn fixture() -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "foundation-journal-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        private_directory(&p).unwrap();
        p
    }
    #[test]
    fn rejects_symlink_parents_and_nonprivate_lock() {
        let p = fixture();
        symlink(&p, p.join("alias")).unwrap();
        assert!(private_directory(&p.join("alias/child")).is_err());
        assert!(!p.join("child").exists());
        fs::write(p.join("lock"), "").unwrap();
        fs::set_permissions(p.join("lock"), fs::Permissions::from_mode(0o644)).unwrap();
        assert!(Lock::acquire(&p).is_err());
        fs::remove_dir_all(p).unwrap();
    }
    #[test]
    fn lock_contention_and_atomic_republication() {
        let p = fixture();
        let first = Lock::acquire(&p).unwrap();
        assert!(Lock::acquire(&p).is_err());
        drop(first);
        assert!(Lock::acquire(&p).is_ok());
        for n in 0..3 {
            atomic_json(&p.join("journal.json"), &n).unwrap();
            assert_eq!(read_json::<i32>(&p.join("journal.json")).unwrap(), n);
        }
        fs::remove_dir_all(p).unwrap();
    }
    #[test]
    fn rejects_symlink_and_oversized_journals_without_touching_targets() {
        let p = fixture();
        fs::write(p.join("target"), "original").unwrap();
        symlink(p.join("target"), p.join("journal.json")).unwrap();
        assert!(atomic_json(&p.join("journal.json"), &1).is_err());
        assert!(read_json::<i32>(&p.join("journal.json")).is_err());
        assert_eq!(fs::read_to_string(p.join("target")).unwrap(), "original");
        fs::remove_file(p.join("journal.json")).unwrap();
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(p.join("journal.json"))
            .unwrap();
        file.set_len(LIMIT + 1).unwrap();
        assert!(read_json::<i32>(&p.join("journal.json")).is_err());
        fs::remove_dir_all(p).unwrap();
    }
    #[test]
    fn rejects_aliased_locks_and_journals() {
        let p = fixture();
        atomic_json(&p.join("original.json"), &1).unwrap();
        symlink(p.join("original.json"), p.join("lock")).unwrap();
        assert!(Lock::acquire(&p).is_err());
        fs::remove_file(p.join("lock")).unwrap();
        fs::hard_link(p.join("original.json"), p.join("lock")).unwrap();
        assert!(Lock::acquire(&p).is_err());
        assert!(read_json::<i32>(&p.join("original.json")).is_err());
        assert_eq!(fs::read_to_string(p.join("original.json")).unwrap(), "1");
        fs::remove_dir_all(p).unwrap();
    }
}
