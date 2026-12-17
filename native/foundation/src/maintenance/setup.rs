use super::{system::*, *};
use serde_json::Value;
use std::{collections::BTreeMap, fs, os::unix::fs::PermissionsExt, path::Path};
pub(super) const JOURNAL: &str = "/var/lib/desktop-foundation/maintenance/installation.json";
const UNIT: &str = "/etc/systemd/system/desktop-foundation-maintenance.service";
pub(super) const TIMER_FILE: &str = "/etc/systemd/system/desktop-foundation-maintenance.timer";
pub(super) const OPT_OUT: &str = "/var/lib/desktop-foundation-maintenance/automatic-setup-disabled";
const LEGACY_OPT_OUT: &str = "/var/lib/desktop-foundation/maintenance/automatic-setup-disabled";
const GUARD: &str = "/etc/pacman.d/hooks/00-desktop-foundation-maintenance.hook";
const HOOK: &str = "/etc/pacman.d/hooks/zzzz-desktop-foundation-maintenance.hook";
#[derive(Clone, Deserialize, Serialize)]
struct Entry {
    original: Option<String>,
    backup: Option<String>,
    managed: String,
    #[serde(default)]
    pending: Option<String>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}
type Journal = BTreeMap<String, Entry>;
fn validate_journal(journal: &Journal) -> Result<()> {
    for (path, entry) in journal {
        if ![HELPER, UNIT, TIMER_FILE, GUARD, HOOK].contains(&path.as_str()) {
            return Err(invalid("Unknown protected maintenance asset in journal"));
        }
        if let Some(backup) = &entry.backup {
            let p = Path::new(backup);
            if p.parent() != Some(Path::new(DIRECTORY).join("originals").as_path())
                || p.file_name()
                    .and_then(|n| n.to_str())
                    .is_none_or(|n| n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()))
            {
                return Err(invalid("Maintenance backup escaped its private directory"));
            }
        }
        let hash = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        if (!entry.managed.is_empty() && !hash(&entry.managed))
            || entry.original.as_ref().is_some_and(|s| !hash(s))
            || entry.pending.as_ref().is_some_and(|s| !hash(s))
        {
            return Err(invalid("Invalid maintenance asset fingerprint"));
        }
    }
    Ok(())
}
fn service() -> Vec<u8> {
    format!("[Unit]\nDescription=Desktop Foundation repository maintenance\nAfter=network.target\nConditionPathExists={POLICY}\n\n[Service]\nType=oneshot\nExecStart={HELPER} run\nUMask=0077\nNice=10\nCPUWeight=10\nIOWeight=10\nIOSchedulingClass=idle\nPrivateTmp=yes\nProtectHome=yes\nNoNewPrivileges=yes\nKillMode=mixed\nTimeoutStartSec=infinity\nTimeoutStopSec=infinity\nSendSIGKILL=no\n").into_bytes()
}
fn timer(p: &Policy) -> Vec<u8> {
    format!("[Unit]\nDescription=Schedule Desktop Foundation maintenance\n\n[Timer]\nOnBootSec={}s\nOnUnitInactiveSec=15min\nAccuracySec=1s\nUnit={SERVICE}\n\n[Install]\nWantedBy=timers.target\n",p.boot_delay_seconds).into_bytes()
}
fn hook() -> Vec<u8> {
    format!("[Trigger]\nOperation=Install\nOperation=Upgrade\nOperation=Remove\nType=Package\nTarget=*\n\n[Action]\nDescription=Recording system maintenance history...\nWhen=PostTransaction\nExec={HELPER} observe\n").into_bytes()
}
fn load() -> Result<Journal> {
    if Path::new(JOURNAL).exists() {
        let journal = serde_json::from_slice(&read(Path::new(JOURNAL), 1024 * 1024)?)?;
        validate_journal(&journal)?;
        Ok(journal)
    } else {
        Ok(BTreeMap::new())
    }
}
fn save(j: &Journal) -> Result<()> {
    atomic(Path::new(JOURNAL), &serde_json::to_vec_pretty(j)?, 0o600)
}
fn installed(path: &str) -> Result<Option<Vec<u8>>> {
    if Path::new(path).exists() {
        Ok(Some(read(Path::new(path), 512 * 1024 * 1024)?))
    } else {
        protected(Path::new(path))?;
        Ok(None)
    }
}
fn assets(binary: Vec<u8>, p: &Policy) -> [(&'static str, Vec<u8>, u32); 5] {
    [
        (HELPER, binary, 0o755),
        (UNIT, service(), 0o644),
        (TIMER_FILE, timer(p), 0o644),
        (HOOK, hook(), 0o644),
        (
            GUARD,
            String::from_utf8(hook())
                .expect("static hook")
                .replace(
                    "Recording system maintenance history...",
                    "Checking maintenance recovery consistency...",
                )
                .replace("When=PostTransaction", "When=PreTransaction\nAbortOnFail")
                .replace(" observe\n", " guard\n")
                .into_bytes(),
            0o644,
        ),
    ]
}
pub(super) fn up_to_date(root: &Path) -> Result<bool> {
    if !Path::new(REPORT).is_file() || !Path::new(POLICY).is_file() {
        return Ok(false);
    }
    let p = policy()?;
    let binary = fs::read(root.join("native/foundation/target/release/foundation-maintenance"))?;
    for (path, bytes, mode) in assets(binary, &p) {
        if installed(path)?.as_ref() != Some(&bytes)
            || fs::symlink_metadata(path)?.permissions().mode() & 0o777 != mode
        {
            return Ok(false);
        }
    }
    Ok(true)
}
pub(super) fn install(root: &Path, automatic: bool) -> Result<()> {
    require_root()?;
    directory(Path::new(DIRECTORY), 0o755)?;
    let private = Path::new(DIRECTORY).join("originals");
    directory(&private, 0o700)?;
    let _lock = crate::state::lock(
        &Path::new(DIRECTORY).join("setup.lock"),
        std::time::Duration::from_secs(5),
    )?;
    let mut journal = load()?;
    if automatic
        && (Path::new(OPT_OUT).exists()
            || Path::new(LEGACY_OPT_OUT).exists()
            || Path::new(JOURNAL).exists() && journal.is_empty())
    {
        return Ok(());
    }
    let p = if Path::new(POLICY).exists() {
        policy()?
    } else {
        Policy::default()
    };
    let binary = root.join("native/foundation/target/release/foundation-maintenance");
    let m = fs::symlink_metadata(&binary)?;
    if !m.is_file() || m.len() > 512 * 1024 * 1024 {
        return Err(invalid("Expected built maintenance executable"));
    }
    let binary = fs::read(binary)?;
    if !binary.starts_with(b"\x7fELF") {
        return Err(invalid("Maintenance helper is not an ELF executable"));
    }
    let targets = assets(binary, &p);
    // Validate every existing target before changing any privileged asset.
    for (path, _, _) in &targets {
        let current = installed(path)?;
        if let Some(entry) = journal.get(*path) {
            let hash = current.as_ref().map(|b| digest(b));
            if hash.as_ref() != Some(&entry.managed)
                && hash != entry.pending
                && hash != entry.original
            {
                return Err(invalid(format!(
                    "Maintenance asset was externally changed: {path}"
                )));
            }
        } else if current.is_some() {
            return Err(invalid(format!("Unowned maintenance asset exists: {path}")));
        }
    }
    if !journal.is_empty() {
        super::system::checked("/usr/bin/systemctl", &["stop", SERVICE])?;
    }
    for (path, bytes, mode) in targets {
        if !journal.contains_key(path) {
            let old = installed(path)?;
            let backup = old
                .as_ref()
                .map(|_| private.join(format!("{}", journal.len())));
            if let (Some(b), Some(path)) = (&old, &backup) {
                atomic(path, b, 0o600)?;
            }
            journal.insert(
                path.into(),
                Entry {
                    original: old.as_ref().map(|b| digest(b)),
                    backup: backup.map(|p| p.to_string_lossy().into()),
                    managed: String::new(),
                    pending: None,
                    extra: BTreeMap::new(),
                },
            );
        }
        journal.get_mut(path).unwrap().pending = Some(digest(&bytes));
        save(&journal)?;
        atomic(Path::new(path), &bytes, mode)?;
        let entry = journal.get_mut(path).unwrap();
        entry.managed = digest(&bytes);
        entry.pending = None;
        save(&journal)?;
    }
    if !Path::new(POLICY).exists() {
        atomic(
            Path::new(POLICY),
            toml::to_string_pretty(&p)
                .map_err(|e| invalid(e.to_string()))?
                .as_bytes(),
            0o644,
        )?;
    }
    if !Path::new(REPORT).exists() {
        let report = if Path::new(LEGACY_REPORT).try_exists()? {
            read_report()?
        } else {
            Report {
                message: "Scheduled for next boot".into(),
                ..Report::default()
            }
        };
        atomic(Path::new(REPORT), &serde_json::to_vec(&report)?, 0o644)?;
    }
    super::system::checked("/usr/bin/systemctl", &["daemon-reload"])?;
    if p.enabled && p.run_on_boot {
        super::system::checked("/usr/bin/systemctl", &["enable", TIMER])?;
    } else {
        super::system::checked("/usr/bin/systemctl", &["disable", TIMER])?;
    }
    super::system::observe()?;
    if !automatic {
        for marker in [OPT_OUT, LEGACY_OPT_OUT] {
            if Path::new(marker).exists() {
                protected(Path::new(marker))?;
                fs::remove_file(marker)?;
            }
        }
    }
    if !automatic {
        println!(
            "System maintenance installed. Policy and history preserved; automatic work begins at the next boot."
        );
    }
    Ok(())
}
pub(super) fn restore() -> Result<()> {
    require_root()?;
    directory(Path::new(DIRECTORY), 0o755)?;
    let _lock = crate::state::lock(
        &Path::new(DIRECTORY).join("setup.lock"),
        std::time::Duration::from_secs(5),
    )?;
    let mut journal = load()?;
    for (path, entry) in &journal {
        let current = installed(path)?.map(|b| digest(&b));
        if current.as_ref() != Some(&entry.managed)
            && current != entry.pending
            && current != entry.original
        {
            return Err(invalid(format!(
                "Maintenance asset changed; retained: {path}"
            )));
        }
        if let Some(backup) = &entry.backup {
            let bytes = read(Path::new(backup), 512 * 1024 * 1024)?;
            if Some(digest(&bytes)) != entry.original {
                return Err(invalid("Maintenance original backup is invalid"));
            }
        }
    }
    atomic(Path::new(OPT_OUT), b"disabled\n", 0o644)?;
    if journal.is_empty() {
        return Ok(());
    }
    super::system::checked("/usr/bin/systemctl", &["disable", "--now", TIMER])?;
    // systemd's mixed kill mode stops only our parent; the package child drains.
    super::system::checked("/usr/bin/systemctl", &["stop", SERVICE])?;
    for path in journal.keys().cloned().collect::<Vec<_>>() {
        let entry = &journal[&path];
        if let Some(backup) = &entry.backup {
            atomic(
                Path::new(&path),
                &read(Path::new(backup), 512 * 1024 * 1024)?,
                if path == HELPER { 0o755 } else { 0o644 },
            )?;
        } else if Path::new(&path).exists() {
            protected(Path::new(&path))?;
            fs::remove_file(&path)?;
        }
        journal.remove(&path);
        save(&journal)?;
    }
    super::system::checked("/usr/bin/systemctl", &["daemon-reload"])?;
    println!(
        "System maintenance removed. Root policy, transaction history and recovery data retained."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn entry() -> Entry {
        Entry {
            original: None,
            backup: None,
            managed: "a".repeat(64),
            pending: None,
            extra: BTreeMap::new(),
        }
    }
    #[test]
    fn timer_uses_prompt_default_and_preserves_explicit_delay() {
        let default = Policy::parse("").unwrap();
        let text = String::from_utf8(timer(&default)).unwrap();
        assert!(text.contains("OnBootSec=10s\n"));
        assert!(text.contains("AccuracySec=1s\n"));
        let custom = Policy::parse("boot_delay_seconds=90").unwrap();
        assert!(
            String::from_utf8(timer(&custom))
                .unwrap()
                .contains("OnBootSec=90s\n")
        );
        assert!(Policy::parse("boot_delay_seconds=9").is_err());
    }
    #[test]
    fn malformed_journal_cannot_authorize_arbitrary_root_paths() {
        assert!(validate_journal(&BTreeMap::from([("/etc/passwd".into(), entry())])).is_err());
        let mut e = entry();
        e.backup = Some("/etc/shadow".into());
        assert!(validate_journal(&BTreeMap::from([(HELPER.into(), e)])).is_err());
        let mut e = entry();
        e.backup = Some(format!("{DIRECTORY}/originals/../policy"));
        assert!(validate_journal(&BTreeMap::from([(HELPER.into(), e)])).is_err());
    }
    #[test]
    fn owned_assets_preserve_unknown_compatible_metadata() {
        let mut e = entry();
        e.backup = Some(format!("{DIRECTORY}/originals/0"));
        e.extra
            .insert("future".into(), serde_json::json!({"preserve":true}));
        let original: Journal = BTreeMap::from([(HELPER.into(), e)]);
        let restored: Journal =
            serde_json::from_slice(&serde_json::to_vec(&original).unwrap()).unwrap();
        validate_journal(&restored).unwrap();
        assert_eq!(restored[HELPER].extra["future"]["preserve"], true);
    }
}
