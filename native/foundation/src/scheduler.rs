//! Adopt CAKE through the distribution's existing scx_loader; never replace a user choice.
use crate::{Result, invalid, process, state};
use std::{fs, os::unix::fs::MetadataExt, path::Path, time::Duration};

fn configuration(source: &str) -> Result<Option<String>> {
    let mut value: toml::Value = toml::from_str(source)
        .map_err(|e| invalid(format!("Invalid scheduler configuration: {e}")))?;
    if let Some(selected) = value.get("default_sched").and_then(toml::Value::as_str)
        && selected != "scx_cake"
        && !selected.is_empty()
    {
        return Ok(None);
    }
    if value.get("default_sched").is_some_and(|v| !v.is_str()) {
        return Err(invalid("Scheduler selection must be a string"));
    }
    let table = value
        .as_table_mut()
        .ok_or_else(|| invalid("Invalid scx_loader configuration"))?;
    table.insert("default_sched".into(), "scx_cake".into());
    table.insert("default_mode".into(), "Auto".into());
    let scheds = table
        .entry("scheds")
        .or_insert_with(|| toml::Value::Table(Default::default()))
        .as_table_mut()
        .ok_or_else(|| invalid("Invalid scx scheduler table"))?;
    let cake = scheds
        .entry("scx_cake")
        .or_insert_with(|| toml::Value::Table(Default::default()))
        .as_table_mut()
        .ok_or_else(|| invalid("Invalid CAKE settings"))?;
    // Do not retain flags from previous CAKE versions or loader modes.
    for key in [
        "auto_mode",
        "gaming_mode",
        "lowlatency_mode",
        "powersave_mode",
        "server_mode",
    ] {
        cake.insert(key.into(), toml::Value::Array(Vec::new()));
    }
    Ok(Some(
        toml::to_string_pretty(&value).map_err(|e| invalid(e.to_string()))?,
    ))
}
fn command(args: &[&str]) -> Result<()> {
    process::checked(
        &args.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        None,
        Duration::from_secs(60),
        false,
    )?;
    Ok(())
}
/// The normal system updater also updates these repository packages. df-update
/// reconciles them only when the sync database advertises an installed upgrade.
pub fn register(directory: &Path) -> Result<()> {
    state::private_directory(directory)?;
    state::atomic(
        &directory.join("scheduler-packages"),
        b"scx-scheds\nscx-tools\n",
        0o600,
    )
}
pub fn update(root: &Path, directory: &Path) -> Result<()> {
    if state::optional_text(&directory.join("scheduler-packages"), 128)?.as_deref()
        != Some("scx-scheds\nscx-tools\n")
    {
        return Ok(());
    }
    if !Path::new("/usr/bin/scx_loader").is_file() {
        return Ok(());
    }
    let output = process::run(
        &[
            "pacman".into(),
            "-Qu".into(),
            "scx-scheds".into(),
            "scx-tools".into(),
        ],
        None,
        Duration::from_secs(10),
        true,
    )?;
    if output.status.code() == Some(1) && output.stdout.is_empty() {
        return Ok(());
    }
    if !output.status.success() {
        return Err(invalid("Cannot inspect scheduler package updates"));
    }
    if output.stdout.is_empty() {
        return Ok(());
    }
    // Never perform an unsupported partial system upgrade.
    process::checked(
        &[
            "sudo".into(),
            "pacman".into(),
            "-Syu".into(),
            "--needed".into(),
            "--noconfirm".into(),
            "scx-scheds".into(),
            "scx-tools".into(),
        ],
        None,
        Duration::from_secs(1800),
        false,
    )?;
    process::checked(
        &[
            "sudo".into(),
            root.join("scripts/foundation")
                .to_string_lossy()
                .into_owned(),
            "scheduler".into(),
            "apply".into(),
        ],
        None,
        Duration::from_secs(60),
        false,
    )?;
    Ok(())
}
fn protected(path: &Path) -> Result<()> {
    for component in path.ancestors() {
        match fs::symlink_metadata(component) {
            Ok(m) if m.uid() != 0 || m.mode() & 0o022 != 0 || m.file_type().is_symlink() => {
                return Err(invalid(format!(
                    "Unprotected scheduler path: {}",
                    component.display()
                )));
            }
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
fn stock_cake_active() -> Result<bool> {
    let current = fs::read_to_string("/sys/kernel/sched_ext/root/ops").unwrap_or_default();
    if !current.trim().starts_with("cake") {
        return Ok(false);
    }
    let already_default = fs::read_dir("/proc")?.filter_map(|e| e.ok()).any(|e| {
        fs::read(e.path().join("cmdline"))
            .is_ok_and(|bytes| bytes == b"scx_cake\0" || bytes == b"/usr/bin/scx_cake\0")
            && fs::metadata(e.path().join("exe"))
                .ok()
                .zip(fs::metadata("/usr/bin/scx_cake").ok())
                .is_some_and(|(running, installed)| {
                    running.ino() == installed.ino() && running.dev() == installed.dev()
                })
    });
    Ok(already_default)
}

fn wait_for_cake(mut active: impl FnMut() -> Result<bool>, timeout: Duration) -> Result<bool> {
    let deadline = std::time::Instant::now() + timeout;
    while !active()? {
        if std::time::Instant::now() >= deadline {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(true)
}

pub fn apply() -> Result<()> {
    if unsafe { libc::geteuid() } != 0 {
        return Err(invalid(
            "Scheduler setup requires administrator authentication",
        ));
    }
    let path = Path::new("/etc/scx_loader.toml");
    protected(path)?;
    if fs::symlink_metadata(path).is_ok_and(|m| !m.is_file()) {
        return Err(invalid("Refusing non-regular scheduler configuration"));
    }
    let source = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.into()),
    };
    if source.len() > 262144 {
        return Err(invalid("Scheduler configuration exceeds 256 KiB"));
    }
    let Some(next) = configuration(&source)? else {
        println!("Preserving explicit scheduler selection.");
        return Ok(());
    };
    // A competing manager or an explicitly configured legacy unit remains authoritative.
    if process::checked(
        &[
            "systemctl".into(),
            "is-enabled".into(),
            "--quiet".into(),
            "scx.service".into(),
        ],
        None,
        Duration::from_secs(5),
        true,
    )
    .is_ok()
    {
        println!("Preserving explicitly enabled scx.service; scx_loader was not started.");
        return Ok(());
    }
    let directory = Path::new("/var/lib/desktop-foundation/scheduler");
    protected(&directory.join("original.toml"))?;
    protected(&directory.join("lock"))?;
    state::private_directory(directory)?;
    let _lock = state::lock(&directory.join("lock"), Duration::from_secs(5))?;
    if !directory.join("original.toml").exists() {
        state::atomic(&directory.join("original.toml"), source.as_bytes(), 0o600)?;
    }
    if source != next {
        state::atomic(path, next.as_bytes(), 0o644)?;
    }
    if !Path::new("/sys/kernel/sched_ext").is_dir() {
        command(&["systemctl", "enable", "scx_loader.service"])?;
        println!(
            "CAKE configured for boot; runtime activation requires a sched-ext capable kernel."
        );
        return Ok(());
    }
    command(&["systemctl", "enable", "--now", "scx_loader.service"])?;
    // The D-Bus service becomes ready before its default scheduler attaches.
    // Wait for the stock process and kernel ops before requesting a switch.
    if wait_for_cake(stock_cake_active, Duration::from_secs(5))? {
        println!("CAKE already active with stock parameters; boot configuration reconciled.");
        return Ok(());
    }
    // Empty arguments are explicit: no inherited flags, even when CAKE already runs.
    command(&["scxctl", "switch", "--sched", "cake", "--args", ""])?;
    if !wait_for_cake(stock_cake_active, Duration::from_secs(5))? {
        return Err(invalid("CAKE did not become the active kernel scheduler"));
    }
    println!("CAKE active with stock parameters; scx_loader enabled at boot.");
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn loader_readiness_waits_for_attachment_and_has_a_deadline() {
        let mut probes = 0;
        assert!(
            wait_for_cake(
                || {
                    probes += 1;
                    Ok(probes == 2)
                },
                Duration::from_secs(1)
            )
            .unwrap()
        );
        assert_eq!(probes, 2);
        assert!(!wait_for_cake(|| Ok(false), Duration::ZERO).unwrap());
    }

    #[test]
    fn unregistered_updates_never_invoke_system_tools() {
        let directory =
            std::env::temp_dir().join(format!("df-scheduler-unregistered-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        update(Path::new("/nonexistent-checkout"), &directory).unwrap();
        fs::write(directory.join("scheduler-packages"), "unrelated policy").unwrap();
        update(Path::new("/nonexistent-checkout"), &directory).unwrap();
        fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn defaults_are_idempotent_and_empty_in_every_mode() {
        let first = configuration("").unwrap().unwrap();
        assert_eq!(configuration(&first).unwrap().unwrap(), first);
        let v: toml::Value = toml::from_str(&first).unwrap();
        assert_eq!(v["default_sched"].as_str(), Some("scx_cake"));
        for (_, args) in v["scheds"]["scx_cake"].as_table().unwrap() {
            assert!(args.as_array().unwrap().is_empty());
        }
    }
    #[test]
    fn preserves_explicit_selection_and_unrelated_flags() {
        assert!(configuration("default_sched='scx_lavd'").unwrap().is_none());
        let next = configuration("default_sched='scx_cake'\n[scheds.scx_cake]\nauto_mode=['--profile','gaming']\n[scheds.scx_lavd]\nauto_mode=['--autopilot']").unwrap().unwrap();
        assert!(!next.contains("--profile"));
        assert!(next.contains("--autopilot"));
    }
}
