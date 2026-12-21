//! Conventional greetd login and sleep authorization.
//! All persistent privileged assets are installed with an owned recovery journal.
use crate::{Result, invalid, process, state};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    time::Duration,
};
const DIR: &str = "/var/lib/desktop-foundation/authentication";
const HELPER: &str = "/usr/local/libexec/desktop-foundation-auth";
const POLICY: &str = "/etc/desktop-foundation/authentication.toml";
const TARGETS: &[(&str, &str)] = &[
    (HELPER, "native/foundation/target/release/foundation-auth"),
    (
        "/etc/pam.d/desktop-foundation-lock",
        "session/authentication/pam-lock",
    ),
    (
        "/etc/systemd/system/greetd.service.d/30-desktop-foundation-auth.conf",
        "session/authentication/greetd.conf",
    ),
    (
        "/etc/systemd/system/desktop-foundation-lock-before-sleep.service",
        "session/authentication/before-sleep.service",
    ),
    (
        "/etc/systemd/system/sleep.target.d/30-desktop-foundation-lock.conf",
        "session/authentication/sleep.conf",
    ),
];
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    #[serde(default)]
    encrypted_login: bool,
    #[serde(default)]
    user: String,
}
fn checked_text(args: &[&str]) -> Result<String> {
    let out = process::checked(
        &args.iter().map(|s| (*s).into()).collect::<Vec<_>>(),
        None,
        Duration::from_secs(3),
        true,
    )?;
    String::from_utf8(out.stdout).map_err(|_| invalid("Invalid system inspection output"))
}
fn hash(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}
fn protected(path: &Path, optional: bool) -> Result<Option<Vec<u8>>> {
    for parent in path.ancestors().skip(1) {
        let info = fs::symlink_metadata(parent)?;
        if !info.is_dir() || info.uid() != 0 || info.mode() & 0o022 != 0 {
            return Err(invalid("Unprotected authentication parent"));
        }
    }
    match fs::symlink_metadata(path) {
        Err(e) if optional && e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
        Ok(info)
            if !info.is_file()
                || info.uid() != 0
                || info.mode() & 0o7022 != 0
                || info.len() > 16 * 1024 * 1024 =>
        {
            Err(invalid("Unprotected authentication file"))
        }
        Ok(_) => Ok(Some(fs::read(path)?)),
    }
}
fn public_parents(path: &Path) -> Result<()> {
    let mut absent = Vec::new();
    for parent in path.ancestors().skip(1) {
        match fs::symlink_metadata(parent) {
            Ok(info) if !info.is_dir() || info.uid() != 0 || info.mode() & 0o022 != 0 => {
                return Err(invalid("Unprotected authentication directory"));
            }
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => absent.push(parent.to_path_buf()),
            Err(e) => return Err(e.into()),
        }
    }
    for parent in absent.iter().rev() {
        fs::create_dir(parent)?;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}
fn user_record(name: &str) -> Result<(u32, u32)> {
    if name.is_empty()
        || name.starts_with('-')
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    {
        return Err(invalid("Invalid login account"));
    }
    let record = checked_text(&["/usr/bin/getent", "passwd", name])?;
    let fields: Vec<_> = record.trim_end().split(':').collect();
    if fields.len() != 7
        || fields[0] != name
        || fields[6].ends_with("nologin")
        || fields[6].ends_with("/false")
    {
        return Err(invalid("No interactive account"));
    }
    let uid: u32 = fields[2]
        .parse()
        .map_err(|_| invalid("Invalid account UID"))?;
    let gid = fields[3]
        .parse()
        .map_err(|_| invalid("Invalid account GID"))?;
    if !(1000..65534).contains(&uid) {
        return Err(invalid("Automatic boot login requires a regular user"));
    }
    Ok((uid, gid))
}
/// Accept only a direct single encrypted root mapping. Layered/multi-device,
/// keyfile and token boot paths retain conventional authentication.
fn conventional_login_config(base: &[u8]) -> Result<()> {
    let config: toml::Value =
        toml::from_str(std::str::from_utf8(base).map_err(|_| invalid("Invalid greetd template"))?)
            .map_err(|_| invalid("Invalid greetd configuration"))?;
    if config.get("initial_session").is_some() {
        return Err(invalid(
            "Custom initial_session requires explicit reconciliation",
        ));
    }
    Ok(())
}

const GREETD_CONFIG: &str = "/etc/greetd/config.toml";

fn prepare_login() -> Result<()> {
    let base = protected(Path::new(GREETD_CONFIG), false)?
        .ok_or_else(|| invalid("Missing greetd configuration"))?;
    // The mounted root and current configuration do not prove how this boot
    // unlocked the disk. Leave account authentication to the normal greeter.
    conventional_login_config(&base)
}
fn user_systemctl(uid: u32, gid: u32, runtime: &str) -> std::process::Command {
    use std::os::unix::process::CommandExt;
    let mut command = std::process::Command::new("/usr/bin/systemctl");
    command
        .arg("--user")
        .env_clear()
        .env("PATH", "/usr/bin")
        .env("XDG_RUNTIME_DIR", runtime)
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path={runtime}/bus"),
        );
    // SAFETY: only async-signal-safe credential changes happen before exec.
    unsafe {
        command.pre_exec(move || {
            if libc::setgroups(0, std::ptr::null()) != 0
                || libc::setresgid(gid, gid, gid) != 0
                || libc::setresuid(uid, uid, uid) != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command
}

fn secure_locker_status(bytes: &[u8]) -> bool {
    let Ok(status) = std::str::from_utf8(bytes) else {
        return false;
    };
    status.lines().any(|line| line == "ActiveState=active")
        && status.lines().any(|line| {
            matches!(
                line,
                "StatusText=Session securely locked" | "StatusText=Fallback locker securely locked"
            )
        })
}

fn before_sleep() -> Result<()> {
    let sessions = checked_text(&[
        "/usr/bin/loginctl",
        "list-sessions",
        "--no-legend",
        "--no-pager",
    ])?;
    let mut users = std::collections::BTreeSet::new();
    for line in sessions.lines() {
        let Some(id) = line.split_whitespace().next() else {
            continue;
        };
        let props = checked_text(&[
            "/usr/bin/loginctl",
            "show-session",
            id,
            "--property=Name",
            "--property=User",
            "--property=Type",
            "--property=Remote",
            "--property=Class",
            "--property=Desktop",
        ])?;
        if props
            .lines()
            .any(|l| l == "Remote=yes" || l == "Class=greeter")
            || !props
                .lines()
                .any(|l| l == "Class=user" || l == "Class=user-early")
        {
            continue;
        }
        if props
            .lines()
            .find_map(|l| l.strip_prefix("User="))
            .and_then(|v| v.parse::<u32>().ok())
            .is_some_and(|uid| !(1000..65534).contains(&uid))
        {
            continue;
        }
        let Some(name) = props.lines().find_map(|l| l.strip_prefix("Name=")) else {
            return Err(invalid("Local Wayland session has no account"));
        };
        let (uid, gid) = user_record(name)?;
        if !users.insert(uid) {
            continue;
        }
        // Only the managed lock service is called. No source paths or user
        // shell commands are evaluated by this root process.
        let runtime = format!("/run/user/{uid}");
        // Inspect the actual managed compositor, even if logind's session
        // was initially classified as a tty.
        if !user_systemctl(uid, gid, &runtime)
            .args(["is-active", "--quiet", "niri.service"])
            .status()?
            .success()
        {
            if props.lines().any(|l| l == "Desktop=niri") {
                return Err(invalid("Cannot inspect the Niri session before sleep"));
            }
            continue;
        }
        let unit = "desktop-foundation-lock.service";
        if !user_systemctl(uid, gid, &runtime)
            .args(["restart", unit])
            .status()?
            .success()
        {
            return Err(invalid("Session lock could not be started; refusing sleep"));
        }
        let status = user_systemctl(uid, gid, &runtime)
            .args([
                "show",
                unit,
                "--property=ActiveState",
                "--property=StatusText",
            ])
            .output()?;
        if !status.status.success() || !secure_locker_status(&status.stdout) {
            return Err(invalid(
                "Session lock could not be confirmed; refusing sleep",
            ));
        }
    }
    Ok(())
}
#[derive(Deserialize, Serialize)]
struct Entry {
    original: Option<String>,
    managed: String,
    backup: Option<PathBuf>,
    original_mode: u32,
    #[serde(default)]
    pending: Option<String>,
}
fn validate_entry(name: &str, entry: &Entry) -> Result<()> {
    if entry.original.is_some() != entry.backup.is_some()
        || entry.original_mode & !0o777 != 0
        || entry.original_mode & 0o022 != 0
        || [&entry.managed]
            .into_iter()
            .chain(entry.original.iter())
            .chain(entry.pending.iter())
            .any(|s| s.len() != 64 || !s.bytes().all(|c| c.is_ascii_hexdigit()))
        || entry.backup.as_ref().is_some_and(|p| {
            *p != Path::new(DIR).join(format!("original-{}", hash(name.as_bytes())))
        })
    {
        return Err(invalid("Invalid authentication recovery entry"));
    }
    Ok(())
}
fn setup(root: &Path, restore: bool, locker_only: bool) -> Result<()> {
    public_parents(&Path::new(DIR).join("lock"))?;
    fs::create_dir_all(DIR)?;
    fs::set_permissions(DIR, fs::Permissions::from_mode(0o700))?;
    let _lock = state::lock(&Path::new(DIR).join("lock"), Duration::from_secs(3))?;
    let journal = Path::new(DIR).join("manifest.json");
    let mut entries: BTreeMap<String, Entry> = match protected(&journal, true)? {
        Some(data) => serde_json::from_slice(&data)?,
        None => BTreeMap::new(),
    };
    let allowed: Vec<&str> = TARGETS
        .iter()
        .map(|(name, _)| *name)
        .chain([POLICY, "/etc/crypttab", "/etc/crypttab.initramfs"])
        .collect();
    if entries.keys().any(|name| !allowed.contains(&name.as_str())) {
        return Err(invalid("Unexpected authentication journal target"));
    }
    for (name, entry) in &entries {
        validate_entry(name, entry)?;
        if let Some(backup) = &entry.backup
            && (backup.parent() != Some(Path::new(DIR))
                || protected(backup, false)?.map(|v| hash(&v)) != entry.original)
        {
            return Err(invalid("Authentication backup changed"));
        }
        let current = protected(Path::new(name), true)?.map(|v| hash(&v));
        if name == POLICY && current.as_ref() != Some(&entry.managed) {
            let bytes = protected(Path::new(POLICY), false)?
                .ok_or_else(|| invalid("Missing administrator authentication policy"))?;
            let _: Policy = toml::from_str(
                std::str::from_utf8(&bytes)
                    .map_err(|_| invalid("Invalid authentication policy"))?,
            )
            .map_err(|_| invalid("Invalid authentication policy"))?;
            continue;
        }
        if current.as_ref() != Some(&entry.managed)
            && current != entry.original
            && current != entry.pending
        {
            return Err(invalid(format!(
                "Authentication file modified outside DF: {name}"
            )));
        }
    }
    if restore {
        // Stop referencing the helper before restoring/removing that helper.
        let mut names: Vec<_> = entries.keys().cloned().collect();
        names.sort_by_key(|n| n == HELPER);
        for name in names {
            let entry = &entries[&name];
            if name == POLICY
                && protected(Path::new(&name), true)?
                    .map(|v| hash(&v))
                    .as_ref()
                    != Some(&entry.managed)
            {
                entries.remove(&name);
                state::atomic(&journal, &serde_json::to_vec_pretty(&entries)?, 0o600)?;
                continue;
            }
            if name.starts_with("/etc/crypttab") {
                state::atomic(&Path::new(DIR).join("rebuild-required"), b"1\n", 0o600)?;
            }
            if let Some(backup) = &entry.backup {
                state::atomic(Path::new(&name), &fs::read(backup)?, entry.original_mode)?;
            } else {
                fs::remove_file(&name)?;
            }
            entries.remove(&name);
            state::atomic(&journal, &serde_json::to_vec_pretty(&entries)?, 0o600)?;
        }
    } else {
        let mut sources = Vec::new();
        for (name, source) in TARGETS {
            if name.contains("greetd.service.d")
                && (locker_only
                    || crate::install::system_display_manager()?.as_deref()
                        != Some("greetd.service"))
            {
                continue;
            }
            let bytes = fs::read(root.join(source))?;
            if *name == HELPER && !bytes.starts_with(b"\x7fELF") {
                return Err(invalid("Build the native authentication helper first"));
            }
            sources.push((
                (*name).to_string(),
                bytes,
                if *name == HELPER { 0o755 } else { 0o644 },
            ));
        }
        for (name, _, _) in &sources {
            public_parents(Path::new(name))?;
            protected(Path::new(name), true)?;
        }
        for (name, bytes, mode) in sources {
            if !entries.contains_key(&name) {
                let original = protected(Path::new(&name), true)?;
                let backup = original
                    .as_ref()
                    .map(|_| Path::new(DIR).join(format!("original-{}", hash(name.as_bytes()))));
                if let (Some(data), Some(path)) = (&original, &backup) {
                    state::atomic(path, data, 0o600)?;
                }
                entries.insert(
                    name.clone(),
                    Entry {
                        original_mode: fs::metadata(&name)
                            .map(|m| m.mode() & 0o777)
                            .unwrap_or(mode),
                        original: original.map(|v| hash(&v)),
                        backup,
                        managed: hash(&bytes),
                        pending: None,
                    },
                );
                state::atomic(&journal, &serde_json::to_vec_pretty(&entries)?, 0o600)?;
            }
            entries.get_mut(&name).expect("inserted").pending = Some(hash(&bytes));
            state::atomic(&journal, &serde_json::to_vec_pretty(&entries)?, 0o600)?;
            let changed = protected(Path::new(&name), true)?.as_deref() != Some(bytes.as_slice());
            if name.starts_with("/etc/crypttab") && changed {
                state::atomic(&Path::new(DIR).join("rebuild-required"), b"1\n", 0o600)?;
            }
            state::atomic(Path::new(&name), &bytes, mode)?;
            entries.get_mut(&name).expect("inserted").managed = hash(&bytes);
            entries.get_mut(&name).expect("inserted").pending = None;
            state::atomic(&journal, &serde_json::to_vec_pretty(&entries)?, 0o600)?;
        }
    }
    // Rebuild through the existing reviewed image workflow; never regenerate a
    // vendor-signed EFI executable. The install wrapper handles this step.
    checked_text(&["/usr/bin/systemctl", "daemon-reload"])?;
    println!("Authentication policy installed/restored. Current login session unchanged.");
    Ok(())
}
pub fn run(root: &Path, args: &[String]) -> Result<()> {
    // SAFETY: UID query has no side effects.
    if unsafe { libc::geteuid() } != 0 {
        return Err(invalid(
            "Authentication setup requires administrator authentication",
        ));
    }
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["install"] => setup(root, false, false),
        ["install", "--locker-only"] => setup(root, false, true),
        ["restore"] => setup(root, true, false),
        ["prepare-login"] => prepare_login(),
        ["greetd"] => {
            prepare_login()?;
            process::replace(&[
                "/usr/bin/greetd".into(),
                "--config".into(),
                GREETD_CONFIG.into(),
            ])
        }
        ["before-sleep"] => before_sleep(),
        _ => Err(invalid(
            "Expected authentication install|restore|prepare-login|before-sleep",
        )),
    }
}

/// Diagnostic entry point only. Never invoke fixture builds with administrator privileges.
pub fn unified(root: &Path, args: &[String]) -> Result<()> {
    use std::process::Command;
    // SAFETY: UID query has no side effects.
    if unsafe { libc::geteuid() } == 0 {
        return Err(invalid("Run df-auth as your desktop user"));
    }
    let dir = root.join("native/unified-auth");
    match args.first().map(String::as_str) {
        Some("status") | None if args.len() <= 1 => {
            if fs::read_to_string("/proc/cmdline")?
                .split_ascii_whitespace()
                .any(|v| v == "df.unified=trial")
            {
                println!("Trial boot requested. Authentication outcome is unverified.");
                let uid = unsafe { libc::geteuid() };
                println!(
                    "Trial keyring handoff marker: {}",
                    if Path::new(&format!("/run/df-oo7-{uid}.cred")).is_file() {
                        "present"
                    } else {
                        "absent"
                    }
                );
                println!(
                    "Login keyring: {}",
                    match crate::keyring::default_collection_locked() {
                        Ok(false) => "unlocked",
                        Ok(true) => "locked",
                        Err(_) => "unavailable",
                    }
                );
            } else {
                if Path::new("/etc/desktop-foundation/unified-boot").is_file() {
                    println!("Trial policy installed. Current boot is conventional.");
                } else {
                    println!("Unified boot login is experimental and inactive.");
                }
            }
            let manager = fs::canonicalize("/etc/systemd/system/display-manager.service")
                .ok()
                .and_then(|path| {
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                });
            println!(
                "Display manager: {}",
                manager.as_deref().unwrap_or("unknown")
            );
            let display = Command::new(dir.join("src/boot-display")).output()?;
            if display.status.success() {
                let info: serde_json::Value = serde_json::from_slice(&display.stdout)?;
                println!(
                    "Connected display card: {}",
                    info["device"]
                        .as_str()
                        .ok_or_else(|| invalid("Invalid display configuration"))?
                );
            } else {
                println!("No unique connected card. Text recovery is required.");
            }
            println!("Run df-auth verify for isolated checks with disposable credentials.");
            Ok(())
        }
        Some("deploy") if args.len() == 1 => trial_operation(&dir, "auto"),
        Some("deploy") if args.len() == 2 => {
            let slot = args[1]
                .parse::<u8>()
                .ok()
                .filter(|v| *v < 32)
                .ok_or_else(|| invalid("Expected an enrolled LUKS2 slot from 0 to 31"))?;
            trial_operation(&dir, &slot.to_string())
        }
        Some("recover-keyring") if args.len() == 1 => trial_operation(&dir, "recover"),
        Some(op @ ("boot-once" | "cancel-boot" | "show-trial" | "hide-trial"))
            if args.len() == 1 =>
        {
            trial_operation(&dir, op)
        }
        Some("remove") if args.len() == 1 => trial_operation(&dir, "remove"),
        Some("prepare") if args.len() == 2 => {
            let slot = args[1]
                .parse::<u8>()
                .ok()
                .filter(|v| *v < 32)
                .ok_or_else(|| invalid("Expected an enrolled LUKS2 slot from 0 to 31"))?;
            let status = Command::new(dir.join("runtime/prepare"))
                .arg(slot.to_string())
                .status()?;
            if !status.success() {
                return Err(invalid(format!("Unified boot staging failed ({status})")));
            }
            Ok(())
        }
        Some("verify") if args.len() == 1 => {
            for (test, opts) in [
                ("display", &[][..]),
                ("runtime", &[][..]),
                ("scene/check", &[][..]),
                ("isolated", &["--systemd"][..]),
                ("migration", &[][..]),
            ] {
                let status = Command::new(dir.join("tests").join(test))
                    .args(opts)
                    .status()?;
                if !status.success() {
                    return Err(invalid(format!(
                        "Unified authentication check {test} failed ({status})"
                    )));
                }
            }
            println!(
                "Isolated checks passed. Live device mapping, login and recovery remain unverified."
            );
            Ok(())
        }
        _ => Err(invalid(
            "Usage: df-auth status|verify|prepare SLOT|deploy [SLOT]|recover-keyring|boot-once|cancel-boot|show-trial|hide-trial|remove",
        )),
    }
}

fn trial_operation(dir: &Path, op: &str) -> Result<()> {
    let status = std::process::Command::new(dir.join("runtime/deploy"))
        .arg(op)
        .status()?;
    if !status.success() {
        return Err(invalid(format!("Unified boot operation failed ({status})")));
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recovery_entries_reject_missing_originals_and_unsafe_modes() {
        let mut entry = Entry {
            original: None,
            managed: hash(b"managed"),
            backup: None,
            original_mode: 0o644,
            pending: None,
        };
        assert!(validate_entry(POLICY, &entry).is_ok());
        entry.original_mode = 0o4777;
        assert!(validate_entry(POLICY, &entry).is_err());
        entry.original_mode = 0o644;
        entry.backup = Some(PathBuf::from("/etc/shadow"));
        assert!(validate_entry(POLICY, &entry).is_err());
    }
    #[test]
    fn sleep_requires_active_locker_and_positive_readback() {
        assert!(!secure_locker_status(
            b"ActiveState=inactive\nStatusText=Session securely locked\n"
        ));
        assert!(!secure_locker_status(b"ActiveState=active\nStatusText=\n"));
        assert!(secure_locker_status(
            b"ActiveState=active\nStatusText=Session securely locked\n"
        ));
        assert!(secure_locker_status(
            b"ActiveState=active\nStatusText=Fallback locker securely locked\n"
        ));
    }
    #[test]
    fn managed_login_preserves_the_password_greeter_and_rejects_autologin() {
        let conventional = b"[default_session]\nuser='greeter'\ncommand='tuigreet'\n";
        assert!(conventional_login_config(conventional).is_ok());
        let mut automatic = conventional.to_vec();
        automatic.extend_from_slice(b"[initial_session]\nuser='account'\ncommand='niri-session'\n");
        assert!(conventional_login_config(&automatic).is_err());
    }
}
