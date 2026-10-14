//! Invocation checkpoints with durable, resumable same-filesystem publication.
//! Retired configuration is retained beside each target, never renamed across
//! mounts into XDG_STATE_HOME. Original deployment backups remain untouched.
use crate::journal::{atomic_json, guard_parents, private_directory, read_json, sync_directory};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink},
    },
    path::{Path, PathBuf},
};
const MAX_BYTES: u64 = 128 * 1024 * 1024;
const MAX_NODES: usize = 20000;
fn attributes(path: &Path) -> Result<BTreeMap<Vec<u8>, Vec<u8>>, String> {
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    // SAFETY: live C strings and correctly sized owned buffers; l* never follows a leaf link.
    let length = unsafe { libc::llistxattr(path.as_ptr(), std::ptr::null_mut(), 0) };
    if length < 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ENOTSUP) {
            return Ok(BTreeMap::new());
        }
        return Err(format!("Read config attributes: {error}"));
    }
    if length > 65536 {
        return Err("Configuration attribute list exceeds 64 KiB".into());
    }
    let mut names = vec![0u8; length as usize];
    if length > 0
        && unsafe { libc::llistxattr(path.as_ptr(), names.as_mut_ptr().cast(), names.len()) }
            != length
    {
        return Err("Configuration attributes changed while reading".into());
    }
    let mut result = BTreeMap::new();
    let mut total = names.len();
    for name in names.split(|b| *b == 0).filter(|n| !n.is_empty()) {
        let key = std::ffi::CString::new(name).map_err(|e| e.to_string())?;
        let size = unsafe { libc::lgetxattr(path.as_ptr(), key.as_ptr(), std::ptr::null_mut(), 0) };
        if !(0..=65536).contains(&size) {
            return Err(
                "Cannot preserve a config attribute (missing, inaccessible or oversized)".into(),
            );
        }
        let mut value = vec![0u8; size as usize];
        total += value.len();
        if total > 1024 * 1024 {
            return Err("Configuration attributes exceed 1 MiB".into());
        }
        if unsafe {
            libc::lgetxattr(
                path.as_ptr(),
                key.as_ptr(),
                value.as_mut_ptr().cast(),
                value.len(),
            )
        } != size
        {
            return Err("Configuration attribute changed while reading".into());
        }
        result.insert(name.to_vec(), value);
    }
    Ok(result)
}
fn copy_attributes(
    source: &Path,
    target: &Path,
    metadata: &fs::Metadata,
    budget: &mut Budget,
) -> Result<(), String> {
    let desired = attributes(source)?;
    for (name, value) in &desired {
        budget.bytes((name.len() + value.len()) as u64)?;
    }
    let existing = attributes(target)?;
    let target =
        std::ffi::CString::new(target.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    for name in existing.keys().filter(|n| !desired.contains_key(*n)) {
        let name = std::ffi::CString::new(name.as_slice()).map_err(|e| e.to_string())?;
        if unsafe { libc::lremovexattr(target.as_ptr(), name.as_ptr()) } != 0 {
            return Err(format!(
                "Preserve config attributes: {}",
                std::io::Error::last_os_error()
            ));
        }
    }
    for (name, value) in desired {
        let name = std::ffi::CString::new(name).map_err(|e| e.to_string())?;
        if unsafe {
            libc::lsetxattr(
                target.as_ptr(),
                name.as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
            )
        } != 0
        {
            return Err(format!(
                "Cannot preserve config ACL/attribute: {}",
                std::io::Error::last_os_error()
            ));
        }
    }
    let times = [
        libc::timespec {
            tv_sec: metadata.atime(),
            tv_nsec: metadata.atime_nsec(),
        },
        libc::timespec {
            tv_sec: metadata.mtime(),
            tv_nsec: metadata.mtime_nsec(),
        },
    ];
    if unsafe {
        libc::utimensat(
            libc::AT_FDCWD,
            target.as_ptr(),
            times.as_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(format!(
            "Preserve config timestamps: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}
#[derive(Default)]
struct Budget {
    bytes: u64,
    nodes: usize,
}
impl Budget {
    fn node(&mut self) -> Result<(), String> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err("Checkpoint has too many files".into());
        }
        Ok(())
    }
    fn bytes(&mut self, count: u64) -> Result<(), String> {
        self.bytes = self
            .bytes
            .checked_add(count)
            .ok_or("Checkpoint byte count overflow")?;
        if self.bytes > MAX_BYTES {
            return Err("Checkpoint exceeds 128 MiB; refusing an unbounded backup".into());
        }
        Ok(())
    }
}
fn rename_new(source: &Path, target: &Path) -> Result<(), String> {
    guard_parents(source)?;
    guard_parents(target)?;
    let source =
        std::ffi::CString::new(source.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let target =
        std::ffi::CString::new(target.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    // SAFETY: both C strings remain alive; NOREPLACE never overwrites a race winner.
    if unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            source.as_ptr(),
            libc::AT_FDCWD,
            target.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(())
}
fn exists(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}
fn regular(path: &Path, expected: &fs::Metadata) -> Result<File, String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
        .map_err(|e| e.to_string())?;
    let m = file.metadata().map_err(|e| e.to_string())?;
    if !m.is_file()
        || m.dev() != expected.dev()
        || m.ino() != expected.ino()
        || m.len() != expected.len()
    {
        return Err("Configuration changed while opening a checkpoint source".into());
    }
    Ok(file)
}
fn entries(path: &Path) -> Result<Vec<fs::DirEntry>, String> {
    // O_NOFOLLOW rejects a replaced directory leaf; children are checked again.
    let _directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|e| e.to_string())?;
    let mut entries = fs::read_dir(path)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    entries.sort_by_key(|e| e.file_name());
    Ok(entries)
}
fn digest(path: &Path, hash: &mut Sha256, budget: &mut Budget) -> Result<(), String> {
    guard_parents(path)?;
    budget.node()?;
    let m = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            hash.update(b"absent");
            return Ok(());
        }
        Err(e) => return Err(e.to_string()),
    };
    hash.update(m.mode().to_le_bytes());
    for (name, value) in attributes(path)? {
        budget.bytes((name.len() + value.len()) as u64)?;
        hash.update(name.len().to_le_bytes());
        hash.update(&name);
        hash.update(value.len().to_le_bytes());
        hash.update(&value);
    }
    if m.is_symlink() {
        hash.update(b"link");
        hash.update(
            fs::read_link(path)
                .map_err(|e| e.to_string())?
                .as_os_str()
                .as_encoded_bytes(),
        );
    } else if m.is_file() {
        hash.update(b"file");
        hash.update(m.len().to_le_bytes());
        let mut file = regular(path, &m)?;
        let mut chunk = [0; 65536];
        let mut length = 0;
        loop {
            let n = file.read(&mut chunk).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            budget.bytes(n as u64)?;
            length += n as u64;
            hash.update(&chunk[..n]);
        }
        if length != m.len() {
            return Err("Checkpoint source changed size while reading".into());
        }
    } else if m.is_dir() {
        hash.update(b"directory");
        for entry in entries(path)? {
            let name = entry.file_name();
            hash.update(name.as_encoded_bytes().len().to_le_bytes());
            hash.update(name.as_encoded_bytes());
            digest(&entry.path(), hash, budget)?;
        }
    } else {
        return Err(format!("Unsupported special file: {}", path.display()));
    }
    Ok(())
}
pub fn fingerprint(path: &Path) -> Result<String, String> {
    let mut hash = Sha256::new();
    digest(path, &mut hash, &mut Budget::default())?;
    Ok(format!("{:x}", hash.finalize()))
}
fn absent() -> String {
    format!("{:x}", Sha256::digest(b"absent"))
}
fn copy_inner(path: &Path, target: &Path, budget: &mut Budget) -> Result<(), String> {
    guard_parents(path)?;
    guard_parents(target)?;
    budget.node()?;
    let m = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if m.is_symlink() {
        symlink(fs::read_link(path).map_err(|e| e.to_string())?, target)
            .map_err(|e| e.to_string())?;
    } else if m.is_dir() {
        fs::create_dir(target).map_err(|e| e.to_string())?;
        for entry in entries(path)? {
            copy_inner(&entry.path(), &target.join(entry.file_name()), budget)?;
        }
        fs::set_permissions(target, fs::Permissions::from_mode(m.mode() & 0o7777))
            .map_err(|e| e.to_string())?;
        sync_directory(target)?;
    } else if m.is_file() {
        let mut input = regular(path, &m)?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(target)
            .map_err(|e| e.to_string())?;
        let mut chunk = [0; 65536];
        let mut length = 0;
        loop {
            let n = input.read(&mut chunk).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            budget.bytes(n as u64)?;
            length += n as u64;
            output.write_all(&chunk[..n]).map_err(|e| e.to_string())?;
        }
        if length != m.len() {
            return Err("Checkpoint source changed size while copying".into());
        }
        output
            .set_permissions(fs::Permissions::from_mode(m.mode() & 0o7777))
            .map_err(|e| e.to_string())?;
        output.sync_all().map_err(|e| e.to_string())?;
    } else {
        return Err("Cannot copy special file".into());
    }
    copy_attributes(path, target, &m, budget)?;
    if m.is_dir() {
        sync_directory(target)?;
    } else if m.is_file() {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(target)
            .and_then(|f| f.sync_all())
            .map_err(|e| e.to_string())?;
    }
    sync_directory(target.parent().ok_or("Copied target has no parent")?)
}
pub fn copy(path: &Path, target: &Path) -> Result<(), String> {
    copy_inner(path, target, &mut Budget::default())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RollbackPhase {
    Preparing,
    Ready,
    Retired,
    Published,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub path: PathBuf,
    pub before: String,
    pub saved: Option<PathBuf>,
    pub after: Option<String>,
    pub restored: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollback: Option<RollbackPhase>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    pub version: u32,
    pub home: PathBuf,
    pub directory: PathBuf,
    pub items: Vec<Item>,
}
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Receipt {
    version: u32,
    checkpoint: PathBuf,
    index: usize,
    path: PathBuf,
    before: String,
    after: String,
}
impl Checkpoint {
    pub fn capture(directory: &Path, home: &Path, paths: &[PathBuf]) -> Result<Self, String> {
        guard_parents(directory)?;
        if exists(directory)? {
            return Err(
                "Checkpoint directory already exists; load it for resume instead of overwriting"
                    .into(),
            );
        }
        let parent = directory
            .parent()
            .ok_or("Checkpoint directory has no parent")?;
        private_directory(parent)?;
        let staging = parent.join(format!(
            ".checkpoint-{}-{}.staging",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|e| e.to_string())?
                .as_nanos()
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&staging)
            .map_err(|e| format!("Create staged checkpoint: {e}"))?;
        sync_directory(parent)?;
        let mut result = Self {
            version: 1,
            home: home.into(),
            directory: directory.into(),
            items: Vec::new(),
        };
        result.validate_home()?;
        let mut sorted = paths.to_vec();
        sorted.sort();
        sorted.dedup();
        let mut budget = Budget::default();
        for path in sorted {
            result.validate_path(&path)?;
            if result.items.iter().any(|i| path.starts_with(&i.path)) {
                continue;
            }
            let before = fingerprint(&path)?;
            let saved = if exists(&path)? {
                let target = staging.join(format!("item-{}", result.items.len()));
                copy_inner(&path, &target, &mut budget)?;
                if fingerprint(&target)? != before || fingerprint(&path)? != before {
                    return Err(format!(
                        "Configuration changed while checkpointing {}",
                        path.display()
                    ));
                }
                Some(directory.join(format!("item-{}", result.items.len())))
            } else {
                None
            };
            result.items.push(Item {
                path,
                before: before.clone(),
                saved,
                after: Some(before),
                restored: false,
                rollback: None,
            });
        }
        // Final checkpoint visibility is the commit point. A crash before it
        // leaves only a named staging directory, never a half-readable checkpoint.
        atomic_json(&staging.join("checkpoint.json"), &result)?;
        sync_directory(&staging)?;
        rename_new(&staging, directory)?;
        sync_directory(parent)?;
        Ok(result)
    }
    pub fn load(directory: &Path) -> Result<Self, String> {
        private_directory(directory)?;
        let result: Self = read_json(&directory.join("checkpoint.json"))?;
        if result.directory != directory {
            return Err("Checkpoint owner mismatch".into());
        }
        result.validate_schema()?;
        Ok(result)
    }
    fn validate_home(&self) -> Result<(), String> {
        guard_parents(&self.home)?;
        guard_parents(&self.directory)?;
        let m = fs::symlink_metadata(&self.home).map_err(|e| e.to_string())?;
        // SAFETY: geteuid takes no pointers and cannot modify memory.
        if self.version != 1 || !m.is_dir() || m.uid() != unsafe { libc::geteuid() } {
            return Err("Checkpoint schema or home owner mismatch".into());
        }
        Ok(())
    }
    fn validate_owner(&self) -> Result<(), String> {
        self.validate_home()?;
        private_directory(&self.directory)
    }
    fn validate_path(&self, path: &Path) -> Result<(), String> {
        guard_parents(path)?;
        if !path.starts_with(&self.home)
            || path == self.home
            || path.starts_with(&self.directory)
            || self.directory.starts_with(path)
        {
            return Err(format!("Unsafe checkpoint path: {}", path.display()));
        }
        Ok(())
    }
    fn validate_schema(&self) -> Result<(), String> {
        self.validate_owner()?;
        if self.items.len() > MAX_NODES {
            return Err("Checkpoint has too many items".into());
        }
        let valid_hash = |value: &str| {
            value.len() == 64
                && value
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        };
        for (index, item) in self.items.iter().enumerate() {
            self.validate_path(&item.path)?;
            if !valid_hash(&item.before)
                || item.after.as_deref().is_none_or(|a| !valid_hash(a))
                || item.restored
                    && item
                        .rollback
                        .as_ref()
                        .is_some_and(|p| *p != RollbackPhase::Published)
                || self.items[..index]
                    .iter()
                    .any(|i| item.path.starts_with(&i.path) || i.path.starts_with(&item.path))
            {
                return Err("Invalid or overlapping checkpoint item".into());
            }
            match &item.saved {
                Some(saved)
                    if *saved == self.directory.join(format!("item-{index}"))
                        && fingerprint(saved)? == item.before => {}
                None if item.before == absent() => {}
                _ => return Err("Checkpoint backup is missing or modified".into()),
            }
        }
        Ok(())
    }
    fn save(&self) -> Result<(), String> {
        atomic_json(&self.directory.join("checkpoint.json"), self)
    }
    pub fn seal_paths(&mut self, paths: &[PathBuf]) -> Result<(), String> {
        self.validate_schema()?;
        if self
            .items
            .iter()
            .any(|i| i.restored || i.rollback.is_some())
        {
            return Err("Cannot seal a checkpoint after rollback began".into());
        }
        let values = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, i)| paths.contains(&i.path))
            .map(|(n, i)| fingerprint(&i.path).map(|v| (n, v)))
            .collect::<Result<Vec<_>, _>>()?;
        for (index, value) in values {
            self.items[index].after = Some(value);
        }
        self.save()
    }
    pub fn seal(&mut self) -> Result<(), String> {
        self.validate_schema()?;
        if self
            .items
            .iter()
            .any(|i| i.restored || i.rollback.is_some())
        {
            return Err("Cannot seal a checkpoint after rollback began".into());
        }
        // Gather all fingerprints first; do not leave half-updated receipts.
        let values = self
            .items
            .iter()
            .map(|i| fingerprint(&i.path))
            .collect::<Result<Vec<_>, _>>()?;
        for (item, value) in self.items.iter_mut().zip(values) {
            item.after = Some(value);
        }
        self.save()
    }
    fn container(&self, index: usize) -> Result<PathBuf, String> {
        let hash = format!(
            "{:x}",
            Sha256::digest(self.directory.as_os_str().as_encoded_bytes())
        );
        Ok(self.items[index]
            .path
            .parent()
            .ok_or("Checkpoint target has no parent")?
            .join(format!(
                ".desktop-foundation-recovery-{}-{index}",
                &hash[..24]
            )))
    }
    fn receipt(&self, index: usize) -> Result<Receipt, String> {
        let i = &self.items[index];
        Ok(Receipt {
            version: 1,
            checkpoint: self.directory.clone(),
            index,
            path: i.path.clone(),
            before: i.before.clone(),
            after: i
                .after
                .clone()
                .ok_or("Checkpoint has no installed receipt")?,
        })
    }
    fn check_container(&self, index: usize) -> Result<(), String> {
        let container = self.container(index)?;
        if !exists(&container)? {
            return Ok(());
        }
        private_directory(&container)?;
        if !exists(&container.join("receipt.json"))? {
            if self.items[index].rollback == Some(RollbackPhase::Preparing)
                && entries(&container)?.is_empty()
            {
                return Ok(());
            }
            return Err(
                "Recovery sibling has no valid receipt; refusing to adopt unrelated contents"
                    .into(),
            );
        }
        if read_json::<Receipt>(&container.join("receipt.json"))? != self.receipt(index)? {
            return Err("Recovery sibling receipt was modified".into());
        }
        Ok(())
    }
    pub fn verify(&self) -> Result<(), String> {
        self.validate_schema()?;
        for (index, item) in self.items.iter().enumerate() {
            let current = fingerprint(&item.path)?;
            let after = item.after.as_ref().ok_or("Missing installed receipt")?;
            let phase = item.rollback.as_ref();
            if phase.is_some() {
                self.check_container(index)?;
            }
            let container = self.container(index)?;
            let retired = container.join("retired");
            let has_retired = exists(&retired)?;
            if has_retired && (phase.is_none() || fingerprint(&retired)? != *after) {
                return Err("Retired configuration changed; refusing rollback".into());
            }
            let accepted = if item.restored || phase == Some(&RollbackPhase::Published) {
                current == item.before
            } else if matches!(phase, Some(RollbackPhase::Ready | RollbackPhase::Retired)) {
                if has_retired || *after == absent() {
                    current == absent() || current == item.before
                } else {
                    phase == Some(&RollbackPhase::Ready) && current == *after
                }
            } else {
                current == *after
            };
            if !accepted {
                return Err(format!(
                    "Configuration changed outside completed installer phases: {}; refusing automatic resume/rollback",
                    item.path.display()
                ));
            }
            if matches!(phase, Some(RollbackPhase::Ready | RollbackPhase::Retired))
                && item.saved.is_some()
                && current != item.before
                && fingerprint(&container.join("payload"))? != item.before
            {
                return Err("Staged restore bytes were modified or are missing".into());
            }
            if matches!(
                phase,
                Some(RollbackPhase::Retired | RollbackPhase::Published)
            ) && *after != absent()
                && !has_retired
            {
                return Err("Retired configuration is missing; refusing ambiguous recovery".into());
            }
        }
        Ok(())
    }
    fn prepare(&mut self, index: usize) -> Result<(), String> {
        if self.items[index].rollback.is_none() {
            self.items[index].rollback = Some(RollbackPhase::Preparing);
            self.save()?;
        }
        let container = self.container(index)?;
        self.check_container(index)?;
        private_directory(&container)?;
        let receipt = container.join("receipt.json");
        if !exists(&receipt)? {
            atomic_json(&receipt, &self.receipt(index)?)?;
        }
        if let Some(saved) = &self.items[index].saved {
            let payload = container.join("payload");
            if exists(&payload)? && fingerprint(&payload)? != self.items[index].before {
                // A copy interrupted before Ready has not been published. Keep
                // partial bytes rather than removing potentially edited data.
                let retained = (0..8)
                    .map(|n| container.join(format!("incomplete-{n}")))
                    .find(|p| !p.exists() && !p.is_symlink())
                    .ok_or("Too many interrupted copies; review retained recovery siblings")?;
                rename_new(&payload, &retained)?;
                sync_directory(&container)?;
            }
            if !exists(&payload)? {
                copy(saved, &payload)?;
            }
            if fingerprint(&payload)? != self.items[index].before {
                return Err("Staged restore did not match checkpoint".into());
            }
        }
        self.items[index].rollback = Some(RollbackPhase::Ready);
        self.save()
    }
    pub fn rollback(&mut self) -> Result<(), String> {
        // Guard every active/restored item and every backup before mutation.
        self.verify()?;
        for index in (0..self.items.len()).rev() {
            if self.items[index].restored {
                continue;
            }
            if self.items[index].rollback.is_none()
                && self.items[index].after.as_ref() == Some(&self.items[index].before)
            {
                self.items[index].restored = true;
                self.save()?;
                continue;
            }
            if matches!(
                self.items[index].rollback,
                None | Some(RollbackPhase::Preparing)
            ) {
                self.prepare(index)?;
            }
            self.verify()?;
            let container = self.container(index)?;
            let path = self.items[index].path.clone();
            if self.items[index].rollback == Some(RollbackPhase::Ready) {
                let retired = container.join("retired");
                if !exists(&retired)?
                    && exists(&path)?
                    && fingerprint(&path)? != self.items[index].before
                {
                    guard_parents(&path)?;
                    rename_new(&path, &retired)
                        .map_err(|e| format!("Retain {}: {e}", path.display()))?;
                    sync_directory(path.parent().ok_or("Target has no parent")?)?;
                    sync_directory(&container)?;
                }
                self.items[index].rollback = Some(RollbackPhase::Retired);
                self.save()?;
            }
            self.verify()?;
            if self.items[index].rollback == Some(RollbackPhase::Retired) {
                if fingerprint(&path)? != self.items[index].before {
                    if exists(&path)? {
                        return Err("Restore target was replaced during rollback".into());
                    }
                    if self.items[index].saved.is_some() {
                        guard_parents(&path)?;
                        rename_new(&container.join("payload"), &path)
                            .map_err(|e| format!("Restore {}: {e}", path.display()))?;
                        sync_directory(path.parent().ok_or("Target has no parent")?)?;
                        sync_directory(&container)?;
                    }
                }
                self.items[index].rollback = Some(RollbackPhase::Published);
                self.save()?;
            }
            self.verify()?;
            self.items[index].restored = true;
            self.save()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "foundation-snapshot-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        private_directory(&p).unwrap();
        p
    }
    fn changed(home: &Path) -> Checkpoint {
        fs::write(home.join("config"), "original").unwrap();
        let mut cp =
            Checkpoint::capture(&home.join("recovery"), home, &[home.join("config")]).unwrap();
        fs::write(home.join("config"), "installed").unwrap();
        cp.seal().unwrap();
        cp
    }
    #[test]
    fn attributes_and_modification_times_survive_guarded_recovery() {
        let home = fixture();
        let file = home.join("config");
        fs::write(&file, "original").unwrap();
        let cpath = std::ffi::CString::new(file.as_os_str().as_bytes()).unwrap();
        let key = std::ffi::CString::new("user.foundation-test").unwrap();
        let result = unsafe {
            libc::lsetxattr(
                cpath.as_ptr(),
                key.as_ptr(),
                b"original".as_ptr().cast(),
                8,
                0,
            )
        };
        if result != 0 {
            assert_eq!(
                std::io::Error::last_os_error().raw_os_error(),
                Some(libc::ENOTSUP)
            );
            fs::remove_dir_all(home).unwrap();
            return;
        }
        let modified = fs::metadata(&file).unwrap();
        let mut cp =
            Checkpoint::capture(&home.join("recovery"), &home, std::slice::from_ref(&file))
                .unwrap();
        fs::write(&file, "installed").unwrap();
        assert_eq!(
            unsafe {
                libc::lsetxattr(
                    cpath.as_ptr(),
                    key.as_ptr(),
                    b"changed".as_ptr().cast(),
                    7,
                    0,
                )
            },
            0
        );
        cp.seal().unwrap();
        cp.rollback().unwrap();
        assert_eq!(
            attributes(&file).unwrap()[b"user.foundation-test".as_slice()],
            b"original"
        );
        let restored = fs::metadata(&file).unwrap();
        assert_eq!(
            (restored.mtime(), restored.mtime_nsec()),
            (modified.mtime(), modified.mtime_nsec())
        );
        fs::remove_dir_all(home).unwrap();
    }
    #[test]
    fn restores_bytes_links_and_missing_idempotently() {
        let home = fixture();
        fs::write(home.join("config"), "original").unwrap();
        fs::write(home.join("backup-0"), "legacy").unwrap();
        symlink("original-target", home.join("link")).unwrap();
        let mut cp = Checkpoint::capture(
            &home.join("recovery"),
            &home,
            &[home.join("config"), home.join("new"), home.join("link")],
        )
        .unwrap();
        fs::write(home.join("config"), "new").unwrap();
        symlink("target", home.join("new")).unwrap();
        fs::remove_file(home.join("link")).unwrap();
        symlink("other", home.join("link")).unwrap();
        cp.seal().unwrap();
        cp.rollback().unwrap();
        cp.rollback().unwrap();
        let mut cp = Checkpoint::load(&home.join("recovery")).unwrap();
        cp.rollback().unwrap();
        assert_eq!(fs::read_to_string(home.join("config")).unwrap(), "original");
        assert!(!home.join("new").is_symlink());
        assert_eq!(
            fs::read_link(home.join("link")).unwrap(),
            PathBuf::from("original-target")
        );
        assert_eq!(fs::read_to_string(home.join("backup-0")).unwrap(), "legacy");
        fs::remove_dir_all(home).unwrap();
    }
    #[test]
    fn resumes_after_retirement_and_publication_before_journal_updates() {
        for publish in [false, true] {
            let home = fixture();
            let mut cp = changed(&home);
            cp.prepare(0).unwrap();
            let dir = cp.container(0).unwrap();
            fs::rename(home.join("config"), dir.join("retired")).unwrap();
            if publish {
                fs::rename(dir.join("payload"), home.join("config")).unwrap();
            }
            let mut loaded = Checkpoint::load(&home.join("recovery")).unwrap();
            loaded.rollback().unwrap();
            assert_eq!(fs::read_to_string(home.join("config")).unwrap(), "original");
            assert_eq!(
                fs::read_to_string(dir.join("retired")).unwrap(),
                "installed"
            );
            fs::remove_dir_all(home).unwrap();
        }
    }
    #[test]
    fn resumable_preparing_state_retains_incomplete_copy() {
        let home = fixture();
        let mut cp = changed(&home);
        cp.items[0].rollback = Some(RollbackPhase::Preparing);
        cp.save().unwrap();
        let dir = cp.container(0).unwrap();
        private_directory(&dir).unwrap();
        atomic_json(&dir.join("receipt.json"), &cp.receipt(0).unwrap()).unwrap();
        fs::write(dir.join("payload"), "partial").unwrap();
        let mut loaded = Checkpoint::load(&home.join("recovery")).unwrap();
        loaded.rollback().unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("incomplete-0")).unwrap(),
            "partial"
        );
        assert_eq!(fs::read_to_string(home.join("config")).unwrap(), "original");
        fs::remove_dir_all(home).unwrap();
    }
    #[test]
    fn refuses_external_edits_to_active_restored_staged_or_retired_data() {
        for artifact in ["config", "payload", "retired", "restored"] {
            let home = fixture();
            let mut cp = changed(&home);
            let edited = match artifact {
                "payload" => {
                    cp.prepare(0).unwrap();
                    cp.container(0).unwrap().join("payload")
                }
                "retired" => {
                    cp.prepare(0).unwrap();
                    let p = cp.container(0).unwrap().join("retired");
                    fs::rename(home.join("config"), &p).unwrap();
                    p
                }
                "restored" => {
                    cp.rollback().unwrap();
                    home.join("config")
                }
                _ => home.join("config"),
            };
            fs::write(&edited, "user edit").unwrap();
            assert!(cp.rollback().is_err());
            assert_eq!(fs::read_to_string(edited).unwrap(), "user edit");
            fs::remove_dir_all(home).unwrap();
        }
    }
    #[test]
    fn rejects_parent_symlink_changes_and_tampered_schema() {
        let home = fixture();
        fs::create_dir(home.join("settings")).unwrap();
        fs::write(home.join("settings/file"), "original").unwrap();
        let cp = Checkpoint::capture(&home.join("recovery"), &home, &[home.join("settings/file")])
            .unwrap();
        fs::rename(home.join("settings"), home.join("outside")).unwrap();
        symlink(home.join("outside"), home.join("settings")).unwrap();
        assert!(Checkpoint::load(&home.join("recovery")).is_err());
        fs::remove_file(home.join("settings")).unwrap();
        fs::rename(home.join("outside"), home.join("settings")).unwrap();
        let mut bad = cp.clone();
        bad.items[0].saved = Some(home.join("settings/file"));
        bad.save().unwrap();
        assert!(Checkpoint::load(&home.join("recovery")).is_err());
        let mut bad = cp.clone();
        bad.items.push(bad.items[0].clone());
        bad.save().unwrap();
        assert!(Checkpoint::load(&home.join("recovery")).is_err());
        let mut bad = cp.clone();
        bad.home = PathBuf::from("/");
        bad.save().unwrap();
        assert!(Checkpoint::load(&home.join("recovery")).is_err());
        fs::remove_dir_all(home).unwrap();
    }
    #[test]
    fn checkpoint_and_rollback_siblings_cannot_be_reused_without_receipts() {
        let home = fixture();
        let mut cp = changed(&home);
        assert!(Checkpoint::capture(&home.join("recovery"), &home, &[]).is_err());
        private_directory(&cp.container(0).unwrap()).unwrap();
        fs::write(cp.container(0).unwrap().join("foreign"), "retain").unwrap();
        assert!(cp.rollback().is_err());
        assert_eq!(
            fs::read_to_string(home.join("config")).unwrap(),
            "installed"
        );
        fs::remove_dir_all(home).unwrap();
    }
    #[test]
    fn saves_backup_integrity_and_never_follows_leaf_links() {
        let home = fixture();
        fs::write(home.join("outside"), "untouched").unwrap();
        symlink(home.join("outside"), home.join("config")).unwrap();
        let cp =
            Checkpoint::capture(&home.join("recovery"), &home, &[home.join("config")]).unwrap();
        assert!(cp.items[0].saved.as_ref().unwrap().is_symlink());
        fs::remove_file(cp.items[0].saved.as_ref().unwrap()).unwrap();
        fs::write(cp.items[0].saved.as_ref().unwrap(), "tamper").unwrap();
        assert!(Checkpoint::load(&home.join("recovery")).is_err());
        assert_eq!(
            fs::read_to_string(home.join("outside")).unwrap(),
            "untouched"
        );
        fs::remove_dir_all(home).unwrap();
    }
    #[test]
    fn different_filesystems_restore_through_target_siblings() {
        let home = fixture();
        let alternate = Path::new("/dev/shm");
        if !alternate.is_dir()
            || fs::metadata(alternate).unwrap().dev() == fs::metadata(&home).unwrap().dev()
        {
            fs::remove_dir_all(home).unwrap();
            return;
        }
        let alternate_root = alternate.join(home.file_name().unwrap());
        private_directory(&alternate_root).unwrap();
        let recovery = alternate_root.join("checkpoint");
        fs::write(home.join("config"), "original").unwrap();
        let mut cp = Checkpoint::capture(&recovery, &home, &[home.join("config")]).unwrap();
        fs::write(home.join("config"), "installed").unwrap();
        cp.seal().unwrap();
        cp.rollback().unwrap();
        assert_eq!(fs::read_to_string(home.join("config")).unwrap(), "original");
        assert!(cp.container(0).unwrap().starts_with(&home));
        fs::remove_dir_all(home).unwrap();
        fs::remove_dir_all(alternate_root).unwrap();
    }
    #[test]
    fn interrupted_capture_is_not_published_and_retry_retains_staging() {
        let home = fixture();
        fs::write(home.join("config"), "original").unwrap();
        let _socket = std::os::unix::net::UnixListener::bind(home.join("unsupported")).unwrap();
        let recovery = home.join("recovery");
        assert!(
            Checkpoint::capture(
                &recovery,
                &home,
                &[home.join("config"), home.join("unsupported")]
            )
            .is_err()
        );
        assert!(!recovery.exists());
        assert!(fs::read_dir(&home).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".staging")
        }));
        let cp = Checkpoint::capture(&recovery, &home, &[home.join("config")]).unwrap();
        cp.verify().unwrap();
        assert_eq!(fs::read_to_string(home.join("config")).unwrap(), "original");
        fs::remove_dir_all(home).unwrap();
    }
    #[test]
    fn forged_recovery_receipt_stops_before_configuration_mutation() {
        let home = fixture();
        let mut cp = changed(&home);
        cp.prepare(0).unwrap();
        let mut receipt = cp.receipt(0).unwrap();
        receipt.path = home.join("other");
        atomic_json(&cp.container(0).unwrap().join("receipt.json"), &receipt).unwrap();
        assert!(cp.rollback().is_err());
        assert_eq!(
            fs::read_to_string(home.join("config")).unwrap(),
            "installed"
        );
        fs::remove_dir_all(home).unwrap();
    }
}
