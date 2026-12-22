//! Root-owned, finite repository maintenance. The shell only observes its report.
use crate::{Result, invalid};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};
mod engine;
mod setup;
mod system;

pub const DIRECTORY: &str = "/var/lib/desktop-foundation/maintenance";
pub const HELPER: &str = "/usr/local/libexec/desktop-foundation-maintenance";
pub const POLICY: &str = "/etc/desktop-foundation/maintenance.toml";
pub const REPORT: &str = "/var/lib/desktop-foundation-maintenance/report.json";
const LEGACY_REPORT: &str = "/var/lib/desktop-foundation/maintenance/report.json";
pub const SERVICE: &str = "desktop-foundation-maintenance.service";
pub const TIMER: &str = "desktop-foundation-maintenance.timer";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Policy {
    pub enabled: bool,
    pub run_on_boot: bool,
    pub boot_delay_seconds: u32,
    pub retry_network: bool,
    pub repository_upgrades: bool,
    pub remove_orphans: bool,
    pub clean_cache: bool,
    pub restart_services: bool,
    pub cached_versions: u32,
    pub require_recovery: bool,
    pub defer_gaming: bool,
    pub protected_packages: Vec<String>,
    pub high_priority_processes: Vec<String>,
    pub history_limit: usize,
    pub recovery_limit: usize,
    pub pause_reason: Option<String>,
    pub notify_failures: bool,
    pub notify_reboot: bool,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            enabled: true,
            run_on_boot: true,
            boot_delay_seconds: 10,
            retry_network: true,
            repository_upgrades: true,
            remove_orphans: true,
            clean_cache: true,
            restart_services: true,
            cached_versions: 2,
            require_recovery: true,
            defer_gaming: true,
            protected_packages: vec![
                "niri-foundation".into(),
                "niri".into(),
                "pacman".into(),
                "systemd".into(),
                "glibc".into(),
                "snapper".into(),
                "pacman-contrib".into(),
            ],
            high_priority_processes: vec![
                "cs2".into(),
                "gamescope".into(),
                "wine64-preloader".into(),
                "wine-preloader".into(),
            ],
            history_limit: 50,
            recovery_limit: 2,
            pause_reason: None,
            notify_failures: true,
            notify_reboot: true,
        }
    }
}
impl Policy {
    pub fn parse(text: &str) -> Result<Self> {
        let p: Self = toml::from_str(text)
            .map_err(|e| invalid(format!("Invalid maintenance policy: {e}")))?;
        if !(1..=10).contains(&p.cached_versions)
            || !(1..=100).contains(&p.history_limit)
            || !(2..=10).contains(&p.recovery_limit)
            || p.boot_delay_seconds < 10
            || p.boot_delay_seconds > 86400
            || p.protected_packages.len() > 256
            || p.high_priority_processes.len() > 64
            || p.protected_packages.iter().any(|s| !package_name(s))
            || p.high_priority_processes
                .iter()
                .any(|s| s.is_empty() || s.len() > 64 || s.contains('/') || s.contains('\0'))
            || p.pause_reason
                .as_ref()
                .is_some_and(|s| s.len() > 512 || s.contains('\0'))
        {
            return Err(invalid(
                "Maintenance policy is outside its supported bounds",
            ));
        }
        Ok(p)
    }
}
pub fn package_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@._+-".contains(&b))
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    #[default]
    Idle,
    Deferred,
    Recovery,
    Downloading,
    Upgrading,
    Cleanup,
    Success,
    Failed,
    ManualIntervention,
    Interrupted,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct PackageChange {
    pub name: String,
    pub old_version: Option<String>,
    pub new_version: Option<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Recovery {
    pub snapshot: String,
    pub boot_archive: String,
    pub verified: bool,
    pub boot_tested: bool,
}
pub(super) struct CacheCleanup {
    pub reclaimed: u64,
    pub error: Option<String>,
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct ServiceRestarts {
    pub restarted: Vec<String>,
    pub failed: BTreeMap<String, String>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Transaction {
    pub id: String,
    pub started_at: u64,
    pub finished_at: Option<u64>,
    pub outcome: String,
    pub packages: Vec<PackageChange>,
    pub removed_orphans: Vec<String>,
    pub cache_bytes_reclaimed: u64,
    #[serde(default)]
    pub service_restarts: ServiceRestarts,
    pub recovery: Option<Recovery>,
    pub reboot_recommended: bool,
    pub error: Option<String>,
    pub source: String,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Report {
    #[serde(default = "default_notify")]
    pub notify_failures: bool,
    #[serde(default = "default_notify")]
    pub notify_reboot: bool,
    #[serde(default)]
    pub reboot_recommended: bool,
    pub schema: u32,
    pub phase: Phase,
    pub message: String,
    pub updated_at: u64,
    pub boot_id: String,
    pub current: Option<Transaction>,
    pub history: Vec<Transaction>,
}
fn default_notify() -> bool {
    true
}
impl Report {
    fn import_external(&mut self, transactions: Vec<Transaction>, limit: usize) {
        for tx in transactions {
            if let Some(previous) = self.history.iter_mut().find(|t| t.id == tx.id) {
                if previous.source == "pacman"
                    && previous.outcome == "incomplete"
                    && tx.finished_at.is_some()
                {
                    *previous = tx;
                }
                continue;
            }
            if !self.history.iter().any(|t| {
                t.id == tx.id
                    || (t.source == "df"
                        && tx.started_at >= t.started_at
                        && tx.started_at <= t.finished_at.unwrap_or(u64::MAX)
                        && tx
                            .packages
                            .iter()
                            .all(|p| t.packages.iter().any(|q| p == q)))
            }) {
                self.history.push(tx);
            }
        }
        self.history
            .sort_by_key(|t| std::cmp::Reverse(t.started_at));
        self.history.truncate(limit);
    }
}
impl Default for Report {
    fn default() -> Self {
        Self {
            notify_failures: true,
            notify_reboot: true,
            reboot_recommended: false,
            schema: 1,
            phase: Phase::Idle,
            message: "Not run yet".into(),
            updated_at: 0,
            boot_id: String::new(),
            current: None,
            history: vec![],
        }
    }
}
type Packages = BTreeMap<String, String>;
fn changes(before: &Packages, after: &Packages) -> Vec<PackageChange> {
    let mut keys: Vec<_> = before.keys().chain(after.keys()).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .filter(|n| before.get(*n) != after.get(*n))
        .map(|n| PackageChange {
            name: n.clone(),
            old_version: before.get(n).cloned(),
            new_version: after.get(n).cloned(),
        })
        .collect()
}
pub fn run(root: &Path, args: &[String]) -> Result<()> {
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["proton"] => {
            let completed = system::read_report()
                .ok()
                .filter(|r| r.phase == Phase::Success)
                .map(|r| r.updated_at);
            crate::steam::maintain(root, completed)
        }
        ["proton-history"] => crate::steam::run(root, &["history".into()]),
        ["proton-rollback"] => crate::steam::run(root, &["rollback".into()]),
        ["install"] => setup::install(root, false),
        ["check-session"] => system::check_session_links(),
        ["reconcile"] => setup::install(root, true),
        ["restore"] => setup::restore(),
        ["resume"] => system::resume(),
        ["finish"] => system::run(engine::Mode::FinishOnly),
        ["legacy-restore"] => restore_legacy(),
        ["migrate-legacy"] => migrate_legacy(root),
        ["status"] => {
            println!("{}", serde_json::to_string_pretty(&system::read_report()?)?);
            Ok(())
        }
        _ => Err(invalid(
            "Expected maintenance check-session|install|restore|status|resume|finish|migrate-legacy|legacy-restore",
        )),
    }
}
pub fn privileged(args: &[String]) -> Result<()> {
    system::require_root()?;
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["run"] => system::run(engine::Mode::Normal),
        ["finish"] => system::run(engine::Mode::FinishOnly),
        ["observe"] => system::observe(),
        ["guard"] => system::guard(),
        ["resume"] => system::resume(),
        _ => Err(invalid("Expected run|finish|observe|guard|resume")),
    }
}
fn maintenance_configured() -> bool {
    [HELPER, setup::TIMER_FILE, REPORT]
        .iter()
        .all(|path| Path::new(path).is_file())
        && !Path::new(setup::OPT_OUT).exists()
}

#[derive(Debug, PartialEq, Eq)]
enum Reconciliation {
    Install,
    Refresh,
}

fn reconciliation(system: &Path, state_dir: &Path) -> Option<Reconciliation> {
    let path = |absolute: &str| system.join(absolute.trim_start_matches('/'));
    let owned = path(setup::JOURNAL).is_file() || path(HELPER).is_file();
    if path(setup::OPT_OUT).exists() {
        return None;
    }
    // Old restore operations left a private journal and preserved policy and
    // history after removing the service.
    if owned
        && !path(HELPER).exists()
        && !path(setup::TIMER_FILE).exists()
        && path(POLICY).exists()
        && (path(REPORT).exists() || path(LEGACY_REPORT).exists())
    {
        return None;
    }
    if !owned {
        let cachyos = std::fs::read_to_string(path("/etc/os-release"))
            .is_ok_and(|text| crate::install_host::is_cachyos(&text));
        if !cachyos || !crate::install::expects_maintenance(state_dir) {
            return None;
        }
    }
    Some(if owned {
        Reconciliation::Refresh
    } else {
        Reconciliation::Install
    })
}

pub fn update(root: &Path, state_dir: &Path) -> Result<()> {
    let Some(action) = reconciliation(Path::new("/"), state_dir) else {
        return Ok(());
    };
    if action == Reconciliation::Install || !setup::up_to_date(root)? {
        if [
            "/usr/bin/checkupdates",
            "/usr/bin/paccache",
            "/usr/bin/checkservices",
        ]
        .iter()
        .any(|path| !Path::new(path).is_file())
        {
            println!("Installing missing system maintenance tools…");
            let status = std::process::Command::new("sudo")
                .args([
                    "/usr/bin/pacman",
                    "-Syu",
                    "--needed",
                    "pacman-contrib",
                    "archlinux-contrib",
                ])
                .status()?;
            if !status.success() {
                return Err(invalid(format!(
                    "Installing system maintenance tools failed ({status})"
                )));
            }
        }
        let status = std::process::Command::new("sudo")
            .arg(root.join("scripts/foundation"))
            .args(["maintenance", "reconcile"])
            .status()?;
        if !status.success() {
            return Err(invalid(format!(
                "System maintenance setup failed ({status})"
            )));
        }
    }
    migrate_legacy(root)
}

/// Retire only DF's recorded legacy tray/timer integration; retain prior user state.
pub fn migrate_legacy(root: &Path) -> Result<()> {
    let state_dir = crate::state::xdg("XDG_STATE_HOME", ".local/state")?.join("desktop-foundation");
    let marker = state_dir.join("maintenance-legacy-timer.json");
    if marker.exists() {
        let saved: serde_json::Value = serde_json::from_str(
            &crate::state::optional_text(&marker, 4096)?
                .ok_or_else(|| invalid("Legacy timer journal disappeared"))?,
        )?;
        if saved["eligible"] == true && maintenance_configured() {
            crate::process::checked(
                &[
                    "systemctl".into(),
                    "--user".into(),
                    "disable".into(),
                    "--now".into(),
                    "arch-update.timer".into(),
                ],
                None,
                std::time::Duration::from_secs(30),
                false,
            )?;
        }
        return Ok(());
    }
    let manifest = state_dir.join("manifest.json");
    let config = crate::state::xdg("XDG_CONFIG_HOME", ".config")?;
    let path = config.join("autostart/arch-update-tray.desktop");
    let source = root.join("session/autostart/arch-update-tray.desktop");
    let eligible = if let Some(text) = crate::state::optional_text(&manifest, 4 * 1024 * 1024)? {
        let m: serde_json::Value = serde_json::from_str(&text)?;
        m["root"].as_str() == root.to_str()
            && m["entries"].as_array().is_some_and(|entries| {
                entries.iter().any(|e| {
                    e["path"].as_str() == path.to_str() && e["source"].as_str() == source.to_str()
                })
            })
            && std::fs::read_link(&path).ok().as_ref() == Some(&source)
    } else {
        false
    };
    let query = |action: &str| -> Result<bool> {
        Ok(crate::process::run(
            &[
                "systemctl".into(),
                "--user".into(),
                action.into(),
                "--quiet".into(),
                "arch-update.timer".into(),
            ],
            None,
            std::time::Duration::from_secs(10),
            true,
        )?
        .status
        .success())
    };
    let enabled = eligible && query("is-enabled")?;
    let active = eligible && query("is-active")?;
    crate::state::private_directory(&state_dir)?;
    crate::state::atomic(
        &marker,
        &serde_json::to_vec(
            &serde_json::json!({"schema":1,"eligible":eligible,"enabled":enabled,"active":active}),
        )?,
        0o600,
    )?;
    if eligible && (enabled || active) && maintenance_configured() {
        crate::process::checked(
            &[
                "systemctl".into(),
                "--user".into(),
                "disable".into(),
                "--now".into(),
                "arch-update.timer".into(),
            ],
            None,
            std::time::Duration::from_secs(30),
            false,
        )?;
    }
    Ok(())
}
fn restore_legacy() -> Result<()> {
    let path = crate::state::xdg("XDG_STATE_HOME", ".local/state")?
        .join("desktop-foundation/maintenance-legacy-timer.json");
    let Some(text) = crate::state::optional_text(&path, 4096)? else {
        return Ok(());
    };
    let saved: serde_json::Value = serde_json::from_str(&text)?;
    for (field, action) in [("enabled", "enable"), ("active", "start")] {
        if saved["eligible"] == true && saved[field] == true {
            crate::process::checked(
                &[
                    "systemctl".into(),
                    "--user".into(),
                    action.into(),
                    "arch-update.timer".into(),
                ],
                None,
                std::time::Duration::from_secs(30),
                false,
            )?;
        }
    }
    std::fs::remove_file(path)?;
    Ok(())
}

#[cfg(test)]
mod reconciliation_tests {
    use super::*;
    use std::fs;

    #[test]
    fn updates_enroll_missing_maintenance_and_respect_opt_outs() {
        let system =
            std::env::temp_dir().join(format!("df-maintenance-enrollment-{}", std::process::id()));
        let state = system.join("home/state");
        let write = |path: &Path, bytes: &[u8]| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        };
        let local = |absolute: &str| system.join(absolute.trim_start_matches('/'));
        let detected = || reconciliation(&system, &state);
        let selection = state.join("installation.toml");
        let saved = "version = 1\nlayer = 'focused'\nextras = []\nhardware_profile = 'default'\ngreeter = false\n";

        assert_eq!(detected(), None);
        write(&selection, saved.as_bytes());
        assert_eq!(detected(), None);
        write(&local("/etc/os-release"), b"ID=cachyos\n");
        assert_eq!(detected(), Some(Reconciliation::Install));
        write(
            &selection,
            format!("{saved}maintenance = false\n").as_bytes(),
        );
        assert_eq!(detected(), None);

        write(&local(HELPER), b"binary");
        assert_eq!(detected(), Some(Reconciliation::Refresh));
        write(&local(setup::JOURNAL), b"{}");
        write(&local(setup::OPT_OUT), b"disabled\n");
        assert_eq!(detected(), None);

        fs::remove_file(local(setup::OPT_OUT)).unwrap();
        fs::remove_file(local(HELPER)).unwrap();
        write(&local(POLICY), b"enabled = true\n");
        write(&local(REPORT), b"{}");
        assert_eq!(detected(), None, "A legacy restore stays excluded");
        fs::remove_dir_all(system).unwrap();
    }
}
