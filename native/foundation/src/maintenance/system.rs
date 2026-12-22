use super::{
    engine::{Deferral, NextCheck, Runtime},
    *,
};
use crate::state;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        io::AsRawFd,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
const LIMIT: u64 = 16 * 1024 * 1024;
static STOP_REQUESTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub(super) fn require_root() -> Result<()> {
    if unsafe { libc::geteuid() } != 0 {
        Err(invalid(
            "Administrator authentication is required for system maintenance setup",
        ))
    } else {
        Ok(())
    }
}
pub(super) fn protected(path: &Path) -> Result<()> {
    if !path.is_absolute() {
        return Err(invalid("Protected path must be absolute"));
    }
    for p in path.ancestors() {
        match fs::symlink_metadata(p) {
            Ok(m) if m.file_type().is_symlink() || m.uid() != 0 || m.mode() & 0o022 != 0 => {
                return Err(invalid(format!(
                    "Unprotected maintenance path: {}",
                    p.display()
                )));
            }
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
pub(super) fn read(path: &Path, limit: u64) -> Result<Vec<u8>> {
    protected(path)?;
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)?;
    let m = f.metadata()?;
    if !m.is_file() || m.uid() != 0 || m.len() > limit {
        return Err(invalid("Expected bounded root-owned maintenance file"));
    }
    let mut b = vec![];
    f.take(limit + 1).read_to_end(&mut b)?;
    if b.len() as u64 > limit {
        return Err(invalid("Maintenance file grew beyond its limit"));
    }
    Ok(b)
}
pub(super) fn directory(path: &Path, mode: u32) -> Result<()> {
    protected(path)?;
    if !path.exists() {
        if let Some(parent) = path.parent() {
            directory(parent, 0o755)?;
        }
        fs::create_dir(path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    }
    protected(path)?;
    if !path.is_dir() {
        return Err(invalid("Expected maintenance directory"));
    }
    Ok(())
}
pub(super) fn atomic(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    protected(path)?;
    directory(
        path.parent()
            .ok_or_else(|| invalid("Missing maintenance parent"))?,
        0o755,
    )?;
    state::atomic(path, bytes, mode)
}
pub(super) fn digest(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}
fn lock() -> Result<Option<File>> {
    directory(Path::new(DIRECTORY), 0o755)?;
    let p = Path::new(DIRECTORY).join("lock");
    protected(&p)?;
    let f = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(p)?;
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let error = std::io::Error::last_os_error();
        if error.kind() == std::io::ErrorKind::WouldBlock {
            return Ok(None);
        }
        return Err(error.into());
    }
    Ok(Some(f))
}
pub(super) fn read_report() -> Result<Report> {
    let current = Path::new(REPORT);
    let legacy = Path::new(LEGACY_REPORT);
    let p = if current.try_exists()? {
        current
    } else {
        match legacy.try_exists() {
            Ok(true) => legacy,
            Ok(false) => return Ok(Report::default()),
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                return Ok(Report::default());
            }
            Err(error) => return Err(error.into()),
        }
    };
    let mut report: Report = serde_json::from_slice(&read(p, LIMIT)?)?;
    if report.schema != 1 {
        return Err(invalid("Unsupported maintenance report schema"));
    }
    reconcile_retention(&mut report);
    Ok(report)
}

// Older versions published success, then paused future runs if pruning hit
// Snapper's config lock. Never clear a failed or unfinished transaction.
fn reconcile_retention(report: &mut Report) {
    if report.phase == Phase::ManualIntervention
        && report.current.is_none()
        && report
            .message
            .strip_prefix("Maintenance requires attention: /usr/bin/snapper failed:")
            .is_some_and(|s| s.trim() == "Config is in use.")
        && report
            .history
            .iter()
            .find(|t| t.source == "df")
            .is_some_and(|t| {
                t.outcome == "success"
                    && t.error.is_none()
                    && t.finished_at.is_some()
                    && t.recovery.as_ref().is_some_and(|r| r.verified)
            })
    {
        report.phase = Phase::Success;
        report.message =
            "Maintenance completed. Old recovery snapshots retained while Snapper was busy.".into();
    }
}

fn prune_snapshot(
    mut delete: impl FnMut() -> Result<Output>,
    wait: impl Fn(Duration),
) -> Result<bool> {
    for delay in [0, 1, 2, 4] {
        if delay != 0 {
            wait(Duration::from_secs(delay));
        }
        let output = delete()?;
        if output.success {
            return Ok(true);
        }
        if output.text.trim() != "Config is in use." {
            return Err(invalid(format!(
                "Snapper snapshot deletion failed: {}",
                diagnostic(&output.text)
            )));
        }
    }
    Ok(false)
}
fn diagnostic(text: &str) -> String {
    const KEEP: usize = 8192;
    if text.len() <= KEEP {
        return text.to_owned();
    }
    let mut start = text.len() - KEEP;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!("[Earlier diagnostic output omitted]\n{}", &text[start..])
}
fn report_bytes(report: &Report) -> Result<Vec<u8>> {
    let mut projection = report.clone();
    projection.message = diagnostic(&projection.message);
    for transaction in projection
        .current
        .iter_mut()
        .chain(projection.history.iter_mut())
    {
        if let Some(error) = &mut transaction.error {
            *error = diagnostic(error);
        }
        for error in transaction.service_restarts.failed.values_mut() {
            *error = diagnostic(error);
        }
    }
    let bytes = serde_json::to_vec(&projection)?;
    if bytes.len() as u64 > LIMIT {
        return Err(invalid(
            "Maintenance history exceeded its limit; existing report preserved",
        ));
    }
    Ok(bytes)
}
fn publish(report: &Report) -> Result<()> {
    atomic(Path::new(REPORT), &report_bytes(report)?, 0o644)
}
pub(super) fn policy() -> Result<Policy> {
    Policy::parse(
        std::str::from_utf8(&read(Path::new(POLICY), 65536)?)
            .map_err(|_| invalid("Maintenance policy is not UTF-8"))?,
    )
}
#[derive(Debug)]
struct Output {
    success: bool,
    code: Option<i32>,
    text: String,
}
fn capture(mut r: impl Read) -> std::io::Result<Vec<u8>> {
    let mut out = vec![];
    let mut buf = [0; 8192];
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if out.len() + n > LIMIT as usize {
            let remove = (out.len() + n - LIMIT as usize).min(out.len());
            out.drain(..remove);
        }
        out.extend_from_slice(&buf[..n]);
    }
    Ok(out)
}
fn command(program: &str, args: &[&str], extra: &[(&str, &str)]) -> Result<Output> {
    protected(Path::new(program))?;
    let mut child = Command::new(program)
        .args(args)
        .env_clear()
        .env("PATH", "/usr/bin")
        .env("HOME", "/root")
        .env("LANG", "C")
        .env("LC_ALL", "C")
        .envs(extra.iter().copied())
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let a = std::thread::spawn(move || capture(stdout));
    let b = std::thread::spawn(move || capture(stderr));
    // Deliberately no package deadline. systemd sends stop to this parent only;
    // its handler defers cancellation until the child and hooks have exited.
    let status = child.wait()?;
    let stdout = a
        .join()
        .map_err(|_| invalid("Maintenance output reader failed"))??;
    let stderr = b
        .join()
        .map_err(|_| invalid("Maintenance error reader failed"))??;
    let mut text = String::from_utf8_lossy(&stdout).into_owned();
    if !stderr.is_empty() {
        text.push('\n');
        text.push_str(&String::from_utf8_lossy(&stderr));
    }
    Ok(Output {
        success: status.success(),
        code: status.code(),
        text,
    })
}
pub(super) fn checked(program: &str, args: &[&str]) -> Result<String> {
    let o = command(program, args, &[])?;
    if !o.success {
        return Err(invalid(format!(
            "{} failed: {}",
            program,
            o.text
                .chars()
                .rev()
                .take(2000)
                .collect::<String>()
                .chars()
                .rev()
                .collect::<String>()
        )));
    }
    Ok(o.text)
}
extern "C" fn defer_stop(_: libc::c_int) {
    STOP_REQUESTED.store(true, std::sync::atomic::Ordering::Relaxed);
}
fn defer_signals() -> Result<()> {
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = defer_stop as *const () as usize;
        action.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut action.sa_mask);
        for signal in [libc::SIGTERM, libc::SIGINT] {
            if libc::sigaction(signal, &action, std::ptr::null_mut()) != 0 {
                return Err(std::io::Error::last_os_error().into());
            }
        }
    }
    Ok(())
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn has_default_route(v4: &str, v6: &str) -> bool {
    let usable = |interface: &str, flags: &str| {
        interface != "lo"
            && u32::from_str_radix(flags, 16)
                .is_ok_and(|flags| flags & 1 != 0 && flags & 0x200 == 0)
    };
    v4.lines().any(|line| {
        let fields: Vec<_> = line.split_whitespace().collect();
        fields.len() >= 8
            && fields[1] == "00000000"
            && fields[7] == "00000000"
            && usable(fields[0], fields[3])
    }) || v6.lines().any(|line| {
        let fields: Vec<_> = line.split_whitespace().collect();
        fields.len() == 10
            && fields[0] == "00000000000000000000000000000000"
            && fields[1] == "00"
            && usable(fields[9], fields[8])
    })
}
fn wait_for_network_retry(started: Instant) -> bool {
    let budget = Duration::from_secs(60);
    if started.elapsed() >= budget {
        return false;
    }
    let delay = Instant::now();
    while delay.elapsed() < Duration::from_secs(5) {
        if started.elapsed() >= budget || STOP_REQUESTED.load(std::sync::atomic::Ordering::Relaxed)
        {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    started.elapsed() < budget && !STOP_REQUESTED.load(std::sync::atomic::Ordering::Relaxed)
}
// Inspect only system-owned ELF files. Never launch a desktop session as root
// or consult the user's environment, compositor configuration or plugins.
pub(super) fn check_session_links() -> Result<()> {
    for binary in [
        "/usr/bin/niri",
        "/usr/bin/greetd",
        "/usr/bin/quickshell",
        "/usr/bin/swaylock",
        "/usr/local/libexec/desktop-foundation-auth",
        "/usr/local/libexec/desktop-foundation-auth-ui",
    ] {
        let path = Path::new(binary);
        if binary != "/usr/bin/niri" && !path.try_exists()? {
            continue;
        }
        protected(path)?;
        checked("/usr/lib/ld-linux-x86-64.so.2", &["--list", binary])
            .map_err(|e| invalid(format!("Do not log out or restart. Repair {binary}: {e}")))?;
    }
    Ok(())
}

struct System;
impl Runtime for System {
    fn now(&self) -> u64 {
        now()
    }
    fn boot_id(&self) -> Result<String> {
        Ok(fs::read_to_string("/proc/sys/kernel/random/boot_id")?
            .trim()
            .to_owned())
    }
    fn publish(&mut self, report: &Report) -> Result<()> {
        publish(report)
    }
    fn external(&mut self) -> Result<Vec<Transaction>> {
        external_history()
    }
    fn deferral(&mut self, p: &Policy) -> Result<Option<Deferral>> {
        if STOP_REQUESTED.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(Some(Deferral::Other(
                "Maintenance stop requested; no new package work will start".into(),
            )));
        }
        if Path::new("/var/lib/pacman/db.lck").exists() {
            return Ok(Some(Deferral::Other(
                "Another package transaction is active".into(),
            )));
        }
        let routes = fs::read_to_string("/proc/net/route").unwrap_or_default();
        let v6 = fs::read_to_string("/proc/net/ipv6_route").unwrap_or_default();
        if !has_default_route(&routes, &v6) {
            return Ok(Some(Deferral::Network));
        }
        if p.defer_gaming {
            for entry in fs::read_dir("/proc")?.take(65536) {
                let e = entry?;
                if !e
                    .file_name()
                    .to_string_lossy()
                    .bytes()
                    .all(|b| b.is_ascii_digit())
                {
                    continue;
                }
                if let Ok(name) = fs::read_to_string(e.path().join("comm"))
                    && p.high_priority_processes.iter().any(|n| {
                        n == name.trim() || n.chars().take(15).collect::<String>() == name.trim()
                    })
                {
                    return Ok(Some(Deferral::Other(
                        "Maintenance deferred while a game is running".into(),
                    )));
                }
            }
        }
        Ok(None)
    }
    fn check_updates(&mut self) -> Result<bool> {
        for executable in [
            "/usr/bin/checkupdates",
            "/usr/bin/fakeroot",
            "/usr/bin/pacman",
            "/usr/bin/pacman-conf",
        ] {
            protected(Path::new(executable))?;
        }
        directory(Path::new("/var/cache/desktop-foundation"), 0o755)?;
        directory(
            Path::new("/var/cache/desktop-foundation/checkupdates"),
            0o700,
        )?;
        let o = command(
            "/usr/bin/timeout",
            &[
                "--signal=TERM",
                "--kill-after=5",
                "180",
                "/usr/bin/checkupdates",
                "--nocolor",
            ],
            &[(
                "CHECKUPDATES_DB",
                "/var/cache/desktop-foundation/checkupdates",
            )],
        )?;
        match o.code {
            Some(0) => Ok(!o.text.trim().is_empty()),
            Some(2) => Ok(false),
            _ => Err(invalid(format!(
                "Repository check failed ({:?}): {}",
                o.code, o.text
            ))),
        }
    }

    fn packages(&mut self) -> Result<Packages> {
        parse_packages(&checked("/usr/bin/pacman", &["-Q"])?)
    }
    fn recovery(&mut self, id: &str) -> Result<Recovery> {
        recovery(id)
    }
    fn upgrade(&mut self) -> Result<()> {
        // Validate every effective repository signature policy, not only globals.
        let global = checked("/usr/bin/pacman-conf", &["SigLevel"])?;
        let repos = checked("/usr/bin/pacman-conf", &["--repo-list"])?;
        for repo in repos.lines() {
            if !package_name(repo) {
                return Err(invalid("Invalid pacman repository name"));
            }
            let sig = checked("/usr/bin/pacman-conf", &["--repo", repo, "SigLevel"])?;
            if !signed_policy(&global, &sig) {
                return Err(invalid(
                    "Unattended upgrades require trusted package signatures in every repository",
                ));
            }
        }
        let id = read_report()?
            .current
            .ok_or_else(|| invalid("Missing maintenance transaction"))?
            .id;
        let guard_path = Path::new(DIRECTORY).join("guard.json");
        if !guard_path.exists()
            || serde_json::from_slice::<serde_json::Value>(&read(&guard_path, 65536)?)?["id"] != id
        {
            atomic(
                &guard_path,
                &serde_json::to_vec(
                    &serde_json::json!({"id":id,"fingerprint":package_fingerprint(&self.packages()?)}),
                )?,
                0o600,
            )?;
        }
        let output = command(
            "/usr/bin/pacman",
            &["-Syu", "--noconfirm"],
            &[("DF_MAINTENANCE_TRANSACTION", &id)],
        )?;
        if !output.success {
            return Err(invalid(output.text));
        }
        Ok(())
    }
    fn validate(&mut self) -> Result<()> {
        checked("/usr/bin/pacman", &["-Dk"])?;
        check_session_links()?;
        if Path::new("/etc/systemd/system/desktop-foundation-boot-refresh.service").exists() {
            for _ in 0..60 {
                let text = checked(
                    "/usr/bin/systemctl",
                    &[
                        "show",
                        "desktop-foundation-boot-refresh.service",
                        "--property=ActiveState,Result,ExecMainStatus",
                    ],
                )?;
                if text.contains("ActiveState=active") || text.contains("ActiveState=activating") {
                    std::thread::sleep(Duration::from_secs(5));
                    continue;
                }
                if !text.contains("Result=success") || !text.contains("ExecMainStatus=0") {
                    return Err(invalid(
                        "DF boot refresh failed; inspect its journal before cleanup",
                    ));
                }
                return Ok(());
            }
            return Err(invalid(
                "DF boot refresh is still pending; cleanup deferred",
            ));
        }
        Ok(())
    }
    fn orphans(&mut self) -> Result<Vec<String>> {
        let o = command("/usr/bin/pacman", &["-Qdtq"], &[])?;
        if !o.success && !o.text.trim().is_empty() {
            return Err(invalid(o.text));
        }
        let foreign = command("/usr/bin/pacman", &["-Qmq"], &[])?;
        if !matches!(foreign.code, Some(0) | Some(1))
            || (foreign.code == Some(1) && !foreign.text.trim().is_empty())
        {
            return Err(invalid("Cannot identify foreign packages"));
        }
        let names = o
            .text
            .lines()
            .filter(|n| !foreign.text.lines().any(|f| f == *n))
            .map(str::to_string)
            .collect::<Vec<_>>();
        if names.len() > 4096 || names.iter().any(|n| !package_name(n)) {
            return Err(invalid("Invalid orphan package list"));
        }
        Ok(names)
    }
    fn remove(&mut self, names: &[String], expected: &Packages) -> Result<()> {
        if STOP_REQUESTED.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(invalid("Stop requested; orphan cleanup deferred"));
        }
        // No recursive removal. Pacman's dependency solver retains final veto.
        if Path::new("/var/lib/pacman/db.lck").exists() {
            return Err(invalid(
                "Another package transaction started; orphan cleanup deferred",
            ));
        }
        if self.packages()? != *expected {
            return Err(invalid(
                "Package state changed after recovery; orphan removal cancelled",
            ));
        }
        let current = self.orphans()?;
        if names.iter().any(|n| !current.contains(n)) {
            return Err(invalid("Orphan selection changed; cleanup deferred"));
        }
        let mut args = vec!["-R", "--noconfirm", "--"];
        args.extend(names.iter().map(String::as_str));
        let id = read_report()?
            .current
            .ok_or_else(|| invalid("Missing maintenance transaction"))?
            .id;
        atomic(
            &Path::new(DIRECTORY).join("guard.json"),
            &serde_json::to_vec(
                &serde_json::json!({"id":id,"fingerprint":package_fingerprint(expected),"orphans":names}),
            )?,
            0o600,
        )?;
        let output = command(
            "/usr/bin/pacman",
            &args,
            &[("DF_MAINTENANCE_TRANSACTION", &id)],
        )?;
        if !output.success {
            return Err(invalid(output.text));
        }
        Ok(())
    }
    fn clean_cache(&mut self, keep: u32) -> Result<CacheCleanup> {
        if Path::new("/var/lib/pacman/db.lck").exists() {
            return Err(invalid(
                "Another package transaction started; cache cleanup deferred",
            ));
        }
        let before = cache_files()?;
        let cleanup = (|| -> Result<()> {
            checked("/usr/bin/paccache", &["-r", "-k", &keep.to_string()])?;
            checked("/usr/bin/paccache", &["-r", "-u", "-k", "0"])?;
            Ok(())
        })();
        let after = cache_files()?;
        Ok(CacheCleanup {
            reclaimed: before
                .iter()
                .filter(|(path, _)| !after.contains_key(*path))
                .map(|(_, size)| size)
                .sum(),
            error: cleanup.err().map(|error| error.to_string()),
        })
    }
    fn restart_services(&mut self) -> Result<ServiceRestarts> {
        restart_updated_services()
    }
    fn reboot_recommended(&mut self) -> Result<bool> {
        let release = fs::read_to_string("/proc/sys/kernel/osrelease")?;
        Ok(!Path::new("/usr/lib/modules").join(release.trim()).is_dir()
            || Path::new("/run/reboot-required").exists())
    }
    fn retain_recovery(&mut self, history: &[Transaction], limit: usize) -> Result<()> {
        let dir = Path::new(DIRECTORY).join("recovery");
        if !dir.exists() {
            return Ok(());
        }
        let mut bundles = vec![];
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let value: serde_json::Value = serde_json::from_slice(&read(&path, 65536)?)?;
            let recovery: Recovery = serde_json::from_value(value["recovery"].clone())?;
            let id = path
                .file_stem()
                .and_then(|s| s.to_str())
                .ok_or_else(|| invalid("Invalid recovery bundle name"))?
                .to_owned();
            if !id.starts_with("df-")
                || !package_name(&id)
                || recovery.boot_archive != dir.join(format!("{id}.tar")).to_string_lossy()
            {
                return Err(invalid("Unexpected recovery bundle path"));
            }
            bundles.push((
                value["created_at"].as_u64().unwrap_or(0),
                id,
                path,
                recovery,
            ));
        }
        bundles.sort_by_key(|v| std::cmp::Reverse(v.0));
        let last_success = history
            .iter()
            .find(|t| t.outcome == "success" && t.recovery.is_some())
            .and_then(|t| t.recovery.as_ref())
            .map(|r| r.boot_archive.as_str());
        for (_, id, manifest, recovery) in bundles.into_iter().skip(limit) {
            if last_success == Some(recovery.boot_archive.as_str()) {
                continue;
            }
            let Some((config, number)) = recovery.snapshot.split_once(':') else {
                return Err(invalid("Invalid owned recovery snapshot"));
            };
            if !package_name(config)
                || number.is_empty()
                || !number.bytes().all(|b| b.is_ascii_digit())
            {
                return Err(invalid("Invalid owned recovery snapshot"));
            }
            let snapshot = Path::new("/.snapshots").join(number);
            if snapshot.try_exists()?
                && !prune_snapshot(
                    || {
                        let info = String::from_utf8(read(&snapshot.join("info.xml"), 65536)?)
                            .map_err(|_| invalid("Invalid snapshot metadata"))?;
                        if !info
                            .contains(&format!("<description>DF maintenance {id}</description>"))
                        {
                            return Err(invalid(
                                "Recovery snapshot is no longer DF-owned; retained",
                            ));
                        }
                        command("/usr/bin/snapper", &["-c", config, "delete", number], &[])
                    },
                    std::thread::sleep,
                )?
            {
                eprintln!(
                    "Snapper busy. Retaining remaining recovery bundles until the next successful maintenance run."
                );
                break;
            }
            protected(Path::new(&recovery.boot_archive))?;
            fs::remove_file(&recovery.boot_archive)?;
            fs::remove_file(manifest)?;
        }
        Ok(())
    }
}
fn parse_packages(text: &str) -> Result<Packages> {
    let mut result = Packages::new();
    for line in text.lines() {
        let Some((name, version)) = line.split_once(' ') else {
            return Err(invalid("Invalid installed package readback"));
        };
        if !package_name(name)
            || version.is_empty()
            || result.insert(name.into(), version.into()).is_some()
        {
            return Err(invalid("Invalid installed package readback"));
        }
    }
    Ok(result)
}
const RESTART_EXCLUSIONS: &[&str] = &[
    "gdm.service",
    "plasmalogin.service",
    "sddm.service",
    "lightdm.service",
    "lxdm.service",
    "slim.service",
    "xdm.service",
    "greetd.service",
    "nodm.service",
    "ly.service",
    "lemurs.service",
    "display-manager.service",
    "dbus.service",
    "dbus-broker.service",
    "systemd-logind.service",
    "auditd.service",
    "desktop-foundation-.*.service",
    "getty@.*.service",
    "user@.*.service",
];
fn restartable_service(name: &str) -> bool {
    name.len() <= 255
        && name.ends_with(".service")
        && name.len() > ".service".len()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@._:+-".contains(&b))
        && !name.starts_with('-')
        && !name.starts_with("getty@")
        && !name.starts_with("user@")
        && !name.starts_with("desktop-foundation-")
        && !RESTART_EXCLUSIONS.contains(&name)
}
fn parse_restart_candidates(text: &str) -> Result<Vec<String>> {
    let mut names = vec![];
    let mut sections = 0;
    let mut declared = 0usize;
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if line.starts_with(":: ") || line == "-------8<-------------------------------8<---------"
        {
            continue;
        }
        if let Some(count) = line.strip_prefix("Found: ") {
            let count: usize = count
                .parse()
                .map_err(|_| invalid("Invalid service discovery count"))?;
            declared = declared
                .checked_add(count)
                .filter(|count| *count <= 256)
                .ok_or_else(|| invalid("Service discovery exceeded its bounds"))?;
            sections += 1;
            continue;
        }
        if let Some(name) = line
            .strip_prefix('\'')
            .and_then(|line| line.strip_suffix('\''))
        {
            if name.len() > 255
                || !name.ends_with(".service")
                || name.starts_with('-')
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"@._:+-".contains(&b))
            {
                return Err(invalid("Invalid service discovery name"));
            }
            names.push(name.to_owned());
            continue;
        }
        return Err(invalid(format!(
            "Service discovery failed: {}",
            diagnostic(line)
        )));
    }
    if sections != 2 || names.len() != declared {
        return Err(invalid(
            "Incomplete service discovery output; no services restarted",
        ));
    }
    names.sort();
    names.dedup();
    Ok(names)
}
fn system_service_state<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let active = text.lines().any(|line| line == "ActiveState=active");
    let group = text
        .lines()
        .find_map(|line| line.strip_prefix("ControlGroup="))?;
    (active
        && group.rsplit('/').next() == Some(name)
        && group.starts_with("/system.slice/")
        && !group.contains("/user.slice/")
        && !group.contains("/machine.slice/"))
    .then_some(group)
}
fn restart_updated_services() -> Result<ServiceRestarts> {
    checked("/usr/bin/systemctl", &["daemon-reload"])?;
    let mut args = vec!["-F", "-P", "-R", "-L", "-U", "-M"];
    for excluded in RESTART_EXCLUSIONS {
        args.extend(["-i", excluded]);
    }
    let output = checked("/usr/bin/checkservices", &args)?;
    let names = parse_restart_candidates(&output)?;
    let mut result = ServiceRestarts::default();
    for name in names.into_iter().filter(|name| restartable_service(name)) {
        let restarted = (|| -> Result<()> {
            if STOP_REQUESTED.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(invalid(
                    "Maintenance stop requested; service was not restarted",
                ));
            }
            let state = || {
                checked(
                    "/usr/bin/systemctl",
                    &["show", "--property=ControlGroup,ActiveState", "--", &name],
                )
            };
            let before = state()?;
            let group = system_service_state(&before, &name).ok_or_else(|| {
                invalid("Service is not an active system service; restart cancelled")
            })?;
            checked("/usr/bin/systemctl", &["try-restart", "--", &name])?;
            let after = state()?;
            if system_service_state(&after, &name) != Some(group) {
                return Err(invalid(
                    "Service did not return to its active system cgroup",
                ));
            }
            Ok(())
        })();
        match restarted {
            Ok(()) => result.restarted.push(name),
            Err(error) => {
                result.failed.insert(name, diagnostic(&error.to_string()));
            }
        }
    }
    Ok(result)
}
fn cache_files() -> Result<BTreeMap<PathBuf, u64>> {
    let mut result = BTreeMap::new();
    for cache in checked("/usr/bin/pacman-conf", &["CacheDir"])?.lines() {
        let path = Path::new(cache);
        protected(path)?;
        if !path.exists() {
            continue;
        }
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let info = fs::symlink_metadata(entry.path())?;
            if info.is_file() {
                result.insert(entry.path(), info.len());
            }
            if result.len() > 100000 {
                return Err(invalid("Package cache exceeds supported accounting bounds"));
            }
        }
    }
    Ok(result)
}

fn recovery(id: &str) -> Result<Recovery> {
    if !id.starts_with("df-") || !package_name(id) {
        return Err(invalid("Invalid recovery identifier"));
    }
    let fs_type = checked(
        "/usr/bin/findmnt",
        &["--noheadings", "--output", "FSTYPE", "--target", "/"],
    )?;
    if fs_type.trim() != "btrfs" {
        return Err(invalid(
            "Automatic recovery requires a Btrfs root with Snapper",
        ));
    }
    let mut configs = vec![];
    for e in fs::read_dir("/etc/snapper/configs")? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        if !package_name(&name) {
            continue;
        }
        let text = String::from_utf8(read(&e.path(), 65536)?)
            .map_err(|_| invalid("Invalid Snapper configuration"))?;
        if text
            .lines()
            .any(|l| l.trim() == "SUBVOLUME=\"/\"" || l.trim() == "SUBVOLUME=/")
        {
            configs.push(name);
        }
    }
    if configs.len() != 1 {
        return Err(invalid(
            "Exactly one root Snapper configuration is required",
        ));
    }
    let mount = checked("/usr/bin/findmnt", &["--json", "--output", "TARGET,FSTYPE"])?;
    let data: serde_json::Value = serde_json::from_str(&mount)?;
    let mut mounts = vec!["/boot".to_string()];
    fn collect(v: &serde_json::Value, out: &mut Vec<String>) -> Result<()> {
        if let Some(rows) = v.as_array() {
            for row in rows {
                if let Some(target) = row["target"].as_str()
                    && ["/boot", "/boot/efi", "/efi"].contains(&target)
                {
                    out.push(target.into());
                }
                collect(&row["children"], out)?;
            }
        }
        Ok(())
    }
    collect(&data["filesystems"], &mut mounts)?;
    mounts.sort();
    mounts.dedup();
    if !Path::new("/boot").is_dir() {
        return Err(invalid("Boot files are unavailable"));
    }
    for path in &mounts {
        protected(Path::new(path))?;
    }
    let fingerprint = package_fingerprint(&System.packages()?);
    atomic(
        &Path::new(DIRECTORY).join("guard.json"),
        &serde_json::to_vec(&serde_json::json!({"id":id,"fingerprint":fingerprint}))?,
        0o600,
    )?;
    let dir = Path::new(DIRECTORY).join("recovery");
    directory(&dir, 0o700)?;
    let archive = dir.join(format!("{id}.tar"));
    if archive.exists() {
        return Err(invalid(
            "Recovery archive already exists; refusing overwrite",
        ));
    }
    let mut args = vec![
        "--acls",
        "--xattrs",
        "--numeric-owner",
        "--one-file-system",
        "-cpf",
        archive.to_str().unwrap(),
    ];
    // command() already starts in /. An absolute tar -C / is denied by the
    // stock AppArmor tar profile, which permits descendants but not / itself.
    args.extend(mounts.iter().map(|s| s.trim_start_matches('/')));
    checked("/usr/bin/tar", &args)?;
    protected(&archive)?;
    fs::set_permissions(&archive, fs::Permissions::from_mode(0o600))?;
    let mut file = File::open(&archive)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)?;
    let hash = format!("{:x}", hasher.finalize());
    // Compare archive contents with live boot files before any package mutation.
    checked(
        "/usr/bin/tar",
        &[
            "--acls",
            "--xattrs",
            "--numeric-owner",
            "--compare",
            "-f",
            archive.to_str().unwrap(),
        ],
    )?;
    let number = checked(
        "/usr/bin/snapper",
        &[
            "-c",
            &configs[0],
            "create",
            "--type",
            "single",
            "--description",
            &format!("DF maintenance {id}"),
            "--print-number",
        ],
    )?;
    let number = number.trim();
    if number == "0" || number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid("Snapper returned an invalid snapshot number"));
    }
    let snapshot = Path::new("/.snapshots").join(number).join("snapshot");
    protected(&snapshot)?;
    checked(
        "/usr/bin/btrfs",
        &["subvolume", "show", snapshot.to_str().unwrap()],
    )?;
    if checked(
        "/usr/bin/btrfs",
        &["property", "get", "-ts", snapshot.to_str().unwrap(), "ro"],
    )?
    .trim()
        != "ro=true"
    {
        return Err(invalid("Root recovery snapshot is not read-only"));
    }
    if !snapshot.join("etc/pacman.conf").is_file() {
        return Err(invalid("Root snapshot is incomplete"));
    }
    let result = Recovery {
        snapshot: format!("{}:{number}", configs[0]),
        boot_archive: archive.to_string_lossy().into_owned(),
        verified: true,
        boot_tested: false,
    };
    atomic(
        &archive.with_extension("json"),
        &serde_json::to_vec_pretty(
            &serde_json::json!({"recovery":result,"sha256":hash,"mounts":mounts,"created_at":now()}),
        )?,
        0o600,
    )?;
    File::open(&archive)?.sync_all()?;
    Ok(result)
}
pub(super) fn run(mode: engine::Mode) -> Result<()> {
    require_root()?;
    let Some(_lock) = lock()? else {
        return Ok(());
    };
    defer_signals()?;
    let mut report = read_report()?;
    let started = Instant::now();
    loop {
        let p = match policy() {
            Ok(p) => p,
            Err(error) => {
                report.phase = Phase::ManualIntervention;
                report.message = format!("Invalid maintenance policy: {error}");
                report.updated_at = now();
                publish(&report)?;
                return Err(error);
            }
        };
        let execution = match mode {
            engine::Mode::Normal => engine::execute(&mut System, &p, &mut report),
            engine::Mode::FinishOnly => engine::execute_mode(&mut System, &p, &mut report, mode),
        };
        match execution {
            Ok(NextCheck::RetryNetwork) => {
                if !wait_for_network_retry(started) {
                    return Ok(());
                }
            }
            Ok(NextCheck::Scheduled) => return Ok(()),
            Err(error) => {
                report.phase = Phase::ManualIntervention;
                report.message = format!("Maintenance requires attention: {error}");
                report.updated_at = now();
                if let Some(mut tx) = report.current.take() {
                    tx.finished_at = Some(now());
                    tx.outcome = "partial".into();
                    tx.error = Some(error.to_string());
                    report.history.insert(0, tx);
                    report.history.truncate(p.history_limit);
                }
                publish(&report)?;
                return Err(error);
            }
        }
    }
}
pub(super) fn observe() -> Result<()> {
    // Pacman invokes this inside its own transaction. Never wait for our parent.
    let Some(_lock) = lock()? else {
        return Ok(());
    };
    let p = policy()?;
    let mut report = read_report()?;
    report.notify_failures = p.notify_failures;
    report.notify_reboot = p.notify_reboot;
    report.import_external(external_history()?, p.history_limit);
    if let Err(error) = check_session_links() {
        report.reboot_recommended = false;
        if !matches!(
            report.phase,
            Phase::ManualIntervention | Phase::Interrupted | Phase::Failed
        ) {
            report.phase = Phase::ManualIntervention;
            report.message = error.to_string();
        }
        eprintln!("{error}");
    }
    report.updated_at = now();
    publish(&report)
}
fn signed_policy(global: &str, repository: &str) -> bool {
    let effective = if repository.trim().is_empty() {
        global
    } else {
        repository
    };
    effective.split_whitespace().any(|s| s == "PackageRequired")
        && !effective.contains("PackageTrustAll")
}
fn package_fingerprint(packages: &Packages) -> String {
    digest(&serde_json::to_vec(packages).expect("package map serializes"))
}
pub(super) fn guard() -> Result<()> {
    let Ok(id) = std::env::var("DF_MAINTENANCE_TRANSACTION") else {
        return Ok(());
    };
    let report = read_report()?;
    if !matches!(report.phase, Phase::Upgrading | Phase::Cleanup)
        || report.current.as_ref().map(|t| t.id.as_str()) != Some(id.as_str())
    {
        return Err(invalid(
            "Package operation has no matching maintenance transaction",
        ));
    }
    let prepared: serde_json::Value =
        serde_json::from_slice(&read(&Path::new(DIRECTORY).join("guard.json"), 65536)?)?;
    if prepared["id"] != id || prepared["fingerprint"] != package_fingerprint(&System.packages()?) {
        return Err(invalid(
            "Package state changed after recovery; upgrade cancelled before mutation",
        ));
    }
    if let Some(orphans) = prepared["orphans"].as_array() {
        let eligible = System.orphans()?;
        if orphans.iter().any(|name| {
            name.as_str()
                .is_none_or(|name| !eligible.iter().any(|n| n == name))
        }) {
            return Err(invalid("Orphan eligibility changed; removal cancelled"));
        }
    }
    Ok(())
}
pub(super) fn resume() -> Result<()> {
    require_root()?;
    let Some(_lock) = lock()? else {
        return Err(invalid("Maintenance is active; wait before resuming"));
    };
    if Path::new("/var/lib/pacman/db.lck").exists() {
        return Err(invalid(
            "Pacman is active or its lock needs administrator review; cannot acknowledge now",
        ));
    }
    System.validate()?;
    let mut report = read_report()?;
    if let Some(mut tx) = report.current.take() {
        tx.finished_at = Some(now());
        tx.outcome = "interrupted".into();
        tx.error = Some("Acknowledged by administrator".into());
        report.history.insert(0, tx);
    }
    for tx in &mut report.history {
        if tx.source == "pacman" && tx.outcome == "incomplete" {
            tx.outcome = "reviewed-incomplete".into();
            tx.error=Some("Incomplete external transaction reviewed by administrator; database validation passed".into());
        }
    }
    report.phase = Phase::Idle;
    let boot = System.boot_id()?;
    report.reboot_recommended =
        (report.boot_id == boot && report.reboot_recommended) || System.reboot_recommended()?;
    report.boot_id = boot;
    report.message = "Administrator acknowledged; retry scheduled".into();
    report.updated_at = now();
    publish(&report)
}
fn external_history() -> Result<Vec<Transaction>> {
    let p = Path::new("/var/log/pacman.log");
    protected(p)?;
    let mut f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(p)?;
    let metadata = f.metadata()?;
    let size = metadata.len();
    let offset = size.saturating_sub(4 * 1024 * 1024);
    let origin = format!("{}-{}", metadata.dev(), metadata.ino());
    f.seek(SeekFrom::Start(offset))?;
    let mut text = Vec::new();
    f.take(4 * 1024 * 1024).read_to_end(&mut text)?;
    Ok(parse_log_at(&text, offset, &origin))
}
fn epoch(stamp: &str) -> Option<u64> {
    if stamp.len() < 24 {
        return None;
    }
    let n = |range: std::ops::Range<usize>| stamp.get(range)?.parse::<i32>().ok();
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = n(0..4)? - 1900;
    tm.tm_mon = n(5..7)? - 1;
    tm.tm_mday = n(8..10)?;
    tm.tm_hour = n(11..13)?;
    tm.tm_min = n(14..16)?;
    tm.tm_sec = n(17..19)?;
    let offset = (n(20..22)? * 60 + n(22..24)?)
        * 60
        * if stamp.as_bytes().get(19) == Some(&b'-') {
            -1
        } else {
            1
        };
    let value = unsafe { libc::timegm(&mut tm) } - i64::from(offset);
    u64::try_from(value).ok()
}
#[cfg(test)]
fn parse_log(text: &str) -> Vec<Transaction> {
    parse_log_at(text.as_bytes(), 0, "fixture")
}
fn parse_log_at(text: &[u8], offset: u64, origin: &str) -> Vec<Transaction> {
    let mut result = vec![];
    let mut current: Option<Transaction> = None;
    let mut position = offset;
    for bytes in text.split_inclusive(|b| *b == b'\n') {
        let line = String::from_utf8_lossy(bytes);
        let line = line.trim_end_matches(['\r', '\n']);
        let line_position = position;
        position += bytes.len() as u64;
        let Some((stamp, body)) = line
            .strip_prefix('[')
            .and_then(|s| s.split_once("] [ALPM] "))
        else {
            continue;
        };
        let Some(time) = epoch(stamp) else {
            continue;
        };
        if body == "transaction started" {
            if let Some(mut unfinished) = current.take() {
                unfinished.outcome = "incomplete".into();
                unfinished.error = Some("No ALPM transaction completion was recorded".into());
                result.push(unfinished);
            }
            current = Some(Transaction {
                id: format!("pacman-{origin}-{line_position}"),
                started_at: time,
                finished_at: None,
                outcome: "external".into(),
                packages: vec![],
                removed_orphans: vec![],
                cache_bytes_reclaimed: 0,
                service_restarts: ServiceRestarts::default(),
                recovery: None,
                reboot_recommended: false,
                error: None,
                source: "pacman".into(),
            });
        } else if body == "transaction completed" {
            if let Some(mut tx) = current.take() {
                tx.finished_at = Some(time);
                tx.outcome = "completed".into();
                result.push(tx);
            }
        } else if let Some(tx) = current.as_mut() {
            for action in [
                "upgraded ",
                "downgraded ",
                "installed ",
                "removed ",
                "reinstalled ",
            ] {
                if let Some(rest) = body.strip_prefix(action)
                    && let Some((name, version)) = rest.split_once(" (")
                    && package_name(name)
                    && let Some(version) = version.strip_suffix(')')
                {
                    let (old, new) = if let Some((a, b)) = version.split_once(" -> ") {
                        (Some(a.into()), Some(b.into()))
                    } else if action == "removed " {
                        (Some(version.into()), None)
                    } else {
                        (None, Some(version.into()))
                    };
                    tx.packages.push(PackageChange {
                        name: name.into(),
                        old_version: old,
                        new_version: new,
                    });
                    break;
                }
            }
        }
    }
    if let Some(mut tx) = current {
        tx.outcome = "incomplete".into();
        tx.error = Some("No ALPM transaction completion was recorded".into());
        result.push(tx);
    }
    result.sort_by_key(|t| std::cmp::Reverse(t.started_at));
    result.truncate(50);
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retention_retries_only_config_contention() {
        let busy = || {
            Ok(Output {
                success: false,
                code: Some(1),
                text: "\nConfig is in use.\n".into(),
            })
        };
        let mut calls = 0;
        assert!(
            !prune_snapshot(
                || {
                    calls += 1;
                    busy()
                },
                |_| {}
            )
            .unwrap()
        );
        assert_eq!(calls, 4);
        let mut first = true;
        assert!(
            prune_snapshot(
                || if std::mem::take(&mut first) {
                    busy()
                } else {
                    Ok(Output {
                        success: true,
                        code: Some(0),
                        text: String::new(),
                    })
                },
                |_| {}
            )
            .unwrap()
        );
        assert!(
            prune_snapshot(
                || Ok(Output {
                    success: false,
                    code: Some(1),
                    text: "Permission denied".into()
                }),
                |_| panic!()
            )
            .is_err()
        );
    }
    #[test]
    fn only_reconcile_confirmed_post_success_contention() {
        let mut t=parse_log("[2026-12-12T12:30:00+0200] [ALPM] transaction started\n[2026-12-12T12:30:01+0200] [ALPM] upgraded sample (1 -> 2)\n").remove(0);
        t.source = "df".into();
        t.finished_at = Some(100);
        t.error = None;
        t.recovery = Some(Recovery {
            snapshot: "root:78".into(),
            boot_archive: "test.tar".into(),
            verified: true,
            boot_tested: false,
        });
        let mut r = Report {
            phase: Phase::ManualIntervention,
            message:
                "Maintenance requires attention: /usr/bin/snapper failed: \nConfig is in use.\n"
                    .into(),
            history: vec![t],
            ..Report::default()
        };
        reconcile_retention(&mut r);
        assert_eq!(r.phase, Phase::ManualIntervention);
        r.history[0].outcome = "success".into();
        r.current = Some(r.history[0].clone());
        reconcile_retention(&mut r);
        assert_eq!(r.phase, Phase::ManualIntervention);
        r.current = None;
        reconcile_retention(&mut r);
        assert_eq!(r.phase, Phase::Success);
    }
    #[test]
    fn service_discovery_validates_complete_output_and_rejects_silent_errors() {
        let output = ":: Services with broken maps files\nFound: 2\n-------8<-------------------------------8<---------\n'example.service'\n'other.service'\n-------8<-------------------------------8<---------\n:: Services missing on the system bus\nFound: 1\n'example.service'\n";
        assert_eq!(
            parse_restart_candidates(output).unwrap(),
            ["example.service", "other.service"]
        );
        assert!(
            parse_restart_candidates(&format!("{output}Error:: Unable to read service maps\n"))
                .is_err()
        );
        assert!(
            parse_restart_candidates(":: Services with broken maps files\nFound: 1\n").is_err()
        );
        assert!(
            parse_restart_candidates(&output.replace("'other.service'", "'--bad.service'"))
                .is_err()
        );
        assert!(parse_restart_candidates(&output.replace("Found: 2", "Found: 257")).is_err());
    }
    #[test]
    fn service_restarts_exclude_sessions_display_login_and_maintenance() {
        for name in [
            "sddm.service",
            "display-manager.service",
            "greetd.service",
            "dbus.service",
            "dbus-broker.service",
            "systemd-logind.service",
            "auditd.service",
            "getty@tty1.service",
            "user@1000.service",
            "desktop-foundation-maintenance.service",
            "desktop-foundation-boot-refresh.service",
            "--bad.service",
            "x.service;reboot",
        ] {
            assert!(!restartable_service(name), "{name}");
        }
        assert!(restartable_service("NetworkManager.service"));
        assert!(restartable_service("example@one.service"));
        assert!(system_service_state("ActiveState=active\nControlGroup=/system.slice/desktop-foundation-maintenance.service\n", "alias.service").is_none());
        assert_eq!(
            system_service_state(
                "ActiveState=active\nControlGroup=/system.slice/example.service\n",
                "example.service"
            ),
            Some("/system.slice/example.service")
        );
        assert!(
            system_service_state(
                "ActiveState=inactive\nControlGroup=/system.slice/example.service\n",
                "example.service"
            )
            .is_none()
        );
        assert!(
            system_service_state(
                "ActiveState=active\nControlGroup=/user.slice/user-1000.slice/example.service\n",
                "example.service"
            )
            .is_none()
        );
        assert!(
            system_service_state(
                "ActiveState=active\nControlGroup=/machine.slice/example.service\n",
                "example.service"
            )
            .is_none()
        );
    }
    #[test]
    fn default_route_requires_an_up_non_reject_non_loopback_route() {
        let reject = "00000000000000000000000000000000 00 00000000000000000000000000000000 00 00000000000000000000000000000000 ffffffff 00000001 00000000 00200200 lo";
        assert!(!has_default_route("", reject));
        let v4 = "enp4s0 00000000 014DA8C0 0003 0 0 100 00000000 0 0 0";
        assert!(has_default_route(v4, reject));
        assert!(!has_default_route(&v4.replace("0003", "0002"), reject));
        assert!(!has_default_route(&v4.replace("0003", "0203"), reject));
        assert!(!has_default_route(&v4.replace("enp4s0", "lo"), reject));
        assert!(!has_default_route(&v4.replace("0003", "invalid"), reject));
        let v6 = reject.replace("00200200 lo", "00000003 enp4s0");
        assert!(has_default_route("", &v6));
        assert!(!has_default_route("", &v6.replacen(" 00 ", " 80 ", 1)));
        assert!(!has_default_route("truncated", "truncated"));
    }
    #[test]
    fn exhausted_network_retry_window_does_not_wait_or_retry() {
        assert!(!wait_for_network_retry(
            Instant::now() - Duration::from_secs(60)
        ));
    }
    #[test]
    fn log_history_keeps_versions_and_distinguishes_incomplete() {
        let log = "[2026-12-12T12:30:00+0200] [ALPM] transaction started\n[2026-12-12T12:30:01+0200] [ALPM] upgraded sample (1 -> 2)\n[2026-12-12T12:30:03+0200] [ALPM] transaction completed\n[2026-12-12T12:31:00+0200] [ALPM] transaction started\n[2026-12-12T12:31:01+0200] [ALPM] installed new (3)\n";
        let h = parse_log(log);
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].outcome, "incomplete");
        assert_eq!(h[1].packages[0].old_version.as_deref(), Some("1"));
        assert_eq!(h[1].packages[0].new_version.as_deref(), Some("2"));
        assert_eq!(h[1].finished_at.unwrap() - h[1].started_at, 3);
    }
    #[test]
    fn recovery_tar_uses_inherited_root_and_detects_changed_files() {
        let dir = std::env::temp_dir().join(format!("df-maintenance-tar-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let source = dir.join("boot-file");
        let archive = dir.join("boot.tar");
        fs::write(&source, "original boot files").unwrap();
        let relative = source.strip_prefix("/").unwrap().to_str().unwrap();
        let archive = archive.to_str().unwrap();
        let created = command("/usr/bin/tar", &["-cpf", archive, relative], &[]).unwrap();
        assert!(created.success, "{}", created.text);
        let compare = || command("/usr/bin/tar", &["--compare", "-f", archive], &[]).unwrap();
        let verified = compare();
        assert!(verified.success, "{}", verified.text);
        fs::write(&source, "changed boot files").unwrap();
        assert!(!compare().success);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn invalid_policy_and_package_targets_fail_closed() {
        assert!(Policy::parse("cached_versions=0").is_err());
        assert!(Policy::parse("unknown=true").is_err());
        assert!(!package_name("--overwrite"));
        assert!(!package_name("a/b"));
    }
    #[test]
    fn inherited_signature_policy_requires_trusted_package_signatures() {
        let global = "PackageRequired\nPackageTrustedOnly\nDatabaseOptional\nDatabaseTrustedOnly\n";
        assert!(signed_policy(global, ""));
        assert!(signed_policy(
            global,
            "PackageRequired PackageTrustedOnly DatabaseRequired"
        ));
        assert!(!signed_policy(global, "PackageOptional PackageTrustedOnly"));
        assert!(!signed_policy(global, "PackageRequired PackageTrustAll"));
        assert!(!signed_policy("PackageOptional", ""));
    }
    #[test]
    fn root_file_boundary_rejects_world_writable_ancestors() {
        assert!(protected(Path::new("/tmp/df-maintenance-policy")).is_err());
        assert!(protected(Path::new("relative-policy")).is_err());
        if unsafe { libc::geteuid() } != 0 {
            assert!(require_root().is_err());
        }
    }
    #[test]
    fn duplicate_or_invalid_installed_package_output_is_not_trusted() {
        assert!(parse_packages("a 1\na 2\n").is_err());
        assert!(parse_packages("--bad 1\n").is_err());
        assert_eq!(parse_packages("a 1\nb 2\n").unwrap().len(), 2);
    }
    #[test]
    fn same_second_transactions_have_distinct_stable_ids() {
        let a = "[2026-12-12T12:30:00+0200] [ALPM] transaction started\n[2026-12-12T12:30:00+0200] [ALPM] transaction completed\n";
        let text = format!("{a}{a}");
        let all = parse_log_at(text.as_bytes(), 100, "1-2");
        assert_eq!(all.len(), 2);
        assert_ne!(all[0].id, all[1].id);
        let tail = parse_log_at(a.as_bytes(), 100 + a.len() as u64, "1-2");
        assert!(all.iter().any(|t| t.id == tail[0].id));
    }
    #[test]
    fn oversized_failure_diagnostics_still_publish_truthful_history() {
        let log = "[2026-12-12T12:30:00+0200] [ALPM] transaction started\n[2026-12-12T12:30:01+0200] [ALPM] upgraded sample (1 -> 2)\n";
        let mut transaction = parse_log(log).remove(0);
        let large = "警告".repeat(3 * 1024 * 1024) + " final failure";
        transaction.error = Some(large.clone());
        let report = Report {
            phase: Phase::ManualIntervention,
            message: large,
            current: Some(transaction.clone()),
            history: vec![transaction],
            ..Report::default()
        };
        let bytes = report_bytes(&report).unwrap();
        assert!((bytes.len() as u64) < LIMIT);
        let saved: Report = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(saved.phase, Phase::ManualIntervention);
        assert!(saved.message.ends_with("final failure"));
        for tx in saved.current.iter().chain(saved.history.iter()) {
            let error = tx.error.as_ref().unwrap();
            assert!(error.len() < 8300);
            assert!(error.starts_with("[Earlier diagnostic output omitted]"));
            assert!(error.ends_with("final failure"));
            assert_eq!(tx.packages[0].name, "sample");
            assert_eq!(tx.packages[0].new_version.as_deref(), Some("2"));
        }
    }
    #[test]
    fn later_success_does_not_hide_an_earlier_interruption() {
        let log = "[2026-12-12T12:30:00+0200] [ALPM] transaction started\n[2026-12-12T12:30:01+0200] [ALPM] upgraded first (1 -> 2)\n[2026-12-12T12:31:00+0200] [ALPM] transaction started\n[2026-12-12T12:31:01+0200] [ALPM] installed second (3)\n[2026-12-12T12:31:02+0200] [ALPM] transaction completed\n";
        let transactions = parse_log(log);
        assert_eq!(transactions.len(), 2);
        assert_eq!(transactions[0].outcome, "completed");
        assert_eq!(transactions[0].packages[0].name, "second");
        assert_eq!(transactions[1].outcome, "incomplete");
        assert_eq!(transactions[1].packages[0].name, "first");
        assert!(transactions[1].finished_at.is_none());
    }
}
