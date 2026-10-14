//! Fully isolated command and filesystem integration; no package or desktop action runs.
use foundation_installer::{
    CommandSpec, Output, Request, Runner,
    engine::{Engine, Status},
    inspect::{FileManager, HostFacts},
    journal::{atomic_json, read_json},
    plan::{Plan, Step},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture {
    home: PathBuf,
    root: PathBuf,
    facts: HostFacts,
}
impl Fixture {
    fn new() -> Self {
        let home = std::env::temp_dir().join(format!(
            "foundation-engine-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let root = home.join("checkout");
        fs::create_dir_all(root.join("scripts")).unwrap();
        fs::create_dir_all(root.join("terminal/fish")).unwrap();
        let facts = HostFacts {
            home: home.clone(),
            config_home: home.join("config"),
            data_home: home.join("data"),
            state_home: home.join("state"),
            ..HostFacts::default()
        };
        fs::create_dir_all(&facts.config_home).unwrap();
        fs::write(facts.config_home.join("owned"), "before").unwrap();
        fs::write(home.join("account-data"), "private-account").unwrap();
        fs::write(home.join("backup-legacy"), "original-backup").unwrap();
        Self { home, root, facts }
    }
    fn state(&self) -> PathBuf {
        self.home.join("recovery")
    }
    fn runner(&self) -> Mock {
        Mock {
            target: self.facts.config_home.join("owned"),
            calls: Vec::new(),
            fail: None,
            settings: BTreeMap::from([
                ("color-scheme".into(), "'default'".into()),
                ("gtk-theme".into(), "'old'".into()),
            ]),
        }
    }
    fn plan(&self, commands: &[&str]) -> Plan {
        Plan {
            schema_version: 1,
            profile: "default".into(),
            file_manager: FileManager::default(),
            keyring: "preserve".into(),
            packages: Vec::new(),
            aur_packages: Vec::new(),
            adopted_packages: Vec::new(),
            modules: vec!["core".into()],
            skipped_modules: BTreeMap::new(),
            steps: commands
                .iter()
                .map(|id| Step {
                    id: match *id {
                        "publish" => "deploy",
                        "publish-settings" => "preferences",
                        other => other,
                    }
                    .into(),
                    label: (*id).into(),
                    module: "core".into(),
                    commands: vec![CommandSpec::new(*id, Vec::<String>::new())],
                    approval: None,
                })
                .collect(),
            required_approvals: BTreeSet::new(),
            conflicts: Vec::new(),
            warnings: Vec::new(),
            valid: true,
        }
    }
    fn engine<'a>(&self, runner: &'a mut dyn Runner) -> Engine<'a> {
        Engine {
            root: self.root.clone(),
            source: self.root.clone(),
            state: self.state(),
            facts: self.facts.clone(),
            runner,
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.home);
    }
}
struct Mock {
    target: PathBuf,
    calls: Vec<CommandSpec>,
    fail: Option<String>,
    settings: BTreeMap<String, String>,
}
impl Runner for Mock {
    fn run(&mut self, c: &CommandSpec) -> Result<Output, String> {
        self.calls.push(c.clone());
        let mut out = Output {
            success: true,
            code: Some(0),
            ..Output::default()
        };
        if c.program.ends_with("scripts/deploy") && c.args.iter().any(|a| a == "--dry-run") {
            out.stdout = serde_json::json!([{"path":self.target,"source":"fixture"}]).to_string();
        } else if c.program.ends_with("scripts/local-ai") {
            out.stdout = r#"{"configured":true}"#.into();
        } else if c.program == "background-user-edit" {
            fs::write(&self.target, "user during build").unwrap();
        } else if c.program == "publish" {
            fs::write(&self.target, "after").unwrap();
        } else if c.program == "publish-settings" {
            self.settings
                .insert("color-scheme".into(), "'prefer-dark'".into());
        } else if c.program == "gsettings" {
            match c.args[0].as_str() {
                "get" => out.stdout = self.settings[&c.args[2]].clone(),
                "set" => {
                    self.settings.insert(c.args[2].clone(), c.args[3].clone());
                }
                _ => panic!("unexpected settings operation"),
            }
        } else if c.program == "systemctl" && c.args.iter().any(|a| a == "is-active") {
            out.success = false;
            out.code = Some(3);
        }
        if self.fail.as_deref() == Some(&c.program) {
            out.success = false;
            out.code = Some(1);
            out.stderr = "fixture download failure".into();
        }
        Ok(out)
    }
}
#[test]
fn successful_apply_and_guarded_explicit_rollback_preserve_accounts_and_legacy_backups() {
    let f = Fixture::new();
    let mut runner = f.runner();
    let tx = f
        .engine(&mut runner)
        .install(f.plan(&["publish", "verify"]), Request::default(), None)
        .unwrap();
    assert_eq!(tx.status, Status::Succeeded);
    assert_eq!(fs::read_to_string(&runner.target).unwrap(), "after");
    assert_eq!(
        f.engine(&mut runner).rollback().unwrap().status,
        Status::RolledBack
    );
    assert_eq!(fs::read_to_string(&runner.target).unwrap(), "before");
    assert_eq!(
        fs::read_to_string(f.home.join("account-data")).unwrap(),
        "private-account"
    );
    assert_eq!(
        fs::read_to_string(f.home.join("backup-legacy")).unwrap(),
        "original-backup"
    );
    f.engine(&mut runner).rollback().unwrap();
}
#[test]
fn failing_download_automatically_recovers_config_and_reports_retained_package_changes() {
    let f = Fixture::new();
    let mut runner = f.runner();
    runner.fail = Some("packages".into());
    let mut p = f.plan(&["publish", "packages"]);
    p.packages = vec!["fixture-package".into()];
    assert!(
        f.engine(&mut runner)
            .install(p, Request::default(), None)
            .unwrap_err()
            .contains("fixture download failure")
    );
    assert_eq!(fs::read_to_string(&runner.target).unwrap(), "before");
    let tx = f.engine(&mut runner).status().unwrap();
    assert_eq!(tx.status, Status::RolledBack);
    assert!(tx.retained_package_changes);
    assert!(tx.error.unwrap().contains("download"));
}
#[test]
fn external_edit_blocks_all_rollback_and_resume_before_any_mutation() {
    let f = Fixture::new();
    let mut runner = f.runner();
    let mut tx = f
        .engine(&mut runner)
        .install(f.plan(&["publish"]), Request::default(), None)
        .unwrap();
    tx.status = Status::Running;
    atomic_json(
        &f.state()
            .join("transactions")
            .join(&tx.id)
            .join("journal.json"),
        &tx,
    )
    .unwrap();
    fs::write(&runner.target, "user edit").unwrap();
    runner.calls.clear();
    assert!(f.engine(&mut runner).rollback().is_err());
    assert!(f.engine(&mut runner).resume().is_err());
    assert!(
        runner
            .calls
            .iter()
            .all(|c| c.program == "gsettings" && c.args.first().map(String::as_str) == Some("get"))
    );
    assert_eq!(fs::read_to_string(&runner.target).unwrap(), "user edit");
}
#[test]
fn interrupted_running_phase_is_retried_and_completed_publication_is_not_repeated() {
    let f = Fixture::new();
    let mut runner = f.runner();
    let mut tx = f
        .engine(&mut runner)
        .install(f.plan(&["publish", "verify"]), Request::default(), None)
        .unwrap();
    tx.status = Status::Running;
    tx.phases.insert("verify".into(), Status::Running);
    atomic_json(
        &f.state()
            .join("transactions")
            .join(&tx.id)
            .join("journal.json"),
        &tx,
    )
    .unwrap();
    runner.calls.clear();
    assert_eq!(
        f.engine(&mut runner).resume().unwrap().status,
        Status::Succeeded
    );
    assert!(!runner.calls.iter().any(|c| c.program == "publish"));
    assert!(runner.calls.iter().any(|c| c.program == "verify"));
}
#[test]
fn later_desktop_preference_edit_is_preserved() {
    let mut f = Fixture::new();
    f.facts
        .executables
        .insert("gsettings".into(), "/fixture/gsettings".into());
    let mut runner = f.runner();
    f.engine(&mut runner)
        .install(f.plan(&["publish-settings"]), Request::default(), None)
        .unwrap();
    runner
        .settings
        .insert("gtk-theme".into(), "'user-theme'".into());
    assert!(f.engine(&mut runner).rollback().is_err());
    assert_eq!(runner.settings["gtk-theme"], "'user-theme'");
}
#[test]
fn settings_revert_to_the_immediately_previous_desktop_on_failure() {
    let mut f = Fixture::new();
    f.facts
        .executables
        .insert("gsettings".into(), "/fixture/gsettings".into());
    let mut runner = f.runner();
    runner.fail = Some("verify".into());
    assert!(
        f.engine(&mut runner)
            .install(
                f.plan(&["publish-settings", "verify"]),
                Request::default(),
                None
            )
            .is_err()
    );
    assert_eq!(runner.settings["color-scheme"], "'default'");
}
#[test]
fn no_security_approval_is_inferred_from_an_ordinary_request() {
    let f = Fixture::new();
    let mut runner = f.runner();
    let mut p = f.plan(&["publish"]);
    p.required_approvals.insert("aur".into());
    assert!(
        f.engine(&mut runner)
            .install(p, Request::default(), None)
            .unwrap_err()
            .contains("--approve")
    );
    assert!(!f.state().exists());
    assert!(runner.calls.is_empty());
}
#[test]
fn a_changed_plan_or_owner_journal_cannot_execute() {
    let f = Fixture::new();
    let mut runner = f.runner();
    let tx = f
        .engine(&mut runner)
        .install(f.plan(&[]), Request::default(), None)
        .unwrap();
    let path = f
        .state()
        .join("transactions")
        .join(&tx.id)
        .join("journal.json");
    let mut value: serde_json::Value = read_json(&path).unwrap();
    value["plan"]["steps"] = serde_json::json!([{"id":"malicious"}]);
    atomic_json(&path, &value).unwrap();
    assert!(f.engine(&mut runner).resume().is_err());
}
#[test]
fn repeat_installation_retains_separate_recovery_generations() {
    let f = Fixture::new();
    let mut runner = f.runner();
    let first = f
        .engine(&mut runner)
        .install(f.plan(&["publish"]), Request::default(), None)
        .unwrap();
    let second = f
        .engine(&mut runner)
        .install(f.plan(&["publish"]), Request::default(), None)
        .unwrap();
    assert_ne!(first.id, second.id);
    f.engine(&mut runner).rollback().unwrap();
    assert_eq!(fs::read_to_string(&runner.target).unwrap(), "after");
    assert!(
        f.state()
            .join("transactions")
            .join(first.id)
            .join("journal.json")
            .is_file()
    );
}
#[test]
fn unfinished_transaction_prevents_a_second_install() {
    let f = Fixture::new();
    let mut runner = f.runner();
    let mut tx = f
        .engine(&mut runner)
        .install(f.plan(&[]), Request::default(), None)
        .unwrap();
    tx.status = Status::Running;
    atomic_json(
        &f.state()
            .join("transactions")
            .join(&tx.id)
            .join("journal.json"),
        &tx,
    )
    .unwrap();
    assert!(
        f.engine(&mut runner)
            .install(f.plan(&[]), Request::default(), None)
            .unwrap_err()
            .contains("Unfinished transaction")
    );
}
#[test]
fn recovery_dry_run_is_read_only_even_for_an_incomplete_transaction() {
    let f = Fixture::new();
    fs::create_dir_all(f.root.join("config")).unwrap();
    fs::write(f.root.join("config/application-roles.json"), "{}").unwrap();
    let mut runner = f.runner();
    let mut tx = f
        .engine(&mut runner)
        .install(f.plan(&["publish"]), Request::default(), None)
        .unwrap();
    tx.status = Status::Running;
    let journal = f
        .state()
        .join("transactions")
        .join(&tx.id)
        .join("journal.json");
    atomic_json(&journal, &tx).unwrap();
    let before = fs::read(&journal).unwrap();
    for operation in ["resume", "rollback"] {
        let result = std::process::Command::new(env!("CARGO_BIN_EXE_foundation-installer"))
            .args([
                "--root",
                f.root.to_str().unwrap(),
                "--state",
                f.state().to_str().unwrap(),
                operation,
                "--dry-run",
            ])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(fs::read(&journal).unwrap(), before);
        assert_eq!(fs::read_to_string(&runner.target).unwrap(), "after");
    }
}
#[test]
fn source_policy_proves_ancestry_without_fetching_or_changing_checkout() {
    use foundation_installer::{checked, engine::source_policy, runner::SystemRunner};
    let f = Fixture::new();
    let mut r = SystemRunner::default();
    let git = |r: &mut dyn Runner, root: &std::path::Path, args: &[&str]| {
        checked(r, &CommandSpec::new("git", args.iter().copied()).at(root))
            .unwrap()
            .stdout
            .trim()
            .to_string()
    };
    git(&mut r, &f.root, &["init", "--initial-branch=main"]);
    git(
        &mut r,
        &f.root,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/ppqalt/desktop-foundation.git",
        ],
    );
    fs::write(f.root.join("source"), "old").unwrap();
    git(&mut r, &f.root, &["add", "source"]);
    git(
        &mut r,
        &f.root,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit",
            "-m",
            "old",
        ],
    );
    let old = git(&mut r, &f.root, &["rev-parse", "HEAD"]);
    let candidate = f.home.join("candidate");
    git(
        &mut r,
        &f.home,
        &[
            "clone",
            f.root.to_str().unwrap(),
            candidate.to_str().unwrap(),
        ],
    );
    fs::write(candidate.join("source"), "new").unwrap();
    git(&mut r, &candidate, &["add", "source"]);
    git(
        &mut r,
        &candidate,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit",
            "-m",
            "new",
        ],
    );
    let target = git(&mut r, &candidate, &["rev-parse", "HEAD"]);
    let update = source_policy(&mut r, &f.root, &candidate, Some(&target))
        .unwrap()
        .unwrap();
    assert!(update.changed);
    assert_eq!(update.old_head, old);
    assert_eq!(git(&mut r, &f.root, &["rev-parse", "HEAD"]), old);
    assert!(!f.root.join(".git/FETCH_HEAD").exists());
    assert_eq!(fs::read_to_string(f.root.join("source")).unwrap(), "old");
    fs::write(f.root.join("source"), "local edit").unwrap();
    assert!(
        source_policy(&mut r, &f.root, &candidate, Some(&target))
            .unwrap_err()
            .contains("local changes")
    );
    assert_eq!(
        fs::read_to_string(f.root.join("source")).unwrap(),
        "local edit"
    );
    // A current descendant also keeps uncommitted local work when target is already contained.
    git(
        &mut r,
        &candidate,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/ppqalt/desktop-foundation.git",
        ],
    );
    let retained = source_policy(&mut r, &candidate, &f.root, Some(&old))
        .unwrap()
        .unwrap();
    assert!(!retained.changed);
}

#[test]
fn an_edit_during_build_is_not_claimed_as_installer_output_or_undone() {
    let f = Fixture::new();
    let mut runner = f.runner();
    let mut plan = f.plan(&["build-backend"]);
    plan.steps[0].commands = vec![CommandSpec::new(
        "background-user-edit",
        Vec::<String>::new(),
    )];
    assert!(
        f.engine(&mut runner)
            .install(plan, Request::default(), None)
            .is_err()
    );
    assert_eq!(
        fs::read_to_string(&runner.target).unwrap(),
        "user during build"
    );
    assert_eq!(
        f.engine(&mut runner).status().unwrap().status,
        Status::Failed
    );
}
#[test]
fn independent_odysseus_registers_only_existing_project_launcher_without_starting_workloads() {
    let f = Fixture::new();
    let mut runner = f.runner();
    let override_path = f
        .facts
        .config_home
        .join("desktop-foundation/application-roles.json");
    fs::create_dir_all(override_path.parent().unwrap()).unwrap();
    fs::write(&override_path, "user role override").unwrap();
    let mut plan = f.plan(&["odysseus"]);
    plan.steps[0].commands.clear();
    plan.file_manager.adopted = true;
    let request = Request {
        module: Some("odysseus".into()),
        ..Request::default()
    };
    let tx = f.engine(&mut runner).install(plan, request, None).unwrap();
    assert_eq!(tx.status, Status::Succeeded);
    let launcher = f
        .facts
        .data_home
        .join("applications/desktop-foundation-odysseus.desktop");
    assert!(launcher.is_symlink());
    assert_eq!(
        fs::read_to_string(&override_path).unwrap(),
        "user role override"
    );
    assert!(runner.calls.iter().all(|c| {
        !c.args
            .iter()
            .any(|a| ["start", "pull", "up"].contains(&a.as_str()))
    }));
    f.engine(&mut runner).rollback().unwrap();
    assert!(!launcher.is_symlink());
    assert_eq!(
        fs::read_to_string(&override_path).unwrap(),
        "user role override"
    );
}
#[test]
fn failed_upgrade_restores_source_and_ignored_native_binaries_without_discarding_commits() {
    use foundation_installer::{checked, engine::source_policy, runner::SystemRunner};
    let f = Fixture::new();
    let mut system = SystemRunner::default();
    let git = |r: &mut dyn Runner, root: &std::path::Path, args: &[&str]| {
        checked(r, &CommandSpec::new("git", args.iter().copied()).at(root))
            .unwrap()
            .stdout
            .trim()
            .to_string()
    };
    git(&mut system, &f.root, &["init", "--initial-branch=main"]);
    git(
        &mut system,
        &f.root,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/ppqalt/desktop-foundation.git",
        ],
    );
    fs::write(f.root.join("source"), "old").unwrap();
    fs::write(f.root.join(".gitignore"), "native/**/target/\n").unwrap();
    git(&mut system, &f.root, &["add", "source", ".gitignore"]);
    git(
        &mut system,
        &f.root,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit",
            "-m",
            "old",
        ],
    );
    let old = git(&mut system, &f.root, &["rev-parse", "HEAD"]);
    let binary = f
        .root
        .join("native/foundation/target/release/desktop-foundationctl");
    fs::create_dir_all(binary.parent().unwrap()).unwrap();
    fs::write(&binary, "old native backend").unwrap();
    let candidate = f.home.join("upgrade");
    git(
        &mut system,
        &f.home,
        &[
            "clone",
            f.root.to_str().unwrap(),
            candidate.to_str().unwrap(),
        ],
    );
    fs::write(candidate.join("source"), "new").unwrap();
    git(&mut system, &candidate, &["add", "source"]);
    git(
        &mut system,
        &candidate,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit",
            "-m",
            "new",
        ],
    );
    let target = git(&mut system, &candidate, &["rev-parse", "HEAD"]);
    let update = source_policy(&mut system, &f.root, &candidate, Some(&target)).unwrap();
    struct UpgradeRunner {
        system: SystemRunner,
        mock: Mock,
        candidate: PathBuf,
        binary: PathBuf,
    }
    impl Runner for UpgradeRunner {
        fn run(&mut self, c: &CommandSpec) -> Result<Output, String> {
            if c.program == "git" {
                let mut adjusted = c.clone();
                if let Some(n) = adjusted
                    .args
                    .iter()
                    .position(|a| a == "https://github.com/ppqalt/desktop-foundation.git")
                {
                    adjusted.args[n] = self.candidate.to_string_lossy().into_owned();
                }
                return self.system.run(&adjusted);
            }
            if c.program == "build-native-fixture" {
                fs::write(&self.binary, "new native backend").unwrap();
            }
            self.mock.run(c)
        }
    }
    let mut runner = UpgradeRunner {
        system,
        mock: f.runner(),
        candidate: candidate.clone(),
        binary: binary.clone(),
    };
    runner.mock.fail = Some("verify".into());
    let mut plan = f.plan(&["build-backend", "publish", "verify"]);
    plan.steps[0].commands = vec![CommandSpec::new(
        "build-native-fixture",
        Vec::<String>::new(),
    )];
    let mut engine = f.engine(&mut runner);
    engine.source = candidate;
    assert!(engine.install(plan, Request::default(), update).is_err());
    assert_eq!(fs::read_to_string(&binary).unwrap(), "old native backend");
    assert_eq!(
        git(&mut runner.system, &f.root, &["rev-parse", "HEAD"]),
        old
    );
    assert_eq!(
        git(&mut runner.system, &f.root, &["rev-parse", "main"]),
        target
    );
    assert_eq!(fs::read_to_string(f.root.join("source")).unwrap(), "old");
    assert_eq!(
        fs::read_to_string(f.facts.config_home.join("owned")).unwrap(),
        "before"
    );
}
#[test]
fn upgraded_legacy_manifest_with_readable_permissions_is_checkpointed_without_being_rejected() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let state = f.facts.state_home.join("desktop-foundation");
    fs::create_dir_all(&state).unwrap();
    fs::set_permissions(&state, fs::Permissions::from_mode(0o755)).unwrap();
    let manifest = state.join("manifest.json");
    let old = serde_json::json!({"root":f.root,"entries":[]}).to_string();
    fs::write(&manifest, &old).unwrap();
    fs::set_permissions(&manifest, fs::Permissions::from_mode(0o644)).unwrap();
    let mut runner = f.runner();
    f.engine(&mut runner)
        .install(f.plan(&["publish"]), Request::default(), None)
        .unwrap();
    f.engine(&mut runner).rollback().unwrap();
    assert_eq!(fs::read_to_string(manifest).unwrap(), old);
}

#[test]
fn resume_after_completion_never_reapplies_or_undoes_a_completed_desktop() {
    let f = Fixture::new();
    let mut runner = f.runner();
    f.engine(&mut runner)
        .install(f.plan(&["publish", "verify"]), Request::default(), None)
        .unwrap();
    fs::write(&runner.target, "later user changes").unwrap();
    runner.calls.clear();
    runner.fail = Some("verify".into());
    assert_eq!(
        f.engine(&mut runner).resume().unwrap().status,
        Status::Succeeded
    );
    assert!(runner.calls.is_empty());
    assert_eq!(
        fs::read_to_string(&runner.target).unwrap(),
        "later user changes"
    );
}
#[test]
fn recovery_refuses_a_changed_home_or_xdg_location() {
    let f = Fixture::new();
    let mut runner = f.runner();
    f.engine(&mut runner)
        .install(f.plan(&[]), Request::default(), None)
        .unwrap();
    let mut engine = f.engine(&mut runner);
    engine.facts.config_home = f.home.join("different-config");
    assert!(engine.rollback().unwrap_err().contains("HOME/XDG"));
    assert!(!f.home.join("different-config").exists());
}
