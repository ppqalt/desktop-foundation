//! Pure installation policy: choose work before any mutation or privileged command.
use crate::{
    CommandSpec, Mode, Request,
    inspect::{FileManager, HostFacts},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Step {
    pub id: String,
    pub label: String,
    pub module: String,
    pub commands: Vec<CommandSpec>,
    pub approval: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Plan {
    pub schema_version: u32,
    pub profile: String,
    pub file_manager: FileManager,
    pub keyring: String,
    pub packages: Vec<String>,
    pub aur_packages: Vec<String>,
    pub adopted_packages: Vec<String>,
    pub modules: Vec<String>,
    pub skipped_modules: BTreeMap<String, String>,
    pub steps: Vec<Step>,
    pub required_approvals: BTreeSet<String>,
    pub conflicts: Vec<String>,
    pub warnings: Vec<String>,
    pub valid: bool,
}
fn manifest(source: &Path, name: &str) -> Result<BTreeSet<String>, String> {
    let path = source.join(format!("packages/{name}.txt"));
    let text =
        fs::read_to_string(&path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let mut result = BTreeSet::new();
    for line in text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
    {
        if !line
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"@._+-".contains(&c))
        {
            return Err(format!("Invalid package in {}", path.display()));
        }
        result.insert(line.to_owned());
    }
    Ok(result)
}
fn object(source: &Path, name: &str) -> Result<BTreeMap<String, Value>, String> {
    let path = source.join(name);
    serde_json::from_slice(
        &fs::read(&path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?,
    )
    .map_err(|e| format!("Invalid {}: {e}", path.display()))
}
fn configured_package(data: &BTreeMap<String, Value>, role: &str) -> Result<String, String> {
    let entry = data
        .get(role)
        .ok_or_else(|| format!("Missing configured application: {role}"))?;
    for field in ["package", "executable", "desktop"] {
        let value = entry
            .get(field)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("Invalid {role}.{field}"))?;
        if value.contains('/') || value.chars().any(char::is_whitespace) {
            return Err(format!("Unsafe {role}.{field}"));
        }
    }
    let package = entry["package"]
        .as_str()
        .ok_or_else(|| format!("Invalid {role} package"))?;
    if !package
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || b"@._+-".contains(&c))
    {
        return Err(format!("Invalid package for {role}"));
    }
    Ok(package.into())
}
fn script(source: &Path, name: &str, args: &[&str]) -> CommandSpec {
    CommandSpec::new(
        source.join("scripts").join(name).to_string_lossy(),
        args.iter().copied(),
    )
    .at(source)
}
fn add_step(
    plan: &mut Plan,
    id: &str,
    label: &str,
    module: &str,
    commands: Vec<CommandSpec>,
    approval: Option<&str>,
) {
    if let Some(approval) = approval {
        plan.required_approvals.insert(approval.into());
    }
    plan.steps.push(Step {
        id: id.into(),
        label: label.into(),
        module: module.into(),
        commands,
        approval: approval.map(str::to_owned),
    });
}
fn enabled_modifications(
    source: &Path,
    facts: &HostFacts,
) -> Result<BTreeMap<String, bool>, String> {
    let mut enabled = BTreeMap::new();
    for path in [
        source.join("config/app-mods.json"),
        facts.config_home.join("desktop-foundation/app-mods.json"),
    ] {
        if !path.exists() && path != source.join("config/app-mods.json") {
            continue;
        }
        let values: BTreeMap<String, Value> = serde_json::from_slice(
            &fs::read(&path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?,
        )
        .map_err(|e| format!("Invalid {}: {e}", path.display()))?;
        for (name, value) in values {
            if !["spicetify", "geode"].contains(&name.as_str())
                || value.as_object().is_none_or(|m| m.len() != 1)
            {
                return Err("Invalid application modification configuration".into());
            }
            enabled.insert(
                name,
                value
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .ok_or("Application modification enabled must be boolean")?,
            );
        }
    }
    Ok(enabled)
}
fn compose_ready(source: &Path, facts: &HostFacts) -> bool {
    let mut directory = None;
    for path in [
        source.join("config/local-ai.toml"),
        facts.config_home.join("desktop-foundation/local-ai.toml"),
    ] {
        if let Ok(text) = fs::read_to_string(path) {
            for line in text.lines() {
                if let Some((key, value)) = line.split_once('=')
                    && key.trim() == "compose_directory"
                {
                    let value = value.trim().trim_matches('"').trim_matches('\'');
                    directory = if let Some(relative) = value.strip_prefix("~/") {
                        Some(facts.home.join(relative))
                    } else if Path::new(value).is_absolute() {
                        Some(value.into())
                    } else {
                        None
                    };
                }
            }
        }
    }
    directory.is_some_and(|path| {
        [
            "compose.yaml",
            "compose.yml",
            "docker-compose.yaml",
            "docker-compose.yml",
        ]
        .into_iter()
        .any(|name| path.join(name).is_file())
    })
}

pub fn build_plan(source: &Path, facts: &HostFacts, request: &Request) -> Result<Plan, String> {
    if !source.is_absolute() {
        return Err("Source checkout must be an absolute path".into());
    }
    let profile = if request.profile == "auto" || request.profile == "default" {
        facts.installed_profile.as_deref().unwrap_or("default")
    } else {
        request.profile.as_str()
    };
    if profile.is_empty()
        || !profile
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
        || !source.join("profiles").join(profile).is_dir()
    {
        return Err("Unknown or unsafe hardware profile".into());
    }
    let module = request
        .module
        .as_deref()
        .map(|m| if m == "spotify" { "spicetify" } else { m });
    if module.is_some_and(|s| !["core", "paru", "spicetify", "geode", "odysseus"].contains(&s)) {
        return Err("Unknown installer module".into());
    }
    let desktop = module.is_none() || module == Some("core");
    let manager = facts.file_manager.clone().unwrap_or(FileManager {
        desktop: "org.gnome.Nautilus.desktop".into(),
        executable: "nautilus".into(),
        package: Some("nautilus".into()),
        adopted: false,
    });
    let mut plan = Plan {
        schema_version: 1,
        profile: profile.into(),
        file_manager: manager,
        keyring: if facts.keyring_owner.is_some() {
            "preserve".into()
        } else {
            "oo7".into()
        },
        packages: Vec::new(),
        aur_packages: Vec::new(),
        adopted_packages: Vec::new(),
        modules: Vec::new(),
        skipped_modules: BTreeMap::new(),
        steps: Vec::new(),
        required_approvals: BTreeSet::new(),
        conflicts: if desktop {
            facts.ownership_conflicts.clone()
        } else {
            Vec::new()
        },
        warnings: facts.warnings.clone(),
        valid: false,
    };
    if facts.uid == 0 {
        plan.conflicts.push("Run the installer as your normal login user; native and AUR builds must be unprivileged.".into());
    }
    if !facts.arch_family || !facts.executables.contains_key("pacman") {
        plan.conflicts.push("This installer currently supports detected Arch-family systems with pacman; no distribution is converted.".into());
    }
    if !facts.package_query_reliable {
        plan.conflicts
            .push("Reliable package dependency inspection is required before installation.".into());
    }
    if desktop && facts.defaults.contains_key("inode/directory") && facts.file_manager.is_none() {
        plan.conflicts.push("The existing file-manager default could not be validated as a supported desktop application; resolve it explicitly rather than replacing it.".into());
    }
    if facts.dm.enabled.len() > 1 || facts.dm.active.len() > 1 {
        plan.conflicts.push("Multiple display managers are enabled or active; resolve the conflicting services explicitly.".into());
    }
    if facts.gpus.len() > 1 {
        plan.warnings.push("Multiple GPUs detected; preserve current drivers and compositor selection. No global GPU environment override is installed.".into());
    }
    if facts
        .gpus
        .iter()
        .any(|g| g.vendor == "unknown" || g.driver.is_none())
    {
        plan.warnings.push("A GPU has an unknown vendor or no detected kernel driver; compositor validation remains required.".into());
    }
    if desktop && facts.gpus.iter().any(|g| g.driver.is_none()) {
        plan.conflicts.push("A detected GPU has no bound kernel driver. Repair the matching CachyOS driver/kernel stack and reboot before desktop activation; the installer will not guess a replacement driver or modify boot settings".into());
    }
    if facts.outputs.is_empty() {
        plan.warnings.push("No live output snapshot is available; automatic output configuration is used unless an explicit profile was selected.".into());
    }
    if facts.boot.bootloader.is_some() || facts.boot.initramfs.is_some() {
        plan.warnings.push("Existing bootloader, initramfs and GPU drivers are preserved; installation does not perform boot cleanup.".into());
    }
    let roles = object(source, "config/application-roles.json")?;
    let personal = object(source, "apps/personal.json")?;
    let mut wanted = BTreeSet::new();
    let mut aur_allowed: BTreeSet<String> = ["paru".into(), "mkinitcpio-firmware".into()]
        .into_iter()
        .collect();
    if desktop {
        plan.modules.extend(
            ["core", "personal-apps", "paru"]
                .into_iter()
                .map(str::to_owned),
        );
        wanted.extend(manifest(source, "core")?);
        wanted.extend(["mesa", "vulkan-icd-loader"].map(str::to_owned));
        for gpu in &facts.gpus {
            match gpu.vendor.as_str() {
                "intel" => {
                    wanted.insert("vulkan-intel".into());
                }
                "amd" => {
                    wanted.insert("vulkan-radeon".into());
                }
                _ => {}
            }
        }
        wanted.remove("nautilus");
        if let Some(package) = &plan.file_manager.package {
            wanted.insert(package.clone());
        }
        if plan.keyring == "preserve" {
            wanted.remove("oo7");
        }
        for role in ["browser", "terminal", "pdf", "image", "text"] {
            wanted.insert(configured_package(&roles, role)?);
        }
        for role in ["chatgpt", "vesktop"] {
            let configured = configured_package(&personal, role)?;
            wanted.insert(
                facts
                    .adopted_app_packages
                    .get(role)
                    .cloned()
                    .unwrap_or(configured),
            );
        }
        aur_allowed.insert(configured_package(&roles, "browser")?);
        aur_allowed.insert(configured_package(&personal, "vesktop")?);
        wanted.extend(["paru", "base-devel", "git"].into_iter().map(str::to_owned));
        if facts.boot.initramfs.as_deref() == Some("mkinitcpio") {
            wanted.extend(manifest(source, "firmware")?);
        }
    } else if module == Some("paru") {
        plan.modules.push("paru".into());
        wanted.extend(["paru", "base-devel", "git"].into_iter().map(str::to_owned));
    }
    let pinned_toolchain = facts
        .toolchains
        .iter()
        .any(|t| t == "1.98.1" || t.starts_with("1.98.1-"));
    let bootstrap_paru = wanted.contains("paru")
        && !facts.satisfied_packages.contains("paru")
        && !facts.installed_packages.contains("paru")
        && !facts.repository_packages.contains("paru");
    if bootstrap_paru && !pinned_toolchain {
        wanted.insert("rustup".into());
    }
    let all = request.mode == Mode::All
        || module.is_some_and(|s| ["spicetify", "geode", "odysseus"].contains(&s));
    let modifications = if all {
        enabled_modifications(source, facts)?
    } else {
        BTreeMap::new()
    };
    if all && !desktop {
        wanted.extend(
            ["rustup", "gcc", "pkgconf", "sqlite", "dbus", "glib2"]
                .into_iter()
                .map(str::to_owned),
        );
    }
    for name in ["spicetify", "geode", "odysseus"] {
        let selected = module == Some(name)
            || (module.is_none()
                && all
                && (name == "odysseus" || modifications.get(name).copied().unwrap_or(false)));
        if !selected {
            continue;
        }
        plan.modules.push(name.into());
        match name {
            "spicetify" => {
                if module == Some(name)
                    || facts
                        .optional_prerequisites
                        .get(name)
                        .copied()
                        .unwrap_or(false)
                {
                    wanted.extend(manifest(source, "personal")?);
                    plan.warnings.push("Spicetify uses checksum-pinned user-local Spotify and tools; accounts remain untouched and first login/application activation may remain pending.".into());
                } else {
                    plan.skipped_modules.insert(name.into(), "No existing Spotify installation was detected; Standard/All do not provision Spotify. Use the explicit spicetify module to review pinned provisioning.".into());
                }
            }
            "geode" => {
                if facts
                    .optional_prerequisites
                    .get(name)
                    .copied()
                    .unwrap_or(false)
                {
                    wanted.extend(
                        ["protontricks", "libarchive"]
                            .into_iter()
                            .map(str::to_owned),
                    );
                } else if module == Some(name) {
                    plan.conflicts.push("Geode requires existing Steam, Geometry Dash and an initialized Proton prefix; none are installed by this module.".into());
                } else {
                    plan.skipped_modules.insert(name.into(), "Existing Steam, Geometry Dash and an initialized Proton prefix were not detected; no game client or game is installed automatically.".into());
                }
            }
            "odysseus" => {
                if compose_ready(source, facts) && facts.executables.contains_key("docker") {
                } else if module == Some(name) {
                    plan.conflicts.push("Odysseus requires an existing configured Compose project and Docker. This module registers its launcher; it never provisions Ollama, containers or models".into());
                } else {
                    plan.skipped_modules.insert(name.into(), "An existing configured Compose project is required; containers and models are not downloaded or created by this installer.".into());
                }
            }
            _ => {}
        }
    }
    let install_greeter = desktop
        && request.greeter
        && ((facts.dm.selected.is_none()
            && facts.dm.enabled.is_empty()
            && facts.dm.active.is_empty())
            || facts.dm.selected.as_deref() == Some("greetd"));
    if install_greeter {
        wanted.extend(manifest(source, "greeter")?);
        plan.modules.push("greeter".into());
    }
    if desktop && request.greeter && !install_greeter {
        plan.warnings.push(
            "The existing display manager is preserved and will not be restarted or replaced."
                .into(),
        );
    }
    for package in &wanted {
        if facts.satisfied_packages.contains(package) || facts.installed_packages.contains(package)
        {
            plan.adopted_packages.push(package.clone());
        } else if request.no_packages {
            plan.conflicts
                .push(format!("Missing dependency with --no-packages: {package}"));
        } else if facts.repository_packages.contains(package) {
            plan.packages.push(package.clone());
        } else if aur_allowed.contains(package) {
            plan.aur_packages.push(package.clone());
        } else {
            plan.conflicts.push(format!("Required package unavailable in configured repositories: {package}; no repository is added automatically."));
        }
    }
    if desktop {
        for (data, name) in [
            (&roles, "browser"),
            (&personal, "chatgpt"),
            (&personal, "vesktop"),
        ] {
            let package = configured_package(data, name)?;
            let executable = data[name]["executable"].as_str().unwrap_or_default();
            if facts.executables.contains_key(executable)
                && !facts.satisfied_packages.contains(&package)
                && !facts.installed_packages.contains(&package)
                && !facts.adopted_app_packages.contains_key(name)
            {
                plan.conflicts.push(format!("An existing {name} executable is not provided by the configured package {package}; no unrelated application variant is replaced."));
            }
        }
    }
    if !plan.packages.is_empty() {
        let mut args: Vec<String> = ["pacman", "-Syu", "--needed"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        args.extend(plan.packages.clone());
        add_step(
            &mut plan,
            "packages",
            "Install missing configured-repository packages with a full system upgrade",
            "packages",
            vec![CommandSpec::new("sudo", args).interactive()],
            None,
        );
    }
    if !pinned_toolchain && (desktop || all || bootstrap_paru) {
        if request.no_packages {
            plan.conflicts.push("Missing Rust toolchain 1.98.1 with --no-packages; dependency provisioning is disabled".into());
        } else {
            add_step(
                &mut plan,
                "toolchain",
                "Install the pinned minimal native build toolchain in user storage",
                "core",
                vec![
                    CommandSpec::new(
                        "rustup",
                        ["toolchain", "install", "1.98.1", "--profile", "minimal"],
                    )
                    .interactive(),
                ],
                None,
            );
        }
    }
    let needs_paru = plan.aur_packages.iter().any(|p| p == "paru")
        || (!plan.aur_packages.is_empty()
            && !facts.executables.contains_key("paru")
            && !plan.packages.iter().any(|p| p == "paru"));
    if needs_paru {
        add_step(
            &mut plan,
            "aur-bootstrap",
            "Review and build paru as the login user",
            "paru",
            Vec::new(),
            Some("aur"),
        );
    }
    let aur: Vec<_> = plan
        .aur_packages
        .iter()
        .filter(|p| p.as_str() != "paru")
        .cloned()
        .collect();
    if !aur.is_empty() {
        let mut args: Vec<String> = ["-S", "--needed"].into_iter().map(str::to_owned).collect();
        args.extend(aur);
        add_step(
            &mut plan,
            "aur-packages",
            "Review configured AUR recipes before unprivileged builds",
            "packages",
            vec![CommandSpec::new("paru", args).at(source).interactive()],
            Some("aur"),
        );
    }
    if request.packages_only {
        plan.valid = plan.conflicts.is_empty();
        return Ok(plan);
    }
    if desktop || all {
        add_step(
            &mut plan,
            "build-backend",
            "Build shared native backend",
            "core",
            vec![script(source, "build-backend", &[]).interactive()],
            None,
        );
    }
    if desktop {
        add_step(
            &mut plan,
            "build-nothing",
            "Build native earbud controls",
            "core",
            vec![script(source, "build-nothing", &[]).interactive()],
            None,
        );
        add_step(
            &mut plan,
            "preflight",
            "Validate candidate compositor configuration before deployment",
            "core",
            vec![
                CommandSpec::new(
                    "python3",
                    [
                        source
                            .join("scripts/preflight.py")
                            .to_string_lossy()
                            .into_owned(),
                        "--profile".into(),
                        profile.into(),
                    ],
                )
                .at(source),
            ],
            None,
        );
        let keyring = plan.keyring.clone();
        add_step(
            &mut plan,
            "deploy",
            "Publish validated desktop configuration with owned backups",
            "core",
            vec![script(
                source,
                "deploy",
                &[
                    "--compositor",
                    "niri",
                    "--profile",
                    profile,
                    "--keyring",
                    &keyring,
                    "--no-auto-restore",
                ],
            )],
            None,
        );
        add_step(
            &mut plan,
            "preferences",
            "Apply wallpaper and desktop theme preferences",
            "core",
            vec![
                CommandSpec::new(
                    "python3",
                    [
                        source
                            .join("scripts/preferences.py")
                            .to_string_lossy()
                            .into_owned(),
                        "install".into(),
                        "--theme-only".into(),
                    ],
                )
                .at(source),
            ],
            None,
        );
        add_step(
            &mut plan,
            "applications",
            "Apply journaled application roles using the adopted file manager",
            "personal-apps",
            vec![script(source, "applications", &["apply", "--personal"])],
            None,
        );
        if facts
            .services
            .get("bluetooth")
            .is_none_or(|s| !s.enabled || !s.active)
        {
            add_step(
                &mut plan,
                "services",
                "Enable Bluetooth support without changing radio or audio routing",
                "core",
                vec![
                    CommandSpec::new(
                        "sudo",
                        ["systemctl", "enable", "--now", "bluetooth.service"],
                    )
                    .interactive(),
                ],
                None,
            );
        }
        if !facts.boot.apparmor_enabled {
            plan.warnings.push("AppArmor kernel activation is preserved for separate explicit boot configuration; the installer does not rewrite boot arguments.".into());
        }
        if install_greeter {
            add_step(
                &mut plan,
                "greeter",
                "Install the explicitly selected greeter without restarting the session",
                "greeter",
                vec![
                    CommandSpec::new(
                        "sudo",
                        [
                            source
                                .join("scripts/system-setup")
                                .to_string_lossy()
                                .into_owned(),
                            "install".into(),
                            "--keyring".into(),
                            keyring.clone(),
                        ],
                    )
                    .at(source)
                    .interactive(),
                ],
                Some("display-manager"),
            );
        }
    }
    for name in ["spicetify", "geode", "odysseus"] {
        if !plan.modules.iter().any(|m| m == name) || plan.skipped_modules.contains_key(name) {
            continue;
        }
        let commands = if name == "odysseus" {
            Vec::new()
        } else {
            vec![
                script(
                    source,
                    "install-app-mods",
                    &["install", name, "--skip-unavailable"],
                )
                .interactive(),
            ]
        };
        add_step(
            &mut plan,
            name,
            &format!("Configure requested {name} integration"),
            name,
            commands,
            None,
        );
        if name != "odysseus" {
            let args = if module.is_none() {
                vec!["check", name, "--skip-unavailable"]
            } else {
                vec!["check", name]
            };
            add_step(
                &mut plan,
                &format!("check-{name}"),
                &format!("Report {name} integration acceptance and pending work"),
                name,
                vec![script(source, "install-app-mods", &args)],
                None,
            );
        }
    }
    if desktop {
        let mut arguments = vec!["--installation", "--standard"];
        if !install_greeter && facts.dm.selected.as_deref() != Some("greetd") {
            arguments.push("--no-greeter");
        }
        add_step(
            &mut plan,
            "doctor",
            "Report the final installation health",
            "core",
            vec![script(source, "doctor", &arguments)],
            None,
        );
    }
    plan.conflicts.sort();
    plan.conflicts.dedup();
    plan.valid = plan.conflicts.is_empty();
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "foundation-installer-plan-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            for dir in ["packages", "config", "apps", "profiles/default"] {
                fs::create_dir_all(path.join(dir)).unwrap();
            }
            for (name, text) in [
                ("core", "niri\nnautilus\noo7\nkitty\n"),
                ("personal", "binutils\ngtk3\n"),
                ("greeter", "greetd\n"),
                ("firmware", "mkinitcpio-firmware\n"),
            ] {
                fs::write(path.join(format!("packages/{name}.txt")), text).unwrap();
            }
            let role = |package: &str, executable: &str, desktop: &str| serde_json::json!({"package":package,"executable":executable,"desktop":desktop});
            fs::write(path.join("config/application-roles.json"), serde_json::json!({"browser":role("brave", "brave", "brave.desktop"),"terminal":role("kitty","kitty","kitty.desktop"),"pdf":role("papers","papers","papers.desktop"),"image":role("loupe","loupe","loupe.desktop"),"text":role("editor","editor","editor.desktop")}).to_string()).unwrap();
            fs::write(path.join("apps/personal.json"), serde_json::json!({"chatgpt":role("chatgpt","chatgpt","chatgpt.desktop"),"vesktop":role("vesktop","vesktop","vesktop.desktop")}).to_string()).unwrap();
            fs::write(
                path.join("config/app-mods.json"),
                r#"{"spicetify":{"enabled":true},"geode":{"enabled":true}}"#,
            )
            .unwrap();
            Self(path)
        }
        fn facts(&self) -> HostFacts {
            HostFacts {
                uid: 1000,
                arch_family: true,
                package_query_reliable: true,
                home: self.0.join("home"),
                config_home: self.0.join("home/config"),
                executables: [("pacman".into(), "/usr/bin/pacman".into())]
                    .into_iter()
                    .collect(),
                repository_packages: [
                    "niri",
                    "mesa",
                    "vulkan-icd-loader",
                    "vulkan-intel",
                    "vulkan-radeon",
                    "nautilus",
                    "oo7",
                    "kitty",
                    "brave",
                    "papers",
                    "loupe",
                    "editor",
                    "chatgpt",
                    "vesktop",
                    "paru",
                    "base-devel",
                    "rustup",
                    "git",
                    "binutils",
                    "gtk3",
                    "steam",
                    "protontricks",
                    "libarchive",
                    "greetd",
                    "docker",
                    "docker-compose",
                    "curl",
                ]
                .into_iter()
                .map(str::to_owned)
                .collect(),
                ..HostFacts::default()
            }
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn standard_requires_personal_apps_but_excludes_optional_integrations() {
        let f = Fixture::new();
        let p = build_plan(&f.0, &f.facts(), &Request::default()).unwrap();
        assert!(p.valid, "{:?}", p.conflicts);
        for name in ["chatgpt", "vesktop", "paru"] {
            assert!(p.packages.contains(&name.into()));
        }
        for name in ["steam", "spotify", "protontricks", "docker"] {
            assert!(!p.packages.contains(&name.into()));
        }
        assert!(
            !p.steps
                .iter()
                .any(|s| ["spicetify", "geode", "odysseus"].contains(&s.id.as_str()))
        );
    }
    #[test]
    fn adopted_file_manager_keyring_and_display_manager_remain_selected() {
        let f = Fixture::new();
        let mut facts = f.facts();
        facts.file_manager = Some(FileManager {
            desktop: "org.kde.dolphin.desktop".into(),
            executable: "dolphin".into(),
            package: Some("dolphin".into()),
            adopted: true,
        });
        facts.installed_packages.insert("dolphin".into());
        facts.keyring_owner = Some("gnome-keyring-daemon".into());
        facts.dm.selected = Some("sddm".into());
        let request = Request {
            greeter: true,
            ..Request::default()
        };
        let p = build_plan(&f.0, &facts, &request).unwrap();
        assert!(p.valid);
        assert_eq!(p.file_manager.executable, "dolphin");
        assert_eq!(p.keyring, "preserve");
        assert!(!p.packages.contains(&"nautilus".into()));
        assert!(!p.packages.contains(&"oo7".into()));
        assert!(!p.steps.iter().any(|s| s.id == "greeter"));
        assert!(
            p.steps
                .iter()
                .flat_map(|s| &s.commands)
                .all(|c| !c.args.iter().any(|a| a == "restart"))
        );
    }
    #[test]
    fn repeat_adopts_all_packages_and_providers_without_reinstall() {
        let f = Fixture::new();
        let mut facts = f.facts();
        facts.satisfied_packages = facts.repository_packages.clone();
        let p = build_plan(&f.0, &facts, &Request::default()).unwrap();
        assert!(p.valid);
        assert!(p.packages.is_empty());
        assert!(p.aur_packages.is_empty());
        assert!(!p.steps.iter().any(|s| s.id == "packages"));
    }
    #[test]
    fn missing_dependencies_and_conflicts_block_no_packages_apply() {
        let f = Fixture::new();
        let mut facts = f.facts();
        facts.ownership_conflicts.push("foreign owner".into());
        let p = build_plan(
            &f.0,
            &facts,
            &Request {
                no_packages: true,
                ..Request::default()
            },
        )
        .unwrap();
        assert!(!p.valid);
        assert!(p.conflicts.iter().any(|c| c.contains("foreign owner")));
        assert!(p.conflicts.iter().any(|c| c.contains("Missing dependency")));
        assert!(p.packages.is_empty());
    }
    #[test]
    fn unsupported_distribution_root_and_uncertain_package_state_are_refused() {
        let f = Fixture::new();
        let mut facts = f.facts();
        facts.arch_family = false;
        facts.uid = 0;
        facts.package_query_reliable = false;
        let p = build_plan(&f.0, &facts, &Request::default()).unwrap();
        assert!(!p.valid);
        assert!(p.conflicts.len() >= 3);
    }
    #[test]
    fn aur_fallback_is_explicit_and_never_suppresses_recipe_review() {
        let f = Fixture::new();
        let mut facts = f.facts();
        facts.repository_packages.remove("brave");
        facts.repository_packages.remove("paru");
        let p = build_plan(&f.0, &facts, &Request::default()).unwrap();
        assert!(p.valid, "{:?}", p.conflicts);
        assert!(p.required_approvals.contains("aur"));
        assert!(p.steps.iter().any(|s| s.id == "aur-bootstrap"));
        assert!(
            p.steps
                .iter()
                .flat_map(|s| &s.commands)
                .all(|c| !c.args.iter().any(|a| a == "--noconfirm"))
        );
    }
    #[test]
    fn missing_mandatory_repository_app_has_no_automatic_aur_fallback() {
        let f = Fixture::new();
        let mut facts = f.facts();
        facts.repository_packages.remove("chatgpt");
        let p = build_plan(&f.0, &facts, &Request::default()).unwrap();
        assert!(!p.valid);
        assert!(!p.aur_packages.contains(&"chatgpt".into()));
    }
    #[test]
    fn all_adds_only_requested_integrations_and_reports_missing_compose() {
        let f = Fixture::new();
        let p = build_plan(
            &f.0,
            &f.facts(),
            &Request {
                mode: Mode::All,
                ..Request::default()
            },
        )
        .unwrap();
        assert!(p.valid);
        assert!(!p.packages.contains(&"steam".into()));
        assert!(!p.packages.contains(&"protontricks".into()));
        for name in ["spicetify", "geode", "odysseus"] {
            assert!(p.skipped_modules.contains_key(name));
            assert!(!p.steps.iter().any(|s| s.id == name));
        }
    }
    #[test]
    fn all_configures_existing_prerequisites_but_pending_addons_do_not_fail_standard() {
        let f = Fixture::new();
        let mut facts = f.facts();
        facts.optional_prerequisites = [("spicetify".into(), true), ("geode".into(), true)]
            .into_iter()
            .collect();
        facts
            .executables
            .insert("docker".into(), "/fixture/docker".into());
        let project = f.0.join("existing-project");
        fs::create_dir(&project).unwrap();
        fs::write(project.join("compose.yaml"), "services: {}\n").unwrap();
        fs::write(
            f.0.join("config/local-ai.toml"),
            format!("compose_directory = {:?}\n", project.to_str().unwrap()),
        )
        .unwrap();
        let plan = build_plan(
            &f.0,
            &facts,
            &Request {
                mode: Mode::All,
                ..Request::default()
            },
        )
        .unwrap();
        assert!(plan.valid, "{:?}", plan.conflicts);
        assert!(
            !plan
                .packages
                .iter()
                .any(|p| ["steam", "ollama", "docker", "docker-compose"].contains(&p.as_str()))
        );
        assert!(plan.skipped_modules.is_empty());
        for module in ["spicetify", "geode", "odysseus"] {
            assert!(plan.steps.iter().any(|s| s.id == module));
        }
        for id in ["check-spicetify", "check-geode"] {
            assert!(
                plan.steps.iter().find(|s| s.id == id).unwrap().commands[0]
                    .args
                    .contains(&"--skip-unavailable".into())
            );
        }
        assert!(
            plan.steps
                .iter()
                .find(|s| s.id == "odysseus")
                .unwrap()
                .commands
                .is_empty()
        );
    }
    #[test]
    fn module_paru_and_packages_only_have_no_desktop_side_effects() {
        let f = Fixture::new();
        let p = build_plan(
            &f.0,
            &f.facts(),
            &Request {
                module: Some("paru".into()),
                packages_only: true,
                ..Request::default()
            },
        )
        .unwrap();
        assert!(p.valid);
        assert_eq!(p.modules, vec!["paru"]);
        assert!(
            p.steps
                .iter()
                .all(|s| ["packages", "aur-bootstrap", "aur-packages"].contains(&s.id.as_str()))
        );
    }
    #[test]
    fn multi_gpu_outputs_and_boot_state_do_not_install_driver_or_boot_overrides() {
        let f = Fixture::new();
        let mut facts = f.facts();
        facts.gpus = vec![
            crate::inspect::GpuFacts {
                vendor: "intel".into(),
                driver: Some("i915".into()),
                ..Default::default()
            },
            crate::inspect::GpuFacts {
                vendor: "nvidia".into(),
                driver: Some("nvidia".into()),
                ..Default::default()
            },
        ];
        facts.boot.bootloader = Some("limine".into());
        facts.boot.initramfs = Some("dracut".into());
        let p = build_plan(&f.0, &facts, &Request::default()).unwrap();
        assert!(p.valid);
        assert!(
            !p.packages
                .iter()
                .any(|p| p.contains("nvidia") || p == "mkinitcpio-firmware")
        );
        assert!(!p.steps.iter().any(|s| s.id.contains("boot")));
        assert!(p.warnings.iter().any(|s| s.contains("Multiple GPUs")));
    }
    #[test]
    fn missing_driver_blocks_activation_and_amd_receives_only_userspace_icd() {
        let f = Fixture::new();
        let mut facts = f.facts();
        facts.gpus = vec![crate::inspect::GpuFacts {
            vendor: "nvidia".into(),
            ..Default::default()
        }];
        let p = build_plan(&f.0, &facts, &Request::default()).unwrap();
        assert!(!p.valid);
        assert!(p.conflicts.iter().any(|e| e.contains("kernel driver")));
        facts.gpus[0].vendor = "amd".into();
        facts.gpus[0].driver = Some("amdgpu".into());
        let p = build_plan(&f.0, &facts, &Request::default()).unwrap();
        assert!(p.valid);
        assert!(p.packages.contains(&"vulkan-radeon".into()));
        assert!(!p.packages.iter().any(|p| p.contains("nvidia")));
    }
    #[test]
    fn invalid_profiles_and_bad_source_config_fail_before_a_plan_exists() {
        let f = Fixture::new();
        assert!(
            build_plan(
                &f.0,
                &f.facts(),
                &Request {
                    profile: "../foreign".into(),
                    ..Request::default()
                }
            )
            .is_err()
        );
        fs::write(f.0.join("apps/personal.json"), "bad json").unwrap();
        assert!(build_plan(&f.0, &f.facts(), &Request::default()).is_err());
    }
}
