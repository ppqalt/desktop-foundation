//! Installer orchestration with inert effects; never invokes sudo or a real helper.
use desktop_foundationctl::{
    Result, deploy,
    install::{self, Options, Runtime},
    invalid,
};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
#[test]
fn repository_default_hardware_profile_is_available() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    assert_eq!(Options::parse(&root, &[]).unwrap().profile, "default");
}
#[test]
fn repository_package_manifests_are_valid_and_have_no_duplicates() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for group in [
        "core",
        "personal",
        "greeter",
        "firmware",
        "dev",
        "cachyos-host",
    ] {
        let packages = install::manifest(&root, group).unwrap();
        let unique: std::collections::HashSet<_> = packages.iter().collect();
        assert_eq!(packages.len(), unique.len(), "duplicate in {group}");
    }
}
#[test]
fn core_manifest_excludes_personal_desktop_applications() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let core = install::manifest(&root, "core").unwrap();
    for name in [
        "brave-origin-nightly-bin",
        "nautilus",
        "papers",
        "loupe",
        "gnome-text-editor",
        "steam",
        "vesktop-bin",
        "chatgpt-desktop-bin",
    ] {
        assert!(!core.iter().any(|package| package == name), "{name}");
    }
}
#[test]
fn malformed_manifests_and_invalid_group_names_are_rejected() {
    let f = Fixture::new();
    for content in [
        "packages = [\"-bad\"]",
        "packages = [3]",
        "packages = []\nextra = true",
        "packages = [",
    ] {
        fs::write(f.root.join("packages/core.toml"), content).unwrap();
        assert!(install::manifest(&f.root, "core").is_err());
    }
    assert!(install::manifest(&f.root, "../core").is_err());
}
#[test]
fn reads_legacy_manifest_only_when_toml_is_absent() {
    let f = Fixture::new();
    let path = f.root.join("packages/core.toml");
    fs::remove_file(&path).unwrap();
    fs::write(
        f.root.join("packages/core.txt"),
        "# existing checkout\nlegacy-package\n",
    )
    .unwrap();
    assert_eq!(
        install::manifest(&f.root, "core").unwrap(),
        ["legacy-package"]
    );
    fs::write(&path, "bad = true\n").unwrap();
    assert!(install::manifest(&f.root, "core").is_err());
}
struct Fixture {
    base: PathBuf,
    root: PathBuf,
    paths: deploy::Paths,
}
impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "foundation-installer-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let root = base.join("checkout with spaces");
        for path in ["profiles/default", "packages", "config", "apps"] {
            fs::create_dir_all(root.join(path)).unwrap();
        }
        for group in [
            "core",
            "personal",
            "standard",
            "steam",
            "greeter",
            "firmware",
            "recording",
            "niri-build",
            "cachyos-host",
            "wallpaper",
        ] {
            fs::write(
                root.join(format!("packages/{group}.toml")),
                format!("packages = [\"{group}-package\"]\n"),
            )
            .unwrap();
        }
        let app = json!({"package":"fixture-browser","executable":"fixture-browser","desktop":"fixture.desktop","mimes":[]});
        fs::write(
            root.join("config/application-roles.json"),
            json!({"browser":app,"personalBrowser":app,"terminal":app}).to_string(),
        )
        .unwrap();
        fs::write(
            root.join("config/app-mods.json"),
            json!({"spicetify":{"enabled":true},"geode":{"enabled":true}}).to_string(),
        )
        .unwrap();
        fs::write(
            root.join("apps/personal.json"),
            json!({"chatgpt":app,"steam":app,"vesktop":app}).to_string(),
        )
        .unwrap();
        let home = base.join("home");
        let paths = deploy::Paths {
            home: home.clone(),
            config: home.join("config"),
            state: home.join("state/desktop-foundation"),
            data: home.join("data"),
        };
        Self { base, root, paths }
    }
    fn options(&self, args: &[&str]) -> Options {
        Options::parse(
            &self.root,
            &args.iter().map(|s| (*s).into()).collect::<Vec<_>>(),
        )
        .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.base).unwrap();
    }
}
#[derive(Default)]
struct Fake {
    commands: Vec<Vec<String>>,
    queries: Vec<Vec<String>>,
    validations: RefCell<Vec<String>>,
    installed: bool,
    retired: bool,
    removal_blocked: bool,
    available: bool,
    variant: bool,
    conflict: bool,
    missing_app: bool,
    missing_recorder: bool,
    missing_recording_tool: Option<String>,
    manager: Option<String>,
    no_pacman: bool,
    root: bool,
    no_apparmor: bool,
    lucky38: bool,
    bad_boot: bool,
    failure: Option<String>,
    cachyos: bool,
    dmem: bool,
    remote: bool,
    active_units: Vec<&'static str>,
    enabled_units: Vec<&'static str>,
    user_enabled_units: Vec<&'static str>,
}
impl Fake {
    fn named(&self, name: &str) -> bool {
        self.commands.iter().any(|c| {
            c.iter()
                .any(|s| Path::new(s).file_name().is_some_and(|v| v == name))
        })
    }
}
impl Runtime for Fake {
    fn display_manager(&self) -> Result<Option<String>> {
        Ok(self.manager.clone())
    }
    fn query(&mut self, args: &[String]) -> Result<bool> {
        self.queries.push(args.to_vec());
        Ok(if args[0] == "pacman" && args[1] == "-Qq" {
            self.retired
        } else if args[0] == "pacman" && args[1] == "-Rp" {
            args.len() > 3 && !self.removal_blocked
        } else if args[0] == "pacman" && args[1] == "-Qd" {
            args[2] == "gamescope"
        } else if args.get(1).map(String::as_str) == Some("-T") {
            self.installed
        } else if args.first().is_some_and(|s| s == "systemctl") && self.cachyos {
            let unit = args.last().unwrap().as_str();
            match args[1].as_str() {
                "is-enabled" => self.enabled_units.contains(&unit),
                "is-active" => self.active_units.contains(&unit),
                _ => false,
            }
        } else {
            self.available
        })
    }
    fn command(&mut self, args: &[String]) -> Result<()> {
        self.commands.push(args.to_vec());
        if self.failure.as_ref().is_some_and(|name| {
            args.iter()
                .any(|s| Path::new(s).file_name().is_some_and(|v| v == name.as_str()))
        }) {
            return Err(invalid("fixture command failed"));
        }
        Ok(())
    }
    fn executable(&self, name: &str) -> bool {
        if name == "pacman" {
            !self.no_pacman
        } else if name == "gpu-screen-recorder" {
            !self.missing_recorder
        } else if ["ffmpeg", "ffprobe"].contains(&name) {
            self.missing_recording_tool.as_deref() != Some(name)
        } else {
            self.variant
        }
    }
    fn validate_app(&self, name: &str, _: &Value) -> Result<()> {
        self.validations.borrow_mut().push(name.into());
        if self.missing_app {
            Err(invalid("fixture application missing"))
        } else {
            Ok(())
        }
    }
    fn desktop_exists(&self, _: &str) -> Result<bool> {
        Ok(self.variant)
    }
    fn uid(&self) -> u32 {
        if self.root { 0 } else { 1000 }
    }
    fn conflicts(&self, root: &Path, paths: &deploy::Paths, _: bool) -> Result<Vec<String>> {
        if self.conflict {
            Ok(vec!["fixture conflict".into()])
        } else {
            deploy::inspect(root, paths)
        }
    }
    fn lucky38_hardware(&self) -> bool {
        self.lucky38
    }
    fn apparmor_enabled(&self) -> bool {
        !self.no_apparmor
    }
    fn clean_boot_supported(&self) -> bool {
        !self.bad_boot
    }
    fn cachyos(&self) -> bool {
        self.cachyos
    }
    fn has_dmem(&self) -> bool {
        self.dmem
    }
    fn remote_install(&self) -> bool {
        self.remote
    }
    fn resolved_plugin_configured(&self) -> Result<bool> {
        Ok(self.cachyos)
    }
    fn boot_enabled_units(&mut self, user: bool, units: &[&str]) -> Result<Vec<String>> {
        let configured = if user {
            &self.user_enabled_units
        } else {
            &self.enabled_units
        };
        Ok(units
            .iter()
            .filter(|unit| configured.contains(unit))
            .map(|unit| (*unit).into())
            .collect())
    }
}

#[test]
fn desktop_cleanup_is_dependency_checked_and_never_recursive() {
    let f = Fixture::new();
    let mut r = Fake {
        retired: true,
        removal_blocked: true,
        ..Fake::default()
    };
    assert!(Options::parse(&f.root, &["--cleanup-apps".into(), "--no-packages".into()]).is_err());
    for args in [
        &["--core", "--no-greeter", "--no-packages"][..],
        &["--core", "--no-greeter", "--dry-run"],
        &["--core", "--no-greeter", "--dry-run", "--cleanup-apps"][..],
        &["--core", "--no-greeter"][..],
    ] {
        r.installed = true;
        install::execute(&f.root, &f.paths, &f.options(args), &mut r).unwrap();
        assert!(!r.named("-R") && !r.named("--asexplicit"));
        r.commands.clear();
    }
    let options = f.options(&["--core", "--no-greeter", "--cleanup-apps"]);
    let error = install::execute(&f.root, &f.paths, &options, &mut r).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("blocked by package dependencies")
    );
    assert!(!r.named("-R") && !r.named("--asexplicit"));

    r.removal_blocked = false;
    install::execute(&f.root, &f.paths, &options, &mut r).unwrap();
    let changes: Vec<_> = r
        .commands
        .iter()
        .filter(|c| c.iter().any(|a| a == "-D" || a == "-R"))
        .collect();
    assert_eq!(changes.len(), 2);
    assert_eq!(
        changes[1].as_slice(),
        ["sudo", "pacman", "-D", "--asexplicit", "--", "gamescope"]
    );
    assert_eq!(
        changes[0].as_slice(),
        [
            "sudo",
            "pacman",
            "-R",
            "--",
            "alacritty",
            "meld",
            "lutris",
            "cachyos-gaming-applications"
        ]
    );
    let host = install::manifest(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
        "cachyos-host",
    )
    .unwrap();
    assert!(host.iter().any(|p| p == "gamescope"));
    assert!(
        !host
            .iter()
            .any(|p| matches!(p.as_str(), "lutris" | "cachyos-gaming-applications"))
    );
    r.retired = false;
    r.commands.clear();
    install::execute(&f.root, &f.paths, &options, &mut r).unwrap();
    assert!(!r.named("-R") && !r.named("--asexplicit"));
}

#[test]
fn cachyos_host_plan_is_read_only() {
    let f = Fixture::new();
    let mut r = Fake {
        cachyos: true,
        ..Fake::default()
    };
    install::execute(&f.root, &f.paths, &f.options(&["--dry-run"]), &mut r).unwrap();
    assert_eq!(r.commands.len(), 1);
    assert!(r.named("deploy"));
    assert!(!r.named("sudo"));
    assert!(!f.paths.home.exists());
}

#[test]
fn cachyos_host_defaults_are_applied_without_restarting_docker_or_replacing_firewall() {
    let f = Fixture::new();
    fs::create_dir_all(&f.paths.state).unwrap();
    let mut r = Fake {
        cachyos: true,
        dmem: true,
        enabled_units: vec![
            "docker.service",
            "docker.socket",
            "containerd.service",
            "ollama.service",
            "firewalld.service",
        ],
        user_enabled_units: vec![
            "docker.service",
            "docker-desktop.service",
            "ollama.socket",
            "psd.service",
        ],
        ..Fake::default()
    };
    let options = f.options(&["--no-greeter"]);
    install::execute(&f.root, &f.paths, &options, &mut r).unwrap();
    for provisioned in [
        "--cachyos-host",
        "bluetooth.service",
        "ananicy-cpp.service",
        "systemd-oomd.service",
        "bpftune.service",
        "maintenance",
        "cachyos-rate-mirrors.timer",
        "cachyos-rate-mirrors.service",
        "dmemcg-booster-system.service",
        "dmemcg-booster-user.service",
        "apparmor.service",
        "systemd-resolved.service",
        "dns",
    ] {
        assert!(r.named(provisioned), "missing {provisioned}");
    }
    assert!(
        !r.named("arch-update.timer"),
        "legacy update timer must not be re-enabled"
    );
    assert!(r.commands.iter().any(|args| args
        == &[
            "sudo",
            "systemctl",
            "disable",
            "docker.service",
            "docker.socket",
            "containerd.service",
            "ollama.service"
        ]));
    assert!(r.commands.iter().any(|args| args
        == &[
            "systemctl",
            "--user",
            "disable",
            "docker.service",
            "docker-desktop.service",
            "ollama.socket"
        ]));
    assert!(!r.named("psd.service"));
    assert!(
        !r.commands
            .iter()
            .any(|args| args.iter().any(|arg| arg == "stop" || arg == "mask"))
    );
    assert!(!r.named("ufw"));
    assert!(f.paths.state.join("cachyos-host-vram").is_file());

    r.commands.clear();
    r.enabled_units
        .push("desktop-foundation-mirrors-delay.timer");
    r.active_units.push("systemd-networkd.service");
    install::execute(&f.root, &f.paths, &options, &mut r).unwrap();
    assert!(!r.named("cachyos-rate-mirrors.timer"));
    assert!(!r.named("desktop-foundation-mirrors-delay.timer"));
    assert!(!r.named("cachyos-rate-mirrors.service"));
    assert!(!r.named("dns"));
    assert!(!r.named("systemd-resolved.service"));
}

#[test]
fn cachyos_host_profile_can_be_omitted_and_remote_install_defers_network_policy() {
    let f = Fixture::new();
    fs::create_dir_all(&f.paths.state).unwrap();
    let mut r = Fake {
        cachyos: true,
        remote: true,
        ..Fake::default()
    };
    let args = ["--no-greeter"];
    install::execute(&f.root, &f.paths, &f.options(&args), &mut r).unwrap();
    assert!(!r.named("ufw"));
    assert!(!r.named("dns"));
    assert!(!r.named("dmemcg-booster-system.service"));
    assert!(!f.paths.state.join("cachyos-host-vram").exists());
    r.commands.clear();
    let opts = f.options(&[args.as_slice(), &["--no-host-defaults"]].concat());
    install::execute(&f.root, &f.paths, &opts, &mut r).unwrap();
    assert!(!r.named("--cachyos-host"));
    assert!(!r.named("bpftune.service"));
}

#[test]
fn cachyos_host_defaults_enable_package_firewall_and_retry_failed_mirror_ranking() {
    let f = Fixture::new();
    fs::create_dir_all(&f.paths.state).unwrap();
    let mut r = Fake {
        cachyos: true,
        failure: Some("cachyos-rate-mirrors.service".into()),
        ..Fake::default()
    };
    let options = f.options(&["--no-greeter"]);
    install::execute(&f.root, &f.paths, &options, &mut r).unwrap();
    assert!(
        r.commands
            .iter()
            .any(|args| args == &["sudo", "ufw", "--force", "enable"])
    );
    assert!(!f.paths.state.join("cachyos-mirrors-ranked").exists());

    r.failure = None;
    r.commands.clear();
    r.active_units.push("ufw.service");
    install::execute(&f.root, &f.paths, &options, &mut r).unwrap();
    assert!(
        r.commands
            .iter()
            .any(|args| args == &["sudo", "systemctl", "enable", "ufw.service"])
    );
    assert!(!r.named("ufw"));
    assert!(f.paths.state.join("cachyos-mirrors-ranked").is_file());
}
#[test]
fn flags_preserve_layer_defaults_and_reject_unsafe_input() {
    let f = Fixture::new();
    assert!(!f.options(&[]).personal);
    assert!(!f.options(&["--core"]).personal);
    assert!(!f.options(&["--no-greeter"]).greeter);
    assert_eq!(f.options(&["--profile=default"]).profile, "default");
    assert_eq!(
        f.options(&["--hardware-profile=default"]).profile,
        "default"
    );
    for args in [
        vec!["--core", "--personal"],
        vec!["--profile", "../default"],
        vec!["--dry-run", "--check"],
        vec!["--profile"],
        vec!["--no-such-option"],
    ] {
        assert!(
            Options::parse(
                &f.root,
                &args.iter().map(|s| (*s).into()).collect::<Vec<_>>()
            )
            .is_err()
        );
    }
}
#[test]
fn dry_run_is_read_only_and_only_calls_deployment_inspection() {
    let f = Fixture::new();
    let mut r = Fake::default();
    install::execute(&f.root, &f.paths, &f.options(&["--dry-run"]), &mut r).unwrap();
    assert!(!f.paths.home.exists());
    assert_eq!(r.commands.len(), 1);
    assert_eq!(Path::new(&r.commands[0][0]).file_name().unwrap(), "deploy");
    assert!(r.commands[0].contains(&"--dry-run".into()));
    assert!(!r.named("sudo"));
    assert!(!r.named("build-backend"));
}
#[test]
fn check_only_dispatches_read_only_doctor() {
    let f = Fixture::new();
    let mut r = Fake::default();
    install::execute(
        &f.root,
        &f.paths,
        &f.options(&["--check", "--core", "--no-greeter"]),
        &mut r,
    )
    .unwrap();
    assert_eq!(r.commands.len(), 1);
    assert!(r.named("doctor"));
    assert_eq!(
        &r.commands[0][1..],
        ["--installation", "--core", "--no-greeter"]
    );
    assert!(!f.paths.home.exists());
}
#[test]
fn core_without_packages_never_installs_packages_or_personal_adapters() {
    let f = Fixture::new();
    let mut r = Fake {
        installed: true,
        ..Fake::default()
    };
    let o = f.options(&["--core", "--no-greeter", "--no-packages"]);
    install::execute(&f.root, &f.paths, &o, &mut r).unwrap();
    for name in [
        "build-nothing",
        "build-backend",
        "preflight",
        "deploy",
        "preferences",
        "doctor",
    ] {
        assert!(r.named(name), "{name}");
    }
    for name in [
        "bootstrap",
        "applications",
        "paru-bootstrap",
        "install-app-mods",
        "browser-policy-setup",
        "boot-setup",
        "plymouth-setup",
        "system-setup",
    ] {
        assert!(!r.named(name), "{name}");
    }
    assert!(
        !r.commands
            .iter()
            .any(|c| c.iter().any(|s| s == "pacman" || s == "paru"))
    );
    assert!(
        r.commands
            .iter()
            .all(|c| !c.iter().any(|s| s.contains("python") || s.ends_with(".py")))
    );
    assert_eq!(
        r.commands.last().unwrap()[1..],
        ["--installation", "--core", "--no-greeter"]
    );
}
#[test]
fn personal_without_packages_validates_first_and_uses_shared_modification_checks() {
    let f = Fixture::new();
    let mut r = Fake {
        installed: true,
        ..Fake::default()
    };
    install::execute(
        &f.root,
        &f.paths,
        &f.options(&["--personal", "--no-packages"]),
        &mut r,
    )
    .unwrap();
    assert_eq!(
        *r.validations.borrow(),
        ["browser", "chatgpt", "steam", "vesktop"]
    );
    assert!(
        r.commands.iter().any(
            |c| c[0].ends_with("install-app-mods") && c[1..] == ["check", "--skip-unavailable"]
        )
    );
    assert!(r.named("browser-policy-setup"));
    assert!(
        r.commands
            .iter()
            .any(|c| c[0].ends_with("/theme-apply") && c[1..] == ["--installation"])
    );
    assert!(
        !r.commands
            .iter()
            .any(|c| c.iter().any(|s| s == "pacman" || s == "paru"))
    );
}
#[test]
fn ownership_missing_app_root_and_boot_conflicts_stop_before_sudo_or_builds() {
    let f = Fixture::new();
    for mut r in [
        Fake {
            conflict: true,
            ..Fake::default()
        },
        Fake {
            missing_app: true,
            ..Fake::default()
        },
        Fake {
            root: true,
            ..Fake::default()
        },
        Fake {
            no_pacman: true,
            ..Fake::default()
        },
        Fake {
            bad_boot: true,
            ..Fake::default()
        },
    ] {
        assert!(
            install::execute(
                &f.root,
                &f.paths,
                &f.options(&["--personal", "--no-packages", "--clean-boot"]),
                &mut r
            )
            .is_err()
        );
        assert!(r.commands.is_empty());
    }
}
#[test]
fn native_ownership_preflight_rejects_another_checkout() {
    let f = Fixture::new();
    fs::create_dir_all(&f.paths.state).unwrap();
    fs::write(
        f.paths.state.join("manifest.json"),
        json!({"root":f.base.join("other"),"entries":[]}).to_string(),
    )
    .unwrap();
    let mut r = Fake::default();
    assert!(install::execute(&f.root, &f.paths, &f.options(&["--core"]), &mut r).is_err());
    assert!(r.commands.is_empty());
}
#[test]
fn failure_does_not_continue_to_deploy_or_report_success_through_doctor() {
    let f = Fixture::new();
    let mut r = Fake {
        failure: Some("preflight".into()),
        ..Fake::default()
    };
    assert!(
        install::execute(
            &f.root,
            &f.paths,
            &f.options(&["--core", "--no-packages"]),
            &mut r
        )
        .is_err()
    );
    assert!(!r.named("deploy"));
    assert!(!r.named("doctor"));
}
#[test]
fn signed_packages_aur_review_and_foreign_variant_rules_are_preserved() {
    let f = Fixture::new();
    let app = json!({"package":"fixture","executable":"fixture","desktop":"fixture.desktop"});
    let mut adopted = Fake {
        installed: true,
        ..Fake::default()
    };
    install::provision(&mut adopted, &f.root, "fixture", &app, true).unwrap();
    assert!(adopted.commands.is_empty());
    let mut foreign = Fake {
        variant: true,
        ..Fake::default()
    };
    assert!(install::provision(&mut foreign, &f.root, "fixture", &app, true).is_err());
    assert!(foreign.commands.is_empty());
    let mut signed = Fake {
        available: true,
        ..Fake::default()
    };
    install::provision(&mut signed, &f.root, "fixture", &app, false).unwrap();
    assert_eq!(
        signed.commands,
        [vec![
            "sudo",
            "pacman",
            "-Syu",
            "--needed",
            "--noconfirm",
            "--ask=4",
            "fixture"
        ]]
    );
    let mut aur = Fake::default();
    install::provision(&mut aur, &f.root, "fixture", &app, true).unwrap();
    assert!(aur.named("paru-bootstrap"));
    assert_eq!(
        aur.commands[1],
        ["paru", "-S", "--needed", "--noconfirm", "fixture"]
    );
    let mut absent = Fake::default();
    assert!(install::provision(&mut absent, &f.root, "fixture", &app, false).is_err());
    assert!(absent.commands.is_empty());
}
#[test]
fn configuration_override_and_clean_boot_are_explicit() {
    let f = Fixture::new();
    fs::create_dir_all(f.paths.config.join("desktop-foundation")).unwrap();
    fs::write(
        f.paths.config.join("desktop-foundation/app-mods.json"),
        json!({"geode":{"enabled":false}}).to_string(),
    )
    .unwrap();
    assert_eq!(
        desktop_foundationctl::app_mods::configured_at(&f.root, &f.paths.config).unwrap(),
        ["spicetify"]
    );
    let mut r = Fake {
        installed: true,
        ..Fake::default()
    };
    install::execute(
        &f.root,
        &f.paths,
        &f.options(&["--core", "--no-packages", "--clean-boot"]),
        &mut r,
    )
    .unwrap();
    for name in [
        "boot-setup",
        "greeter-console-setup",
        "boot-optimize",
        "system-setup",
    ] {
        assert!(r.named(name));
    }
    assert!(!r.named("apparmor-setup"));
}
#[test]
fn invalid_package_and_modification_inputs_are_rejected_before_commands() {
    let f = Fixture::new();
    fs::write(
        f.root.join("packages/core.toml"),
        "packages = [\"--overwrite\"]\n",
    )
    .unwrap();
    let mut r = Fake::default();
    assert!(install::execute(&f.root, &f.paths, &f.options(&["--personal"]), &mut r).is_err());
    assert!(r.commands.is_empty());
    fs::write(
        f.root.join("packages/core.toml"),
        "packages = [\"package\"]\n",
    )
    .unwrap();
    fs::write(
        f.root.join("config/app-mods.json"),
        "{\"geode\":{\"enabled\":\"yes\"}}",
    )
    .unwrap();
    assert!(install::execute(&f.root, &f.paths, &f.options(&["--personal"]), &mut r).is_err());
    assert!(r.commands.is_empty());
}

#[test]
fn core_ignores_unselected_personal_modification_configuration() {
    let f = Fixture::new();
    fs::write(f.root.join("config/app-mods.json"), "not JSON").unwrap();
    let mut r = Fake {
        installed: true,
        ..Fake::default()
    };
    install::execute(
        &f.root,
        &f.paths,
        &f.options(&["--core", "--no-packages", "--no-greeter"]),
        &mut r,
    )
    .unwrap();
    assert!(!r.named("install-app-mods"));
}

#[test]
fn real_cli_plan_needs_no_python_and_leaves_private_home_absent() {
    use std::{os::unix::fs::PermissionsExt, process::Command};
    let f = Fixture::new();
    let bin = f.base.join("bin");
    fs::create_dir(&bin).unwrap();
    fs::create_dir(f.root.join("scripts")).unwrap();
    for file in [bin.join("pacman"), f.root.join("scripts/deploy")] {
        fs::write(&file, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_desktop-foundationctl"))
        .env_clear()
        .env("HOME", &f.paths.home)
        .env("PATH", &bin)
        .args(["--root", f.root.to_str().unwrap(), "install", "--dry-run"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("Application defaults: unchanged"));
    assert!(!f.paths.home.exists());
}

#[test]
fn standard_installs_only_requested_apps_and_does_not_change_defaults() {
    let f = Fixture::new();
    let mut r = Fake {
        installed: true,
        ..Fake::default()
    };
    install::execute(
        &f.root,
        &f.paths,
        &f.options(&["--standard", "--no-greeter"]),
        &mut r,
    )
    .unwrap();
    assert_eq!(
        *r.validations.borrow(),
        ["browser", "chatgpt", "vesktop", "steam"]
    );
    assert!(
        r.commands
            .iter()
            .any(|c| c.ends_with(&["steam".into(), "enroll".into()]))
    );
    assert!(r.commands.iter().any(|c| c.iter().any(|a| a == "--steam")));
    assert!(r.named("paru-bootstrap"));
    assert!(r.named("plymouth-setup"));
    assert!(
        r.commands
            .iter()
            .any(|c| c.last().is_some_and(|arg| arg == "browser-default"))
    );
    assert!(!r.named("install-app-mods"));
    assert!(r.named("browser-policy-setup"));
}

#[test]
fn selected_extra_does_not_apply_unselected_modifications() {
    let f = Fixture::new();
    let mut r = Fake {
        installed: true,
        ..Fake::default()
    };
    install::execute(
        &f.root,
        &f.paths,
        &f.options(&[
            "--minimal",
            "--extra",
            "spicetify",
            "--no-packages",
            "--no-greeter",
        ]),
        &mut r,
    )
    .unwrap();
    let command = r
        .commands
        .iter()
        .find(|c| c[0].ends_with("install-app-mods"))
        .unwrap();
    assert_eq!(&command[1..], ["check", "spicetify", "--skip-unavailable"]);
    assert!(!r.named("applications"));
}

#[test]
fn everything_installs_recording_package() {
    let f = Fixture::new();
    let mut r = Fake {
        available: true,
        variant: false,
        ..Fake::default()
    };
    install::execute(
        &f.root,
        &f.paths,
        &f.options(&["--personal", "--no-greeter"]),
        &mut r,
    )
    .unwrap();
    assert!(
        r.commands
            .iter()
            .any(|args| args.iter().any(|arg| arg == "--recording")),
        "full install must provision recording"
    );
}

#[test]
fn everything_without_packages_rejects_missing_recorder_before_mutation() {
    let f = Fixture::new();
    let mut r = Fake {
        missing_recorder: true,
        ..Fake::default()
    };
    let result = install::execute(
        &f.root,
        &f.paths,
        &f.options(&["--personal", "--no-packages"]),
        &mut r,
    );
    assert!(result.is_err());
    assert!(r.commands.is_empty());
}

#[test]
fn default_and_everything_install_patched_niri_before_configuration_deployment() {
    for flags in [&["--minimal"][..], &["--personal"][..]] {
        let f = Fixture::new();
        let mut r = Fake {
            available: true,
            ..Fake::default()
        };
        install::execute(&f.root, &f.paths, &f.options(flags), &mut r).unwrap();
        let package = r
            .commands
            .iter()
            .position(|c| {
                Path::new(&c[0])
                    .file_name()
                    .is_some_and(|n| n == "niri-package")
            })
            .unwrap();
        let deploy = r
            .commands
            .iter()
            .position(|c| Path::new(&c[0]).file_name().is_some_and(|n| n == "deploy"))
            .unwrap();
        assert!(package < deploy);
        assert_eq!(r.commands[package][1], "install");
    }
}
#[test]
fn stock_selection_uses_recorded_recovery_and_no_packages_never_runs_package_component() {
    let f = Fixture::new();
    let mut r = Fake {
        installed: true,
        ..Fake::default()
    };
    install::execute(&f.root, &f.paths, &f.options(&["--stock-niri"]), &mut r).unwrap();
    assert!(r.commands.iter().any(|c| {
        Path::new(&c[0])
            .file_name()
            .is_some_and(|n| n == "niri-package")
            && c[1] == "restore"
    }));
    let mut r = Fake {
        installed: true,
        ..Fake::default()
    };
    install::execute(&f.root, &f.paths, &f.options(&["--no-packages"]), &mut r).unwrap();
    assert!(!r.named("niri-package"));
}
#[test]
fn compositor_package_failure_stops_before_deploy() {
    let f = Fixture::new();
    let mut r = Fake {
        failure: Some("niri-package".into()),
        ..Fake::default()
    };
    assert!(install::execute(&f.root, &f.paths, &f.options(&[]), &mut r).is_err());
    assert!(!r.named("deploy"));
    assert!(!r.named("preflight"));
}

#[test]
fn recording_manifest_explicitly_includes_the_editor_and_validation_dependency() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let packages = install::manifest(&root, "recording").unwrap();
    assert!(packages.contains(&"gpu-screen-recorder".into()));
    assert!(packages.contains(&"ffmpeg".into()));
}
#[test]
fn selected_recording_checks_all_tools_before_mutation_or_success() {
    for tool in ["ffmpeg", "ffprobe"] {
        for mode in ["--no-packages", "--check"] {
            let f = Fixture::new();
            let mut r = Fake {
                missing_recording_tool: Some(tool.into()),
                ..Fake::default()
            };
            let result = install::execute(
                &f.root,
                &f.paths,
                &f.options(&["--extra", "recording", mode, "--no-greeter"]),
                &mut r,
            );
            assert!(result.unwrap_err().to_string().contains(tool));
            assert!(r.commands.is_empty());
        }
        let f = Fixture::new();
        let mut r = Fake {
            available: true,
            missing_recording_tool: Some(tool.into()),
            ..Fake::default()
        };
        let result = install::execute(
            &f.root,
            &f.paths,
            &f.options(&["--personal", "--no-greeter"]),
            &mut r,
        );
        assert!(result.unwrap_err().to_string().contains(tool));
        assert!(!r.named("deploy") && !r.named("doctor") && !r.named("build-nothing"));
    }
}
#[test]
fn automatic_login_setup_preserves_existing_managers_and_provisions_empty_systems() {
    for manager in [
        None,
        Some("sddm.service"),
        Some("gdm.service"),
        Some("lightdm.service"),
        Some("greetd.service"),
    ] {
        let f = Fixture::new();
        let mut r = Fake {
            available: true,
            manager: manager.map(String::from),
            ..Fake::default()
        };
        install::execute(&f.root, &f.paths, &f.options(&["--minimal"]), &mut r).unwrap();
        assert_eq!(r.named("system-setup"), manager.is_none());
        let bootstrap = r
            .commands
            .iter()
            .find(|args| args[0].ends_with("/bootstrap"))
            .unwrap();
        assert_eq!(
            bootstrap.iter().any(|s| s == "--greeter"),
            manager.is_none()
        );
        let doctor = r
            .commands
            .iter()
            .find(|args| args[0].ends_with("/doctor"))
            .unwrap();
        assert_eq!(
            doctor.iter().any(|s| s == "--no-greeter"),
            manager.is_some()
        );
    }
}
#[test]
fn explicit_greeter_conflict_is_rejected_before_packages_or_deployment() {
    let f = Fixture::new();
    let mut r = Fake {
        manager: Some("sddm.service".into()),
        available: true,
        ..Fake::default()
    };
    let error =
        install::execute(&f.root, &f.paths, &f.options(&["--greeter"]), &mut r).unwrap_err();
    assert!(error.to_string().contains("sddm.service"));
    assert!(r.commands.is_empty());
    install::execute(&f.root, &f.paths, &f.options(&["--no-greeter"]), &mut r).unwrap();
    assert!(!r.named("system-setup"));
}
#[test]
fn configured_manager_detection_is_read_only_and_preserves_broken_or_custom_aliases() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let alias = f.base.join("display-manager.service");
    assert_eq!(install::configured_display_manager(&alias).unwrap(), None);
    symlink("/missing/sddm.service", &alias).unwrap();
    assert_eq!(
        install::configured_display_manager(&alias)
            .unwrap()
            .as_deref(),
        Some("sddm.service")
    );
    fs::remove_file(&alias).unwrap();
    fs::write(&alias, "[Service]\nExecStart=/custom/manager\n").unwrap();
    assert_eq!(
        install::configured_display_manager(&alias)
            .unwrap()
            .as_deref(),
        Some("display-manager.service")
    );
    assert!(
        fs::read_to_string(alias)
            .unwrap()
            .contains("/custom/manager")
    );
}

#[test]
fn apparmor_activation_is_detected_before_any_mutation_and_rechecked_by_writer() {
    let f = Fixture::new();
    let options = f.options(&["--core"]);
    let mut unsupported = Fake {
        no_apparmor: true,
        failure: Some("apparmor-setup".into()),
        ..Fake::default()
    };
    assert!(install::execute(&f.root, &f.paths, &options, &mut unsupported).is_err());
    assert_eq!(unsupported.commands.len(), 1);
    assert_eq!(unsupported.commands[0].last().unwrap(), "check");
    assert!(!unsupported.named("sudo"));
    assert!(!unsupported.named("deploy"));

    let mut supported = Fake {
        no_apparmor: true,
        ..Fake::default()
    };
    install::execute(&f.root, &f.paths, &options, &mut supported).unwrap();
    assert_eq!(supported.commands[0].last().unwrap(), "check");
    assert_eq!(supported.commands[1], ["sudo", "-v"]);
    assert_eq!(supported.commands[2].first().unwrap(), "sudo");
    assert_eq!(supported.commands[2].last().unwrap(), "check");
    assert!(
        supported
            .commands
            .iter()
            .any(|c| c.first().is_some_and(|s| s == "sudo")
                && c.iter().any(|s| s.ends_with("/apparmor-setup"))
                && c.last().is_some_and(|s| s == "install"))
    );

    let mut active = Fake::default();
    install::execute(&f.root, &f.paths, &options, &mut active).unwrap();
    assert!(!active.named("apparmor-setup"));
    assert!(active.named("plymouth-setup"));
}

#[test]
fn everything_alias_preserves_personal_compatibility_and_standard_keeps_extras_out_of_minimal() {
    let f = Fixture::new();
    assert!(f.options(&["--everything"]).personal);
    let mut standard = Fake {
        installed: true,
        variant: true,
        ..Default::default()
    };
    install::execute(
        &f.root,
        &f.paths,
        &f.options(&["--standard"]),
        &mut standard,
    )
    .unwrap();
    assert!(standard.named("brave-config"));
    assert!(standard.named("browser-policy-setup"));
    assert!(!standard.named("install-app-mods"));
    let mut minimal = Fake::default();
    install::execute(&f.root, &f.paths, &f.options(&["--minimal"]), &mut minimal).unwrap();
    assert!(!minimal.named("brave-config"));
    assert!(!minimal.named("browser-policy-setup"));
    assert!(!minimal.named("install-app-mods"));
}

#[test]
fn missing_no_package_dependencies_stop_before_any_installer_effects() {
    let f = Fixture::new();
    let mut r = Fake::default();
    let error =
        install::execute(&f.root, &f.paths, &f.options(&["--no-packages"]), &mut r).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Missing selected-profile packages")
    );
    assert!(r.commands.is_empty());
    assert!(!f.paths.home.exists());
}

#[test]
fn performance_policy_flags_are_validated_without_side_effects() {
    let f = Fixture::new();
    assert!(Options::parse(&f.root, &["--performance-profile".into(), "tops".into()]).is_err());
    let selected =
        Options::parse(&f.root, &["--performance-profile".into(), "lucky38".into()]).unwrap();
    assert_eq!(selected.performance_profile.as_deref(), Some("lucky38"));
    assert!(
        Options::parse(&f.root, &[])
            .unwrap()
            .performance_profile
            .is_none()
    );
}

#[test]
fn automatic_performance_selection_is_read_only_when_checking_and_opt_out_wins() {
    let f = Fixture::new();
    for flag in ["--check", "--dry-run"] {
        let mut r = Fake {
            installed: true,
            lucky38: true,
            ..Fake::default()
        };
        let o = f.options(&["--core", "--no-greeter", flag]);
        install::execute(&f.root, &f.paths, &o, &mut r).unwrap();
        assert!(
            !r.named("performance-profile"),
            "{flag} must not activate policy"
        );
        assert!(!f.paths.state.join("performance-profile").exists());
    }
    let mut r = Fake {
        installed: true,
        lucky38: true,
        ..Fake::default()
    };
    let o = f.options(&["--core", "--no-greeter", "--no-packages"]);
    install::execute(&f.root, &f.paths, &o, &mut r).unwrap();
    assert!(
        r.commands
            .iter()
            .any(|c| c.ends_with(&["enable".into(), "lucky38".into()]))
    );
    fs::create_dir_all(&f.paths.state).unwrap();
    fs::write(f.paths.state.join("performance-profile"), "off\n").unwrap();
    let mut r = Fake {
        installed: true,
        lucky38: true,
        ..Fake::default()
    };
    install::execute(&f.root, &f.paths, &o, &mut r).unwrap();
    assert!(
        !r.commands
            .iter()
            .any(|c| c.ends_with(&["enable".into(), "lucky38".into()]))
    );
    assert!(r.commands.iter().any(|c| c.ends_with(&["disable".into()])));
}

#[test]
fn standard_resumes_after_niri_acquisition_failure_without_reinstalling_adopted_apps() {
    let f = Fixture::new();
    let options = f.options(&["--standard", "--no-greeter"]);
    let mut r = Fake {
        installed: true,
        failure: Some("niri-package".into()),
        ..Fake::default()
    };
    assert!(install::execute(&f.root, &f.paths, &options, &mut r).is_err());
    assert!(!r.named("deploy") && !r.named("doctor"));
    r.failure = None;
    r.commands.clear();
    install::execute(&f.root, &f.paths, &options, &mut r).unwrap();
    assert!(r.named("niri-package") && r.named("deploy") && r.named("doctor"));
    assert!(
        !r.commands
            .iter()
            .any(|c| c.first().is_some_and(|s| s == "pacman" || s == "paru")
                || c.get(1).is_some_and(|s| s == "pacman"))
    );
    assert_eq!(
        *r.validations.borrow(),
        ["browser", "chatgpt", "vesktop", "steam"]
    );
}

#[test]
fn plymouth_cleanup_is_shared_by_package_profiles_and_failure_cannot_report_success() {
    for profile in ["--minimal", "--standard", "--everything", "--personal"] {
        let f = Fixture::new();
        let mut r = Fake {
            installed: true,
            failure: Some("plymouth-setup".into()),
            ..Fake::default()
        };
        assert!(
            install::execute(
                &f.root,
                &f.paths,
                &f.options(&[profile, "--no-greeter"]),
                &mut r,
            )
            .is_err()
        );
        assert!(r.named("plymouth-setup"), "{profile}");
        assert!(!r.named("doctor"), "{profile}");
    }
}

#[test]
fn focused_preserves_plymouth_and_validates_the_focused_profile() {
    let f = Fixture::new();
    let mut r = Fake {
        installed: true,
        ..Fake::default()
    };
    install::execute(
        &f.root,
        &f.paths,
        &f.options(&["--focused", "--no-greeter"]),
        &mut r,
    )
    .unwrap();
    assert!(!r.named("plymouth-setup"));
    assert!(r.commands.iter().any(|command| {
        command[0].ends_with("/doctor") && command.iter().any(|arg| arg == "--focused")
    }));
}
