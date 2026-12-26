use super::*;

pub(super) enum Deferral {
    Network,
    Other(String),
}
impl std::fmt::Display for Deferral {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Network => f.write_str("Waiting for network"),
            Self::Other(reason) => f.write_str(reason),
        }
    }
}
impl From<Deferral> for String {
    fn from(reason: Deferral) -> Self {
        reason.to_string()
    }
}
#[derive(Debug, PartialEq, Eq)]
pub(super) enum NextCheck {
    Scheduled,
    RetryNetwork,
}

pub(super) trait Runtime {
    fn now(&self) -> u64;
    fn boot_id(&self) -> Result<String>;
    fn publish(&mut self, report: &Report) -> Result<()>;
    fn external(&mut self) -> Result<Vec<Transaction>>;
    fn deferral(&mut self, policy: &Policy) -> Result<Option<Deferral>>;
    fn check_updates(&mut self) -> Result<bool>;
    fn packages(&mut self) -> Result<Packages>;
    fn recovery(&mut self, id: &str) -> Result<Recovery>;
    fn upgrade(&mut self) -> Result<()>;
    fn validate(&mut self) -> Result<()>;
    fn orphans(&mut self) -> Result<Vec<String>>;
    fn remove(&mut self, names: &[String], expected: &Packages) -> Result<()>;
    fn clean_cache(&mut self, keep: u32) -> Result<CacheCleanup>;
    fn reboot_recommended(&mut self) -> Result<bool>;
    fn restart_services(&mut self) -> Result<ServiceRestarts>;
    fn retain_recovery(&mut self, reports: &[Transaction], limit: usize) -> Result<()>;
}
fn package_reboot(packages: &[PackageChange]) -> bool {
    packages.iter().any(|p| {
        p.new_version.is_some()
            && (p.name.starts_with("linux")
                || p.name.starts_with("nvidia")
                || ["systemd", "glibc"].contains(&p.name.as_str()))
    })
}
fn publish(
    r: &mut impl Runtime,
    report: &mut Report,
    phase: Phase,
    message: impl Into<String>,
) -> Result<NextCheck> {
    report.phase = phase;
    report.message = message.into();
    report.updated_at = r.now();
    r.publish(report)?;
    Ok(NextCheck::Scheduled)
}
fn finish(
    r: &mut impl Runtime,
    report: &mut Report,
    policy: &Policy,
    phase: Phase,
    message: String,
    error: Option<String>,
) -> Result<NextCheck> {
    if let Some(mut tx) = report.current.take() {
        tx.finished_at = Some(r.now());
        tx.outcome = match phase {
            Phase::Success => "success",
            Phase::Interrupted => "interrupted",
            Phase::Deferred => "deferred",
            _ if !tx.packages.is_empty() => "partial",
            _ => "manual-intervention",
        }
        .into();
        tx.error = error;
        if phase != Phase::Success
            || !tx.packages.is_empty()
            || !tx.removed_orphans.is_empty()
            || tx.cache_bytes_reclaimed != 0
            || !tx.service_restarts.restarted.is_empty()
            || !tx.service_restarts.failed.is_empty()
            || tx.recovery.is_some()
        {
            report.history.insert(0, tx);
        }
    }
    report.history.truncate(policy.history_limit);
    publish(r, report, phase, message)
}
fn defer(
    r: &mut impl Runtime,
    policy: &Policy,
    report: &mut Report,
    reason: Deferral,
) -> Result<NextCheck> {
    let next = if policy.retry_network && matches!(reason, Deferral::Network) {
        NextCheck::RetryNetwork
    } else {
        NextCheck::Scheduled
    };
    publish(r, report, Phase::Deferred, reason)?;
    Ok(next)
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Normal,
    FinishOnly,
}
pub(super) fn execute(
    r: &mut impl Runtime,
    policy: &Policy,
    report: &mut Report,
) -> Result<NextCheck> {
    execute_mode(r, policy, report, Mode::Normal)
}
pub(super) fn execute_mode(
    r: &mut impl Runtime,
    policy: &Policy,
    report: &mut Report,
    mode: Mode,
) -> Result<NextCheck> {
    report.notify_failures = policy.notify_failures;
    report.notify_reboot = policy.notify_reboot;
    report.import_external(r.external()?, policy.history_limit);
    if report
        .history
        .iter()
        .any(|t| t.source == "pacman" && t.outcome == "incomplete")
    {
        if let Some(reason) = r.deferral(policy)? {
            return publish(r, report, Phase::Deferred, reason);
        }
        return publish(
            r,
            report,
            Phase::ManualIntervention,
            "An incomplete Pacman transaction requires administrator review",
        );
    }
    if report.current.is_some() {
        // A prior process did not finish. Do not retry destructive work automatically.
        return finish(
            r,
            report,
            policy,
            Phase::Interrupted,
            "Previous maintenance was interrupted; review the package log before resuming".into(),
            Some("Incomplete prior operation; automatic retries paused".into()),
        );
    }
    // A package solver failure can clear when repositories catch up. Require
    // evidence that Pacman failed before starting the transaction.
    let retry_preparation = report.phase == Phase::ManualIntervention
        && report.message == "Upgrade requires manual intervention"
        && report
            .history
            .iter()
            .find(|t| t.source == "df")
            .is_some_and(|t| {
                t.finished_at.is_some()
                    && t.packages.is_empty()
                    && t.error.as_deref().is_some_and(|error| {
                        error
                            .lines()
                            .any(|line| line.starts_with("error: failed to prepare transaction"))
                    })
            });
    if matches!(
        report.phase,
        Phase::Interrupted | Phase::ManualIntervention | Phase::Failed
    ) && !retry_preparation
    {
        return publish(r, report, report.phase, report.message.clone());
    }
    let boot = r.boot_id()?;
    report.reboot_recommended =
        (report.boot_id == boot && report.reboot_recommended) || r.reboot_recommended()?;
    if mode == Mode::Normal && report.boot_id == boot && report.phase == Phase::Success {
        r.publish(report)?;
        return Ok(NextCheck::Scheduled);
    }
    if !policy.enabled || !policy.repository_upgrades || !policy.run_on_boot {
        return publish(r, report, Phase::Idle, "Automatic maintenance disabled");
    }
    if let Some(reason) = &policy.pause_reason {
        return publish(
            r,
            report,
            Phase::Deferred,
            format!("Maintenance paused: {reason}"),
        );
    }
    if let Some(reason) = r.deferral(policy)? {
        return defer(r, policy, report, reason);
    }
    let upgrading = if mode == Mode::FinishOnly {
        false
    } else {
        publish(r, report, Phase::Downloading, "Checking repository updates")?;
        match r.check_updates() {
            Ok(updates) => updates,
            Err(e) => {
                publish(
                    r,
                    report,
                    if policy.retry_network {
                        Phase::Deferred
                    } else {
                        Phase::ManualIntervention
                    },
                    format!("Update check unavailable: {e}"),
                )?;
                return Ok(if policy.retry_network {
                    NextCheck::RetryNetwork
                } else {
                    NextCheck::Scheduled
                });
            }
        }
    };
    // Check once more after a potentially slow mirror check, before recovery or package mutation.
    if let Some(reason) = r.deferral(policy)? {
        return defer(r, policy, report, reason);
    }
    let before = r.packages()?;
    let mut expected = before.clone();
    let id = format!("df-{}-{}", r.now(), boot.get(..8).unwrap_or(&boot));
    report.current = Some(Transaction {
        id: id.clone(),
        started_at: r.now(),
        finished_at: None,
        outcome: "running".into(),
        packages: vec![],
        removed_orphans: vec![],
        cache_bytes_reclaimed: 0,
        service_restarts: ServiceRestarts::default(),
        recovery: None,
        reboot_recommended: report.reboot_recommended,
        error: None,
        source: "df".into(),
    });
    if upgrading {
        if policy.require_recovery {
            publish(
                r,
                report,
                Phase::Recovery,
                "Preparing recovery snapshot and boot backup",
            )?;
            match r.recovery(&id) {
                Ok(bundle) if bundle.verified => {
                    report.current.as_mut().unwrap().recovery = Some(bundle)
                }
                Ok(_) => {
                    return finish(
                        r,
                        report,
                        policy,
                        Phase::ManualIntervention,
                        "Recovery could not be verified; packages unchanged".into(),
                        Some("Recovery bundle is incomplete".into()),
                    );
                }
                Err(e) => {
                    return finish(
                        r,
                        report,
                        policy,
                        Phase::ManualIntervention,
                        "Recovery unavailable; packages unchanged".into(),
                        Some(e.to_string()),
                    );
                }
            }
        }
        if let Some(reason) = r.deferral(policy)? {
            return finish(r, report, policy, Phase::Deferred, reason.into(), None);
        }
        if r.packages()? != before {
            return finish(
                r,
                report,
                policy,
                Phase::Deferred,
                "Package state changed while preparing recovery; retry deferred".into(),
                None,
            );
        }
        publish(r, report, Phase::Upgrading, "Installing repository updates")?;
        let upgrade = r.upgrade();
        let after = match r.packages() {
            Ok(v) => v,
            Err(e) => {
                return finish(
                    r,
                    report,
                    policy,
                    Phase::ManualIntervention,
                    "Package readback failed; review required".into(),
                    Some(e.to_string()),
                );
            }
        };
        expected = after.clone();
        report.current.as_mut().unwrap().packages = changes(&before, &after);
        report.current.as_mut().unwrap().reboot_recommended =
            r.reboot_recommended().unwrap_or(false)
                || package_reboot(&report.current.as_ref().unwrap().packages);
        report.reboot_recommended |= report.current.as_ref().unwrap().reboot_recommended;
        report.boot_id = boot.clone();
        if let Err(e) = upgrade {
            let changed = !report.current.as_ref().unwrap().packages.is_empty();
            return finish(
                r,
                report,
                policy,
                Phase::ManualIntervention,
                if changed {
                    "Upgrade partially completed; review required"
                } else {
                    "Upgrade requires manual intervention"
                }
                .into(),
                Some(e.to_string()),
            );
        }
    }
    if let Err(e) = r.validate() {
        report.reboot_recommended = false;
        report.current.as_mut().unwrap().reboot_recommended = false;
        return finish(
            r,
            report,
            policy,
            Phase::ManualIntervention,
            format!("Do not restart or log out. Validation failed: {e}"),
            Some(e.to_string()),
        );
    }
    report.current.as_mut().unwrap().reboot_recommended |= r.reboot_recommended()?;
    report.reboot_recommended |= report.current.as_ref().unwrap().reboot_recommended;
    if let Some(reason) = r.deferral(policy)? {
        report.boot_id = boot;
        return finish(
            r,
            report,
            policy,
            Phase::Success,
            format!("System upgraded · Cleanup deferred: {reason}"),
            None,
        );
    }
    publish(
        r,
        report,
        Phase::Cleanup,
        "Cleaning package cache and unused dependencies",
    )?;
    let cleanup = (|| -> Result<()> {
        if policy.remove_orphans {
            let names = r
                .orphans()?
                .into_iter()
                .filter(|n| {
                    package_name(n)
                        && !policy.protected_packages.contains(n)
                        && !n.starts_with("linux")
                        && !n.starts_with("nvidia")
                        && n != "cryptsetup"
                        && !n.contains("firmware")
                        && !n.starts_with("limine")
                        && !n.starts_with("grub")
                        && !n.starts_with("systemd")
                })
                .collect::<Vec<_>>();
            if !names.is_empty() {
                if policy.require_recovery && report.current.as_ref().unwrap().recovery.is_none() {
                    publish(
                        r,
                        report,
                        Phase::Recovery,
                        "Preparing recovery before orphan removal",
                    )?;
                    let recovery = r.recovery(&id)?;
                    if !recovery.verified {
                        return Err(invalid("Orphan removal requires verified recovery"));
                    }
                    report.current.as_mut().unwrap().recovery = Some(recovery);
                    publish(r, report, Phase::Cleanup, "Removing unused dependencies")?;
                }
                if let Some(reason) = r.deferral(policy)? {
                    return Err(invalid(format!("Orphan cleanup deferred: {reason}")));
                }
                if r.packages()? != expected {
                    return Err(invalid(
                        "Package state changed while preparing orphan recovery; removal cancelled",
                    ));
                }
                r.remove(&names, &expected)?;
                r.validate()?;
                let remaining = r.packages()?;
                report.current.as_mut().unwrap().removed_orphans = names
                    .into_iter()
                    .filter(|n| !remaining.contains_key(n))
                    .collect();
                report.current.as_mut().unwrap().packages = changes(&before, &remaining);
            }
        }
        if policy.clean_cache {
            let cleanup = r.clean_cache(policy.cached_versions)?;
            report.current.as_mut().unwrap().cache_bytes_reclaimed = cleanup.reclaimed;
            if let Some(error) = cleanup.error {
                return Err(invalid(error));
            }
        }
        if policy.restart_services {
            let restarts = r.restart_services()?;
            let failed = !restarts.failed.is_empty();
            report.current.as_mut().unwrap().service_restarts = restarts;
            if failed {
                return Err(invalid(
                    "Some updated services could not be restarted; see transaction details",
                ));
            }
        }
        report.current.as_mut().unwrap().reboot_recommended |= r.reboot_recommended()?;
        Ok(())
    })();
    if let Err(e) = cleanup {
        return finish(
            r,
            report,
            policy,
            Phase::ManualIntervention,
            "Maintenance cleanup needs attention".into(),
            Some(e.to_string()),
        );
    }
    let count = report
        .current
        .as_ref()
        .unwrap()
        .packages
        .iter()
        .filter(|p| p.new_version.is_some())
        .count();
    let reboot = report.current.as_ref().unwrap().reboot_recommended;
    report.reboot_recommended = reboot;
    report.boot_id = boot;
    finish(
        r,
        report,
        policy,
        Phase::Success,
        match (count, reboot) {
            (0, false) => "System maintenance completed".into(),
            (0, true) => "System maintenance completed · Reboot recommended".into(),
            (_, false) => format!("Updated {count} packages"),
            (_, true) => format!("Updated {count} packages · Reboot recommended"),
        },
        None,
    )?;
    r.retain_recovery(&report.history, policy.recovery_limit)?;
    Ok(NextCheck::Scheduled)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Fake {
        events: Vec<String>,
        before: Packages,
        after: Packages,
        upgraded: bool,
        network: bool,
        updates: bool,
        failure: Option<&'static str>,
        count: u64,
        report: Option<Report>,
        external: Vec<Transaction>,
        orphans: Vec<String>,
        stop_after_upgrade: bool,
        change_during_recovery: bool,
        cache_bytes: u64,
        cache_error: Option<&'static str>,
        reboot: bool,
        services: ServiceRestarts,
    }
    impl Fake {
        fn ready() -> Self {
            Self {
                network: true,
                updates: true,
                cache_bytes: 64,
                reboot: true,
                before: BTreeMap::from([("example".into(), "1".into())]),
                after: BTreeMap::from([("example".into(), "2".into())]),
                ..Self::default()
            }
        }
        fn event(&mut self, s: &str) -> Result<()> {
            self.events.push(s.into());
            if self.failure == Some(s) {
                Err(invalid(s))
            } else {
                Ok(())
            }
        }
    }
    impl Runtime for Fake {
        fn now(&self) -> u64 {
            100 + self.count
        }
        fn boot_id(&self) -> Result<String> {
            Ok("test-boot".into())
        }
        fn publish(&mut self, r: &Report) -> Result<()> {
            self.report = Some(r.clone());
            Ok(())
        }
        fn external(&mut self) -> Result<Vec<Transaction>> {
            Ok(self.external.clone())
        }
        fn deferral(&mut self, _: &Policy) -> Result<Option<Deferral>> {
            Ok(if self.stop_after_upgrade && self.upgraded {
                Some(Deferral::Other("Stop requested".into()))
            } else {
                (!self.network).then_some(Deferral::Network)
            })
        }
        fn check_updates(&mut self) -> Result<bool> {
            self.event("check")?;
            Ok(self.updates)
        }
        fn packages(&mut self) -> Result<Packages> {
            Ok(if self.upgraded {
                self.after.clone()
            } else {
                self.before.clone()
            })
        }
        fn recovery(&mut self, _: &str) -> Result<Recovery> {
            self.event("recovery")?;
            if self.change_during_recovery {
                self.before.insert("external-package".into(), "1".into());
            }
            Ok(Recovery {
                snapshot: "root:1".into(),
                boot_archive: "backup".into(),
                verified: true,
                boot_tested: false,
            })
        }
        fn upgrade(&mut self) -> Result<()> {
            self.upgraded = true;
            self.event("upgrade")
        }
        fn validate(&mut self) -> Result<()> {
            self.event("validate")
        }
        fn orphans(&mut self) -> Result<Vec<String>> {
            self.event("orphans")?;
            Ok(if self.orphans.is_empty() {
                vec!["linux-lts".into(), "niri-foundation".into()]
            } else {
                self.orphans.clone()
            })
        }
        fn remove(&mut self, names: &[String], expected: &Packages) -> Result<()> {
            assert_eq!(self.packages().unwrap(), *expected);
            self.event("remove")?;
            for name in names {
                self.before.remove(name);
                self.after.remove(name);
            }
            Ok(())
        }
        fn clean_cache(&mut self, _: u32) -> Result<CacheCleanup> {
            self.event("cache")?;
            Ok(CacheCleanup {
                reclaimed: self.cache_bytes,
                error: self.cache_error.map(str::to_owned),
            })
        }
        fn reboot_recommended(&mut self) -> Result<bool> {
            Ok(self.reboot)
        }
        fn restart_services(&mut self) -> Result<ServiceRestarts> {
            self.event("services")?;
            Ok(self.services.clone())
        }
        fn retain_recovery(&mut self, _: &[Transaction], _: usize) -> Result<()> {
            Ok(())
        }
    }
    #[test]
    fn finish_only_uses_recovery_for_orphans_without_repeating_an_upgrade() {
        let mut r = Fake::ready();
        r.orphans = vec!["unused".into()];
        r.before.insert("unused".into(), "1".into());
        let mut report = Report {
            phase: Phase::Success,
            boot_id: "test-boot".into(),
            ..Report::default()
        };
        execute_mode(&mut r, &Policy::default(), &mut report, Mode::FinishOnly).unwrap();
        assert_eq!(
            r.events,
            [
                "validate", "orphans", "recovery", "remove", "validate", "cache", "services"
            ]
        );
        assert_eq!(report.history[0].removed_orphans, ["unused"]);
        assert!(report.history[0].recovery.as_ref().unwrap().verified);
    }
    #[test]
    fn orphan_recovery_cannot_bless_concurrently_changed_package_state() {
        let mut r = Fake::ready();
        r.updates = false;
        r.orphans = vec!["unused".into()];
        r.change_during_recovery = true;
        let mut report = Report::default();
        execute(&mut r, &Policy::default(), &mut report).unwrap();
        assert_eq!(r.events, ["check", "validate", "orphans", "recovery"]);
        assert_eq!(report.phase, Phase::ManualIntervention);
        assert!(
            report.history[0]
                .error
                .as_ref()
                .unwrap()
                .contains("Package state changed")
        );
    }
    #[test]
    fn service_restart_failures_are_recorded_without_claiming_success() {
        let mut r = Fake::ready();
        r.reboot = false;
        r.after.insert("linux-cachyos".into(), "new-kernel".into());
        r.services.restarted.push("example.service".into());
        r.services
            .failed
            .insert("other.service".into(), "Restart failed".into());
        let mut report = Report::default();
        execute(&mut r, &Policy::default(), &mut report).unwrap();
        assert_eq!(report.phase, Phase::ManualIntervention);
        assert_eq!(report.boot_id, "test-boot");
        assert!(report.reboot_recommended);
        assert_eq!(
            report.history[0].service_restarts.restarted,
            ["example.service"]
        );
        assert_eq!(
            report.history[0].service_restarts.failed["other.service"],
            "Restart failed"
        );
    }
    #[test]
    fn partial_cache_failure_retains_measured_reclaimed_bytes() {
        let mut r = Fake::ready();
        r.updates = false;
        r.cache_error = Some("Uninstalled archive cleanup failed");
        let mut report = Report::default();
        execute(&mut r, &Policy::default(), &mut report).unwrap();
        assert_eq!(report.phase, Phase::ManualIntervention);
        assert_eq!(report.history[0].cache_bytes_reclaimed, 64);
        assert!(
            report.history[0]
                .error
                .as_ref()
                .unwrap()
                .contains("Uninstalled archive cleanup failed")
        );
        assert!(!r.events.contains(&"services".into()));
    }
    #[test]
    fn noop_checks_preserve_latest_history_and_reset_live_reboot_after_a_new_boot() {
        let mut r = Fake::ready();
        let mut report = Report::default();
        execute(&mut r, &Policy::default(), &mut report).unwrap();
        let id = report.history[0].id.clone();
        assert!(report.reboot_recommended);
        r.reboot = false;
        r.updates = false;
        r.cache_bytes = 0;
        execute_mode(&mut r, &Policy::default(), &mut report, Mode::FinishOnly).unwrap();
        assert!(report.reboot_recommended);
        assert_eq!(report.history.len(), 1);
        assert_eq!(report.history[0].id, id);
        report.boot_id = "previous-boot".into();
        execute(&mut r, &Policy::default(), &mut report).unwrap();
        assert!(!report.reboot_recommended);
        assert!(report.history[0].reboot_recommended);
        assert_eq!(report.history.len(), 1);
        assert_eq!(report.history[0].id, id);
    }
    #[test]
    fn transient_network_wait_retries_without_preparing_recovery() {
        let mut runtime = Fake::ready();
        runtime.network = false;
        let mut report = Report::default();
        let policy = Policy::default();
        assert_eq!(
            execute(&mut runtime, &policy, &mut report).unwrap(),
            NextCheck::RetryNetwork
        );
        assert!(runtime.events.is_empty());
        assert!(report.current.is_none());
        runtime.network = true;
        runtime.updates = false;
        assert_eq!(
            execute(&mut runtime, &policy, &mut report).unwrap(),
            NextCheck::Scheduled
        );
        assert_eq!(
            runtime.events,
            ["check", "validate", "orphans", "cache", "services"]
        );
        assert_eq!(report.phase, Phase::Success);
    }
    #[test]
    fn only_network_deferrals_receive_short_retries() {
        let mut runtime = Fake::ready();
        runtime.failure = Some("check");
        let mut report = Report::default();
        let mut policy = Policy::default();
        assert_eq!(
            execute(&mut runtime, &policy, &mut report).unwrap(),
            NextCheck::RetryNetwork
        );
        assert!(report.current.is_none());
        policy.retry_network = false;
        assert_eq!(
            execute(&mut runtime, &policy, &mut report).unwrap(),
            NextCheck::Scheduled
        );
        assert_eq!(report.phase, Phase::ManualIntervention);

        let mut runtime = Fake::ready();
        runtime.upgraded = true;
        runtime.stop_after_upgrade = true;
        let mut report = Report::default();
        assert_eq!(
            execute(&mut runtime, &Policy::default(), &mut report).unwrap(),
            NextCheck::Scheduled
        );
        assert!(runtime.events.is_empty());
    }
    #[test]
    fn recovery_failures_never_receive_network_retries() {
        let mut runtime = Fake::ready();
        runtime.failure = Some("recovery");
        let mut report = Report::default();
        assert_eq!(
            execute(&mut runtime, &Policy::default(), &mut report).unwrap(),
            NextCheck::Scheduled
        );
        assert_eq!(report.phase, Phase::ManualIntervention);
        assert_eq!(
            execute(&mut runtime, &Policy::default(), &mut report).unwrap(),
            NextCheck::Scheduled
        );
        assert_eq!(runtime.events, ["check", "recovery"]);
    }
    #[test]
    fn successful_upgrade_has_recovery_diff_and_safe_cleanup() {
        let mut r = Fake::ready();
        let mut report = Report::default();
        execute(&mut r, &Policy::default(), &mut report).unwrap();
        assert_eq!(
            r.events,
            [
                "check", "recovery", "upgrade", "validate", "orphans", "cache", "services"
            ]
        );
        assert_eq!(report.phase, Phase::Success);
        assert_eq!(
            report.history[0].packages[0].old_version.as_deref(),
            Some("1")
        );
        assert_eq!(
            report.history[0].packages[0].new_version.as_deref(),
            Some("2")
        );
        assert!(!report.history[0].recovery.as_ref().unwrap().boot_tested);
        let count = r.events.len();
        execute(&mut r, &Policy::default(), &mut report).unwrap();
        assert_eq!(r.events.len(), count);
    }
    #[test]
    fn network_defers_without_recovery_or_packages() {
        let mut r = Fake::ready();
        r.network = false;
        let mut report = Report::default();
        execute(&mut r, &Policy::default(), &mut report).unwrap();
        assert_eq!(report.phase, Phase::Deferred);
        assert!(r.events.is_empty());
    }
    #[test]
    fn up_to_date_still_finishes_cleanup_without_an_unneeded_snapshot() {
        let mut r = Fake::ready();
        r.updates = false;
        execute(&mut r, &Policy::default(), &mut Report::default()).unwrap();
        assert_eq!(
            r.events,
            ["check", "validate", "orphans", "cache", "services"]
        );
    }
    #[test]
    fn failed_validation_suppresses_restart_and_preserves_recovery() {
        let mut r = Fake::ready();
        r.failure = Some("validate");
        let mut report = Report {
            reboot_recommended: true,
            boot_id: "test-boot".into(),
            ..Report::default()
        };
        execute(&mut r, &Policy::default(), &mut report).unwrap();
        assert_eq!(report.phase, Phase::ManualIntervention);
        assert!(report.message.contains("Do not restart"));
        assert!(!report.reboot_recommended && !report.history[0].reboot_recommended);
        assert!(report.history[0].recovery.as_ref().unwrap().verified);
        assert!(!r.events.contains(&"cache".into()));
    }
    #[test]
    fn failure_blocks_cleanup_and_automatic_retry() {
        for stage in ["recovery", "upgrade", "validate"] {
            let mut r = Fake::ready();
            r.failure = Some(stage);
            let mut report = Report::default();
            execute(&mut r, &Policy::default(), &mut report).unwrap();
            assert_eq!(report.phase, Phase::ManualIntervention);
            assert!(!r.events.contains(&"cache".into()));
            let count = r.events.len();
            execute(&mut r, &Policy::default(), &mut report).unwrap();
            assert_eq!(r.events.len(), count);
        }
    }
    #[test]
    fn pacman_preparation_failure_retries_on_next_run() {
        let mut r = Fake::ready();
        r.failure = Some("upgrade");
        let upgraded = std::mem::replace(&mut r.after, r.before.clone());
        let mut report = Report::default();
        execute(&mut r, &Policy::default(), &mut report).unwrap();
        assert_eq!(report.phase, Phase::ManualIntervention);
        report.history[0].error =
            Some("error: failed to prepare transaction (could not satisfy dependencies)".into());
        r.failure = None;
        r.after = upgraded;
        r.upgraded = false;
        execute(&mut r, &Policy::default(), &mut report).unwrap();
        assert_eq!(report.phase, Phase::Success);
        assert!(report.history.iter().any(|t| t.error.is_some()));
    }
    #[test]
    fn unfinished_operation_is_not_replayed() {
        let mut r = Fake::ready();
        let mut report = Report {
            current: Some(Transaction {
                id: "old".into(),
                started_at: 1,
                finished_at: None,
                outcome: "running".into(),
                packages: vec![],
                removed_orphans: vec![],
                cache_bytes_reclaimed: 0,
                service_restarts: ServiceRestarts::default(),
                recovery: None,
                reboot_recommended: false,
                error: None,
                source: "df".into(),
            }),
            ..Report::default()
        };
        execute(&mut r, &Policy::default(), &mut report).unwrap();
        assert_eq!(report.phase, Phase::Interrupted);
        assert_eq!(report.history.len(), 1);
        assert!(r.events.is_empty());
    }
    #[test]
    fn external_interruption_stops_automatic_upgrades_until_reviewed() {
        let mut r = Fake::ready();
        let mut report = Report::default();
        let tx = Transaction {
            id: "external".into(),
            started_at: 1,
            finished_at: None,
            outcome: "incomplete".into(),
            packages: vec![],
            removed_orphans: vec![],
            cache_bytes_reclaimed: 0,
            service_restarts: ServiceRestarts::default(),
            recovery: None,
            reboot_recommended: false,
            error: Some("Incomplete".into()),
            source: "pacman".into(),
        };
        r.external.push(tx);
        r.network = false;
        assert_eq!(
            execute(&mut r, &Policy::default(), &mut report).unwrap(),
            NextCheck::Scheduled
        );
        assert!(r.events.is_empty());
        r.network = true;
        execute(&mut r, &Policy::default(), &mut report).unwrap();
        assert_eq!(report.phase, Phase::ManualIntervention);
        assert!(r.events.is_empty());
        report.history[0].outcome = "reviewed-incomplete".into();
        report.phase = Phase::Idle;
        execute(&mut r, &Policy::default(), &mut report).unwrap();
        assert_eq!(report.phase, Phase::Success);
    }
    #[test]
    fn check_failure_never_claims_up_to_date() {
        let mut r = Fake::ready();
        r.failure = Some("check");
        let mut report = Report::default();
        execute(&mut r, &Policy::default(), &mut report).unwrap();
        assert_eq!(report.phase, Phase::Deferred);
        assert_eq!(r.events, ["check"]);
    }
    #[test]
    fn policy_can_disable_cleanup_without_disabling_repository_updates() {
        let mut r = Fake::ready();
        let p = Policy {
            remove_orphans: false,
            clean_cache: false,
            restart_services: false,
            ..Policy::default()
        };
        let mut report = Report::default();
        execute(&mut r, &p, &mut report).unwrap();
        assert_eq!(r.events, ["check", "recovery", "upgrade", "validate"]);
        assert_eq!(report.phase, Phase::Success);
    }
    #[test]
    fn explicit_critical_packages_are_not_removed() {
        let mut r = Fake::ready();
        r.orphans = vec![
            "unused".into(),
            "linux-lts".into(),
            "niri-foundation".into(),
        ];
        let mut report = Report::default();
        execute(&mut r, &Policy::default(), &mut report).unwrap();
        assert!(r.events.contains(&"remove".into()));
        assert_eq!(report.history[0].removed_orphans, ["unused"]);
    }
    #[test]
    fn internal_transactions_are_not_duplicated_as_external_history() {
        let mut r = Fake::ready();
        let mut report = Report::default();
        execute(&mut r, &Policy::default(), &mut report).unwrap();
        let mut duplicate = report.history[0].clone();
        duplicate.source = "pacman".into();
        duplicate.id = "pacman-id".into();
        duplicate.outcome = "completed".into();
        r.external.push(duplicate);
        execute(&mut r, &Policy::default(), &mut report).unwrap();
        assert_eq!(report.history.len(), 1);
    }
    #[test]
    fn driver_only_upgrade_recommends_a_reboot() {
        let delta = vec![PackageChange {
            name: "nvidia-utils".into(),
            old_version: Some("1".into()),
            new_version: Some("2".into()),
        }];
        assert!(package_reboot(&delta));
        assert!(!package_reboot(&[PackageChange {
            name: "editor".into(),
            old_version: Some("1".into()),
            new_version: Some("2".into())
        }]));
    }
    #[test]
    fn live_external_transaction_completion_replaces_incomplete_history() {
        let mut r = Fake::ready();
        let mut report = Report::default();
        let mut tx = Transaction {
            id: "external".into(),
            started_at: 1,
            finished_at: None,
            outcome: "incomplete".into(),
            packages: vec![],
            removed_orphans: vec![],
            cache_bytes_reclaimed: 0,
            service_restarts: ServiceRestarts::default(),
            recovery: None,
            reboot_recommended: false,
            error: None,
            source: "pacman".into(),
        };
        r.network = false;
        r.external.push(tx.clone());
        execute(&mut r, &Policy::default(), &mut report).unwrap();
        assert_eq!(report.phase, Phase::Deferred);
        r.network = true;
        tx.outcome = "completed".into();
        tx.finished_at = Some(2);
        r.external = vec![tx];
        execute(&mut r, &Policy::default(), &mut report).unwrap();
        assert_eq!(report.phase, Phase::Success);
        assert_eq!(
            report
                .history
                .iter()
                .find(|t| t.id == "external")
                .unwrap()
                .outcome,
            "completed"
        );
    }
    #[test]
    fn stop_during_upgrade_drains_it_without_starting_cleanup_transactions() {
        let mut r = Fake::ready();
        r.stop_after_upgrade = true;
        let mut report = Report::default();
        execute(&mut r, &Policy::default(), &mut report).unwrap();
        assert_eq!(r.events, ["check", "recovery", "upgrade", "validate"]);
        assert_eq!(report.phase, Phase::Success);
        assert!(report.message.contains("Cleanup deferred"));
    }
}
