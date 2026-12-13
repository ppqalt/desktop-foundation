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
pub const REPORT: &str = "/var/lib/desktop-foundation/maintenance/report.json";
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
        ["install"] => setup::install(root),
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
            "Expected maintenance install|restore|status|resume|finish|migrate-legacy|legacy-restore",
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
pub fn update(root: &Path) -> Result<()> {
    if Path::new(&format!("{DIRECTORY}/installation.json")).is_file() {
        if setup::up_to_date(root).unwrap_or(false) {
            return Ok(());
        }
        crate::process::checked(
            &[
                "sudo".into(),
                root.join("scripts/foundation").to_string_lossy().into(),
                "maintenance".into(),
                "install".into(),
            ],
            None,
            std::time::Duration::from_secs(120),
            false,
        )?;
    }
    Ok(())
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
        if saved["eligible"] == true {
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
    if eligible && (enabled || active) {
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
