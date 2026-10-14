//! Read-only host discovery. Paths and command execution are injectable for fixtures.
use crate::{CommandSpec, Output, Runner};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CpuFacts {
    pub model: String,
    pub architecture: String,
    pub logical_processors: usize,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GpuFacts {
    pub pci_address: String,
    pub vendor: String,
    pub vendor_id: String,
    pub device_id: String,
    pub driver: Option<String>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputFacts {
    pub source: String,
    pub available_modes: Vec<String>,
    pub name: String,
    pub make: String,
    pub model: String,
    pub width: Option<u64>,
    pub height: Option<u64>,
    pub refresh_millihertz: Option<u64>,
    pub scale: Option<f64>,
    pub enabled: bool,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BootFacts {
    pub uefi: bool,
    pub bootloader: Option<String>,
    pub initramfs: Option<String>,
    pub apparmor_enabled: bool,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FilesystemFacts {
    pub mount: String,
    pub filesystem: String,
    pub source: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DisplayManager {
    pub selected: Option<String>,
    pub enabled: Vec<String>,
    pub active: Vec<String>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ServiceFacts {
    pub loaded: bool,
    pub active: bool,
    pub enabled: bool,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FileManager {
    pub desktop: String,
    pub executable: String,
    pub package: Option<String>,
    pub adopted: bool,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HostFacts {
    pub adopted_app_packages: BTreeMap<String, String>,
    pub home: PathBuf,
    pub config_home: PathBuf,
    pub data_home: PathBuf,
    pub state_home: PathBuf,
    pub uid: u32,
    pub os_id: String,
    pub os_name: String,
    pub arch_family: bool,
    pub cpu: CpuFacts,
    pub kernel: String,
    pub kernel_modules: BTreeSet<String>,
    pub gpus: Vec<GpuFacts>,
    pub outputs: Vec<OutputFacts>,
    pub boot: BootFacts,
    pub filesystems: Vec<FilesystemFacts>,
    pub dm: DisplayManager,
    pub services: BTreeMap<String, ServiceFacts>,
    pub keyring_owner: Option<String>,
    pub installed_profile: Option<String>,
    pub toolchains: BTreeSet<String>,
    pub optional_prerequisites: BTreeMap<String, bool>,
    pub defaults: BTreeMap<String, String>,
    pub file_manager: Option<FileManager>,
    pub installed_packages: BTreeSet<String>,
    pub satisfied_packages: BTreeSet<String>,
    pub package_providers: BTreeMap<String, String>,
    pub repository_packages: BTreeSet<String>,
    pub package_query_reliable: bool,
    pub executables: BTreeMap<String, PathBuf>,
    pub ownership_conflicts: Vec<String>,
    pub warnings: Vec<String>,
}
#[derive(Clone, Debug)]
pub struct ProbePaths {
    pub system: PathBuf,
    pub home: PathBuf,
    pub config: PathBuf,
    pub data: PathBuf,
    pub state: PathBuf,
    pub search: Vec<PathBuf>,
}
impl ProbePaths {
    fn system(&self, path: &str) -> PathBuf {
        self.system.join(path.trim_start_matches('/'))
    }
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}
fn property(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|line| {
        line.strip_prefix(&format!("{key}="))
            .map(|s| s.trim_matches('"').to_owned())
    })
}
fn probe(runner: &mut dyn Runner, program: &str, args: &[String]) -> Result<Output, String> {
    runner.run(&CommandSpec {
        program: program.into(),
        args: args.to_vec(),
        cwd: None,
        interactive: false,
    })
}
fn words(values: &[&str]) -> Vec<String> {
    values.iter().map(|s| (*s).into()).collect()
}
fn executable(paths: &ProbePaths, name: &str) -> Option<PathBuf> {
    paths
        .search
        .iter()
        .map(|p| p.join(name))
        .find(|p| fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0))
}

pub fn package_candidates(root: &Path) -> Result<BTreeSet<String>, String> {
    let mut packages = BTreeSet::new();
    for name in ["core", "personal", "greeter", "firmware"] {
        let path = root.join(format!("packages/{name}.txt"));
        let text = fs::read_to_string(&path)
            .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
        for line in text
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with('#'))
        {
            if !line
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"@._+-".contains(&c))
            {
                return Err(format!("Invalid package name in {}", path.display()));
            }
            packages.insert(line.to_owned());
        }
    }
    for name in ["config/application-roles.json", "apps/personal.json"] {
        let path = root.join(name);
        let data: Value = serde_json::from_str(
            &fs::read_to_string(&path)
                .map_err(|e| format!("Cannot read {}: {e}", path.display()))?,
        )
        .map_err(|e| format!("Invalid {}: {e}", path.display()))?;
        for entry in data
            .as_object()
            .ok_or_else(|| format!("Expected object in {}", path.display()))?
            .values()
        {
            if let Some(name) = entry.get("package").and_then(Value::as_str) {
                packages.insert(name.to_owned());
            }
        }
    }
    packages.extend(
        [
            "mesa",
            "vulkan-icd-loader",
            "vulkan-intel",
            "vulkan-radeon",
            "paru",
            "base-devel",
            "git",
            "steam",
            "spotify",
            "protontricks",
            "libarchive",
            "docker",
            "docker-compose",
        ]
        .into_iter()
        .map(str::to_owned),
    );
    Ok(packages)
}

fn package_names(text: &str) -> BTreeSet<String> {
    text.lines()
        .filter_map(|line| {
            let (name, _) = line.split_once(char::is_whitespace)?;
            (!name.is_empty()).then(|| name.to_owned())
        })
        .collect()
}
fn repository_names(text: &str) -> BTreeSet<String> {
    text.lines()
        .filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            (key.trim() == "Name").then(|| value.trim().to_owned())
        })
        .collect()
}
fn providers(text: &str) -> BTreeMap<String, String> {
    let mut result = BTreeMap::new();
    let mut package = String::new();
    for line in text.lines() {
        if let Some((key, value)) = line.split_once(':') {
            if key.trim() == "Name" {
                package = value.trim().into();
            }
            if key.trim() == "Provides" && !package.is_empty() {
                for provided in value.split_whitespace().filter(|s| *s != "None") {
                    let name = provided.split(['=', '<', '>']).next().unwrap_or_default();
                    if !name.is_empty() {
                        result.insert(name.into(), package.clone());
                    }
                }
            }
        }
    }
    result
}
fn inspect_packages(
    root: &Path,
    runner: &mut dyn Runner,
    facts: &mut HostFacts,
) -> Result<(), String> {
    if !facts.executables.contains_key("pacman") {
        return Ok(());
    }
    let candidates = package_candidates(root)?;
    let query = probe(runner, "pacman", &words(&["-Q"]))?;
    if !query.success {
        facts
            .warnings
            .push("Installed package query failed; package state is uncertain.".into());
        return Ok(());
    }
    facts.installed_packages = package_names(&query.stdout);
    let mut args = words(&["-T"]);
    args.extend(candidates.iter().cloned());
    let dependencies = probe(runner, "pacman", &args)?;
    if !matches!(dependencies.code, Some(0 | 127)) {
        facts.warnings.push("Dependency query failed; no installation should infer missing packages from this result.".into());
        return Ok(());
    }
    let missing: BTreeSet<_> = dependencies
        .stdout
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    facts.satisfied_packages = candidates.difference(&missing).cloned().collect();
    facts.package_query_reliable = true;
    if !missing.is_empty() {
        let mut args = words(&["-Si"]);
        args.extend(missing.iter().cloned());
        if let Ok(output) = probe(runner, "pacman", &args) {
            facts.repository_packages = repository_names(&output.stdout);
        }
    }
    let installed: Vec<_> = candidates
        .intersection(&facts.installed_packages)
        .cloned()
        .collect();
    if !installed.is_empty() {
        let mut args = words(&["-Qi"]);
        args.extend(installed);
        if let Ok(output) = probe(runner, "pacman", &args) {
            facts.package_providers = providers(&output.stdout);
        }
    }
    Ok(())
}

fn inspect_gpus(paths: &ProbePaths) -> Vec<GpuFacts> {
    let mut result = Vec::new();
    if let Ok(entries) = fs::read_dir(paths.system("/sys/bus/pci/devices")) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !read(&path.join("class")).trim().starts_with("0x03") {
                continue;
            }
            let vendor_id = read(&path.join("vendor")).trim().to_lowercase();
            let vendor = match vendor_id.as_str() {
                "0x8086" => "intel",
                "0x1002" => "amd",
                "0x10de" => "nvidia",
                _ => "unknown",
            };
            result.push(GpuFacts {
                pci_address: entry.file_name().to_string_lossy().into_owned(),
                vendor: vendor.into(),
                vendor_id,
                device_id: read(&path.join("device")).trim().into(),
                driver: fs::read_link(path.join("driver"))
                    .ok()
                    .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned())),
            });
        }
    }
    result.sort_by(|a, b| a.pci_address.cmp(&b.pci_address));
    result
}
fn parse_outputs(text: &str) -> Result<Vec<OutputFacts>, String> {
    let data: Value =
        serde_json::from_str(text).map_err(|e| format!("Cannot parse compositor outputs: {e}"))?;
    let object = data
        .as_object()
        .ok_or_else(|| "Compositor outputs must be an object".to_owned())?;
    let mut result = Vec::new();
    for (key, output) in object {
        let mode = output
            .get("current_mode")
            .and_then(Value::as_u64)
            .and_then(|i| output.get("modes")?.get(i as usize));
        result.push(OutputFacts {
            source: "niri-ipc".into(),
            available_modes: output
                .get("modes")
                .and_then(Value::as_array)
                .map(|m| {
                    m.iter()
                        .filter_map(|m| {
                            Some(format!(
                                "{}x{}@{}mHz",
                                m.get("width")?.as_u64()?,
                                m.get("height")?.as_u64()?,
                                m.get("refresh_rate")?.as_u64()?
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default(),
            name: output
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(key)
                .into(),
            make: output
                .get("make")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .into(),
            model: output
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .into(),
            width: mode.and_then(|m| m.get("width")).and_then(Value::as_u64),
            height: mode.and_then(|m| m.get("height")).and_then(Value::as_u64),
            refresh_millihertz: mode
                .and_then(|m| m.get("refresh_rate"))
                .and_then(Value::as_u64),
            scale: output
                .get("logical")
                .and_then(|l| l.get("scale"))
                .and_then(Value::as_f64),
            enabled: mode.is_some(),
        });
    }
    result.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(result)
}
fn drm_outputs(paths: &ProbePaths) -> Vec<OutputFacts> {
    let mut outputs = Vec::new();
    if let Ok(entries) = fs::read_dir(paths.system("/sys/class/drm")) {
        for entry in entries.flatten() {
            let path = entry.path();
            if read(&path.join("status")).trim() != "connected" {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let name = name
                .split_once('-')
                .map(|(_, connector)| connector)
                .unwrap_or(&name)
                .to_owned();
            outputs.push(OutputFacts {
                name,
                enabled: true,
                source: "drm-capabilities".into(),
                available_modes: read(&path.join("modes"))
                    .lines()
                    .map(str::to_owned)
                    .collect(),
                ..Default::default()
            });
        }
    }
    outputs.sort_by(|a, b| a.name.cmp(&b.name));
    outputs
}
fn inspect_dm(paths: &ProbePaths, runner: &mut dyn Runner, facts: &mut HostFacts) {
    facts.dm.selected = fs::read_link(paths.system("/etc/systemd/system/display-manager.service"))
        .ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()));
    if facts.executables.contains_key("systemctl") {
        for name in ["sddm", "greetd", "lightdm", "gdm", "lxdm", "ly"] {
            let unit = format!("{name}.service");
            if probe(runner, "systemctl", &words(&["is-enabled", &unit])).is_ok_and(|o| o.success) {
                facts.dm.enabled.push(name.into());
            }
            if probe(runner, "systemctl", &words(&["is-active", &unit])).is_ok_and(|o| o.success) {
                facts.dm.active.push(name.into());
            }
        }
    }
}
fn parse_services(text: &str) -> BTreeMap<String, ServiceFacts> {
    let mut result = BTreeMap::new();
    for section in text.split("\n\n") {
        if let Some(id) = property(section, "Id") {
            result.insert(
                id.trim_end_matches(".service").into(),
                ServiceFacts {
                    loaded: property(section, "LoadState").as_deref() == Some("loaded"),
                    active: property(section, "ActiveState").as_deref() == Some("active"),
                    enabled: matches!(
                        property(section, "UnitFileState").as_deref(),
                        Some("enabled" | "enabled-runtime" | "static")
                    ),
                },
            );
        }
    }
    result
}
fn inspect_services(runner: &mut dyn Runner, facts: &mut HostFacts) {
    if !facts.executables.contains_key("systemctl") {
        return;
    }
    for args in [
        words(&[
            "show",
            "bluetooth.service",
            "--property=Id,LoadState,ActiveState,UnitFileState",
        ]),
        words(&[
            "--user",
            "show",
            "pipewire.service",
            "pipewire-pulse.service",
            "wireplumber.service",
            "--property=Id,LoadState,ActiveState,UnitFileState",
        ]),
    ] {
        match probe(runner, "systemctl", &args) {
            Ok(output) if output.success => facts.services.extend(parse_services(&output.stdout)),
            _ => facts.warnings.push("Some Bluetooth/audio service state is unavailable; current audio routes are not changed.".into()),
        }
    }
}
fn desktop_path(paths: &ProbePaths, desktop: &str) -> Option<PathBuf> {
    if desktop.contains('/') || !desktop.ends_with(".desktop") {
        return None;
    }
    [
        paths.data.join("applications"),
        paths.system("/usr/local/share/applications"),
        paths.system("/usr/share/applications"),
    ]
    .into_iter()
    .map(|p| p.join(desktop))
    .find(|p| p.is_file())
}
fn inspect_personal_apps(
    source: &Path,
    paths: &ProbePaths,
    runner: &mut dyn Runner,
    facts: &mut HostFacts,
) -> Result<(), String> {
    let metadata: Value = serde_json::from_str(&read(&source.join("apps/personal.json")))
        .map_err(|e| e.to_string())?;
    for role in ["chatgpt", "vesktop"] {
        let entry = &metadata[role];
        let executable = entry["executable"]
            .as_str()
            .ok_or("Missing personal application executable")?;
        let desktop = entry["desktop"]
            .as_str()
            .ok_or("Missing personal application desktop entry")?;
        let (Some(binary), Some(path)) = (
            facts.executables.get(executable),
            desktop_path(paths, desktop),
        ) else {
            continue;
        };
        let text = read(&path);
        let mut group = false;
        let mut values = BTreeMap::new();
        let mut valid = true;
        let mut groups = 0;
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                group = line == "[Desktop Entry]";
                if group {
                    groups += 1;
                }
                continue;
            }
            if group && !line.is_empty() && !line.starts_with(['#', ';']) {
                if let Some((key, value)) = line.split_once('=') {
                    if values
                        .insert(key.to_lowercase(), value.to_string())
                        .is_some()
                    {
                        valid = false;
                    }
                } else {
                    valid = false;
                }
            }
        }
        let first = values.get("exec").and_then(|s| {
            if let Some(q) = s.strip_prefix('"') {
                q.split('"').next()
            } else {
                s.split_whitespace().next()
            }
        });
        if !valid
            || groups != 1
            || values.get("type").map(String::as_str) != Some("Application")
            || values.get("hidden").is_some_and(|s| s == "true")
            || first
                .and_then(|s| Path::new(s).file_name())
                .and_then(|s| s.to_str())
                != Some(executable)
        {
            continue;
        }
        let output = probe(
            runner,
            "pacman",
            &[
                "-Qqo".into(),
                binary.to_string_lossy().into_owned(),
                path.to_string_lossy().into_owned(),
            ],
        )?;
        let owners: Vec<_> = output
            .stdout
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if output.success
            && owners.len() == 2
            && owners[0] == owners[1]
            && facts.installed_packages.contains(owners[0])
        {
            facts
                .adopted_app_packages
                .insert(role.into(), owners[0].into());
        }
    }
    Ok(())
}
fn file_manager(desktop: &str) -> Option<FileManager> {
    let (executable, package) = match desktop {
        "org.gnome.Nautilus.desktop" | "nautilus.desktop" => ("nautilus", "nautilus"),
        "thunar.desktop" | "Thunar.desktop" => ("thunar", "thunar"),
        "org.kde.dolphin.desktop" => ("dolphin", "dolphin"),
        "nemo.desktop" => ("nemo", "nemo"),
        "pcmanfm.desktop" => ("pcmanfm", "pcmanfm"),
        "pcmanfm-qt.desktop" => ("pcmanfm-qt", "pcmanfm-qt"),
        _ => return None,
    };
    Some(FileManager {
        desktop: desktop.into(),
        executable: executable.into(),
        package: Some(package.into()),
        adopted: true,
    })
}
fn inspect_defaults(paths: &ProbePaths, runner: &mut dyn Runner, facts: &mut HostFacts) {
    if !facts.executables.contains_key("xdg-mime") {
        return;
    }
    for mime in [
        "inode/directory",
        "x-scheme-handler/http",
        "application/pdf",
        "image/png",
        "text/plain",
    ] {
        if let Ok(output) = probe(runner, "xdg-mime", &words(&["query", "default", mime]))
            && output.success
        {
            let desktop = output.stdout.trim();
            if !desktop.is_empty() {
                facts.defaults.insert(mime.into(), desktop.into());
            }
        }
    }
    if let Some(desktop) = facts.defaults.get("inode/directory")
        && let Some(manager) = file_manager(desktop)
        && let Some(path) = desktop_path(paths, desktop)
    {
        let text = read(&path);
        let command = property(&text, "Exec").and_then(|s| {
            let first = if let Some(quoted) = s.strip_prefix('"') {
                quoted.split('"').next()
            } else {
                s.split_whitespace().next()
            }?;
            Path::new(first)
                .file_name()
                .map(|p| p.to_string_lossy().into_owned())
        });
        if text.lines().any(|l| l == "Type=Application")
            && command.as_deref() == Some(manager.executable.as_str())
            && facts.executables.contains_key(&manager.executable)
        {
            facts.file_manager = Some(manager);
        }
    }
}
fn inspect_role_override(paths: &ProbePaths, facts: &mut HostFacts) {
    let path = paths
        .config
        .join("desktop-foundation/application-roles.json");
    if fs::symlink_metadata(&path).is_err() {
        return;
    }
    let result = (|| {
        if fs::symlink_metadata(&path)
            .map_err(|e| e.to_string())?
            .len()
            > 64 * 1024
        {
            return Err("Role override exceeds 64 KiB".into());
        }
        let value: Value = crate::journal::read_owned_json(&path)?;
        let object = value
            .as_object()
            .filter(|o| o.len() == 1 && o.contains_key("files"))
            .ok_or("Role override must only select files")?;
        let files = object["files"]
            .as_object()
            .filter(|o| {
                o.len() == 4
                    && ["package", "executable", "desktop", "mimes"]
                        .iter()
                        .all(|k| o.contains_key(*k))
            })
            .ok_or("Invalid files role fields")?;
        let field = |name: &str| {
            files[name]
                .as_str()
                .filter(|s| {
                    !s.is_empty()
                        && !s.contains('/')
                        && !s.chars().any(char::is_whitespace)
                        && !s.chars().any(char::is_control)
                })
                .ok_or_else(|| format!("Invalid files.{name}"))
        };
        let package = field("package")?;
        let name = field("executable")?;
        let desktop = field("desktop")?;
        if !desktop.ends_with(".desktop")
            || files["mimes"] != serde_json::json!(["inode/directory"])
        {
            return Err("Invalid file manager desktop/MIME mapping".into());
        }
        let binary =
            executable(paths, name).ok_or("Configured file manager executable is missing")?;
        let desktop_path = desktop_path(paths, desktop)
            .ok_or("Configured file manager desktop entry is missing")?;
        if !read(&desktop_path)
            .lines()
            .any(|line| line.trim() == "Type=Application")
        {
            return Err("Configured file manager is not an application".into());
        }
        facts.executables.insert(name.into(), binary);
        facts.file_manager = Some(FileManager {
            package: Some(package.into()),
            executable: name.into(),
            desktop: desktop.into(),
            adopted: true,
        });
        Ok::<_, String>(())
    })();
    if let Err(error) = result {
        facts
            .ownership_conflicts
            .push(format!("Preserve/review {}: {error}", path.display()));
    }
}
fn inspect_keyring(paths: &ProbePaths, runner: &mut dyn Runner, facts: &mut HostFacts) {
    if facts.executables.contains_key("busctl")
        && let Ok(output) = probe(
            runner,
            "busctl",
            &words(&["--user", "status", "org.freedesktop.secrets"]),
        )
        && output.success
    {
        facts.keyring_owner = output
            .stdout
            .lines()
            .find_map(|l| l.strip_prefix("Comm=").or_else(|| l.strip_prefix("Exe=")))
            .map(str::to_owned);
    }
    if facts.keyring_owner.is_none() {
        for path in [
            paths
                .data
                .join("dbus-1/services/org.freedesktop.secrets.service"),
            paths.system("/usr/local/share/dbus-1/services/org.freedesktop.secrets.service"),
            paths.system("/usr/share/dbus-1/services/org.freedesktop.secrets.service"),
        ] {
            if path.is_file()
                && let Some(command) = property(&read(&path), "Exec")
            {
                facts.keyring_owner = Some(command);
                break;
            }
        }
    }
    if facts.keyring_owner.is_none() {
        for name in ["gnome-keyring", "kwallet", "kwallet6"] {
            if facts.installed_packages.contains(name) {
                facts.keyring_owner = Some(format!("installed {name}"));
                break;
            }
        }
    }
    if facts.keyring_owner.is_none() {
        for name in [
            "oo7-daemon.service",
            "gnome-keyring-daemon.service",
            "gnome-keyring-daemon.socket",
        ] {
            if fs::read_link(paths.config.join("systemd/user").join(name))
                .is_ok_and(|p| p == Path::new("/dev/null"))
            {
                facts.keyring_owner = Some(format!("administrator mask: {name}"));
                break;
            }
        }
    }
}
fn inspect_ownership(root: &Path, paths: &ProbePaths, facts: &mut HostFacts) {
    let path = paths.state.join("desktop-foundation/manifest.json");
    let Ok(meta) = fs::symlink_metadata(&path) else {
        return;
    };
    if !meta.is_file() || meta.file_type().is_symlink() {
        facts
            .ownership_conflicts
            .push("Deployment journal must be a regular file, not a symlink.".into());
        return;
    }
    let Ok(saved) = serde_json::from_str::<Value>(&read(&path)) else {
        facts
            .ownership_conflicts
            .push("Deployment journal is malformed; preserve its recovery evidence.".into());
        return;
    };
    if saved.get("root").and_then(Value::as_str) != root.to_str() {
        facts
            .ownership_conflicts
            .push("A different checkout owns deployment; use the recorded owner (the bootstrap adopts it). No journal or configuration was changed.".into());
    }
    let Some(entries) = saved.get("entries").and_then(Value::as_array) else {
        facts
            .ownership_conflicts
            .push("Deployment journal has no valid entries list.".into());
        return;
    };
    for entry in entries {
        let (Some(path), Some(source)) = (
            entry.get("path").and_then(Value::as_str),
            entry.get("source").and_then(Value::as_str),
        ) else {
            facts
                .ownership_conflicts
                .push("Deployment journal contains an invalid path/source entry.".into());
            continue;
        };
        match fs::read_link(path) {
            Ok(target)
                if target == Path::new(source)
                    || entry
                        .get("pending_source")
                        .and_then(Value::as_str)
                        .is_some_and(|s| target == Path::new(s)) => {}
            _ => facts
                .ownership_conflicts
                .push(format!("Externally changed deployed path: {path}")),
        }
    }
}
fn inspect_role_ownership(
    root: &Path,
    paths: &ProbePaths,
    runner: &mut dyn Runner,
    facts: &mut HostFacts,
) {
    let journal = paths
        .state
        .join("desktop-foundation/application-roles.json");
    if fs::symlink_metadata(&journal).is_err() {
        return;
    }
    let backend = root.join("native/foundation/target/release/desktop-foundationctl");
    if !fs::metadata(&backend).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0) {
        facts.ownership_conflicts.push("An application-default journal exists but its native ownership validator is unavailable; preserve the journal and build the owning checkout backend before installation.".into());
        return;
    }
    match probe(runner, &backend.to_string_lossy(), &words(&["--root", &root.to_string_lossy(), "app-roles", "conflicts"])) {
        Ok(output) if output.success => match serde_json::from_str::<Vec<String>>(&output.stdout) {
            Ok(conflicts) => facts.ownership_conflicts.extend(conflicts),
            Err(_) => facts.ownership_conflicts.push("Application-default ownership inspection returned invalid data.".into()),
        },
        _ => facts.ownership_conflicts.push("Application-default ownership could not be validated; its journal and current defaults are preserved.".into()),
    }
}

pub fn inspect(root: &Path, runner: &mut dyn Runner) -> Result<HostFacts, String> {
    inspect_for(root, root, runner)
}
/// Resolve dependencies from staged source while inspecting the owning checkout.
pub fn inspect_for(
    root: &Path,
    source: &Path,
    runner: &mut dyn Runner,
) -> Result<HostFacts, String> {
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or("HOME is unavailable")?;
    let paths = ProbePaths {
        system: PathBuf::from("/"),
        config: env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config")),
        data: env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share")),
        state: env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/state")),
        home,
        search: env::split_paths(&env::var_os("PATH").unwrap_or_default()).collect(),
    };
    inspect_with_for(root, source, &paths, runner)
}
pub fn inspect_with(
    root: &Path,
    paths: &ProbePaths,
    runner: &mut dyn Runner,
) -> Result<HostFacts, String> {
    inspect_with_for(root, root, paths, runner)
}
pub fn inspect_with_for(
    root: &Path,
    source: &Path,
    paths: &ProbePaths,
    runner: &mut dyn Runner,
) -> Result<HostFacts, String> {
    for path in [
        &paths.system,
        &paths.home,
        &paths.config,
        &paths.data,
        &paths.state,
    ] {
        if !path.is_absolute() {
            return Err(format!(
                "Inspection root must be absolute: {}",
                path.display()
            ));
        }
    }
    let os = read(&paths.system("/etc/os-release"));
    let os_id = property(&os, "ID").unwrap_or_default();
    let like = property(&os, "ID_LIKE").unwrap_or_default();
    let cpu = read(&paths.system("/proc/cpuinfo"));
    let mut facts = HostFacts {
        home: paths.home.clone(),
        config_home: paths.config.clone(),
        data_home: paths.data.clone(),
        state_home: paths.state.clone(),
        uid: unsafe { libc::geteuid() },
        os_name: property(&os, "PRETTY_NAME").unwrap_or_default(),
        arch_family: os_id == "arch"
            || os_id == "cachyos"
            || like.split_whitespace().any(|s| s == "arch"),
        os_id,
        cpu: CpuFacts {
            architecture: env::consts::ARCH.into(),
            model: cpu
                .lines()
                .find_map(|l| {
                    l.strip_prefix("model name")
                        .and_then(|s| s.split_once(':').map(|(_, v)| v.trim().into()))
                })
                .unwrap_or_default(),
            logical_processors: cpu
                .lines()
                .filter(|l| l.starts_with("processor\t") || l.starts_with("processor "))
                .count(),
        },
        kernel: read(&paths.system("/proc/sys/kernel/osrelease"))
            .trim()
            .into(),
        gpus: inspect_gpus(paths),
        ..HostFacts::default()
    };
    for name in [
        "pacman",
        "sudo",
        "git",
        "paru",
        "cargo",
        "rustup",
        "niri",
        "quickshell",
        "kitty",
        "fish",
        "python3",
        "busctl",
        "systemctl",
        "gsettings",
        "xdg-mime",
        "spotify",
        "steam",
        "docker",
        "protontricks",
        "chatgpt",
        "vesktop",
        "brave-origin-nightly",
        "nautilus",
        "thunar",
        "dolphin",
        "nemo",
        "pcmanfm",
        "pcmanfm-qt",
    ] {
        if let Some(path) = executable(paths, name) {
            facts.executables.insert(name.into(), path);
        }
    }
    facts.kernel_modules = read(&paths.system("/proc/modules"))
        .lines()
        .filter_map(|l| l.split_whitespace().next().map(str::to_owned))
        .collect();
    facts.boot = BootFacts {
        uefi: paths.system("/sys/firmware/efi").is_dir(),
        bootloader: if paths.system("/boot/grub/grub.cfg").is_file() {
            Some("grub".into())
        } else if paths.system("/boot/limine.conf").is_file()
            || paths.system("/boot/limine/limine.conf").is_file()
        {
            Some("limine".into())
        } else if paths.system("/boot/loader/loader.conf").is_file() {
            Some("systemd-boot".into())
        } else {
            None
        },
        initramfs: if paths.system("/etc/mkinitcpio.conf").is_file() {
            Some("mkinitcpio".into())
        } else if paths.system("/etc/dracut.conf").is_file()
            || paths.system("/etc/dracut.conf.d").is_dir()
        {
            Some("dracut".into())
        } else {
            None
        },
        apparmor_enabled: read(&paths.system("/sys/module/apparmor/parameters/enabled")).trim()
            == "Y",
    };
    facts.filesystems = read(&paths.system("/proc/mounts"))
        .lines()
        .filter_map(|l| {
            let w: Vec<_> = l.split_whitespace().collect();
            (w.len() >= 3).then(|| FilesystemFacts {
                source: w[0].into(),
                mount: w[1].into(),
                filesystem: w[2].into(),
            })
        })
        .collect();
    if facts.executables.contains_key("niri") {
        match probe(runner, "niri", &words(&["msg", "--json", "outputs"])) {
            Ok(output) if output.success => match parse_outputs(&output.stdout) { Ok(outputs) => facts.outputs = outputs, Err(e) => facts.warnings.push(e) },
            _ => facts.warnings.push("No running Niri output snapshot; automatic output configuration remains available.".into()),
        }
    }
    if facts.outputs.is_empty() {
        facts.outputs = drm_outputs(paths);
        if !facts.outputs.is_empty() {
            facts.warnings.push("DRM connectors and supported modes were detected. Current desktop placement, refresh and scaling are unknown outside Niri; no guessed output override is installed".into());
        }
    }
    inspect_packages(source, runner, &mut facts)?;
    inspect_personal_apps(source, paths, runner, &mut facts)?;
    inspect_dm(paths, runner, &mut facts);
    inspect_services(runner, &mut facts);
    inspect_defaults(paths, runner, &mut facts);
    inspect_role_override(paths, &mut facts);
    inspect_keyring(paths, runner, &mut facts);
    inspect_ownership(root, paths, &mut facts);
    inspect_role_ownership(root, paths, runner, &mut facts);
    for path in [
        paths.state.join("desktop-foundation/theme/profile.json"),
        paths
            .state
            .join("desktop-foundation/theme/current/metadata.json"),
    ] {
        if path.is_file() {
            if let Ok(saved) = serde_json::from_str::<Value>(&read(&path)) {
                if let Some(profile) = saved.get("profile").and_then(Value::as_str) {
                    facts.installed_profile = Some(profile.into());
                    break;
                }
            } else {
                facts.ownership_conflicts.push(format!(
                    "Invalid installed profile metadata: {}",
                    path.display()
                ));
            }
        }
    }
    if facts.executables.contains_key("rustup")
        && let Ok(output) = probe(runner, "rustup", &words(&["toolchain", "list"]))
        && output.success
    {
        facts.toolchains = output
            .stdout
            .lines()
            .filter_map(|l| l.split_whitespace().next().map(str::to_owned))
            .collect();
    }
    let spotify = paths
        .data
        .join("desktop-foundation/apps/spotify/usr/share/spotify/spotify");
    facts.optional_prerequisites.insert(
        "spicetify".into(),
        spotify.is_file() || facts.executables.contains_key("spotify"),
    );
    let steam_roots = [
        paths.data.join("Steam/steamapps"),
        paths.home.join(".steam/steam/steamapps"),
    ];
    let geode = facts.executables.contains_key("steam")
        && steam_roots.iter().any(|p| {
            p.join("appmanifest_322170.acf").is_file() && p.join("compatdata/322170/pfx").is_dir()
        });
    facts.optional_prerequisites.insert("geode".into(), geode);
    Ok(facts)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn package_queries_keep_providers_and_partial_repository_results() {
        assert_eq!(package_names("niri 25.11\nlibfoo 1.2\n").len(), 2);
        assert_eq!(
            repository_names("Name : niri\nVersion : 25\n\nName : kitty\n").len(),
            2
        );
        assert_eq!(
            providers("Name : niri-blur\nProvides : niri=25.11 wayland-compositor\n")["niri"],
            "niri-blur"
        );
    }
    #[test]
    fn outputs_preserve_mixed_modes_scale_and_disabled_outputs() {
        let outputs = parse_outputs(r#"{"DP-1":{"name":"DP-1","current_mode":0,"modes":[{"width":3840,"height":2160,"refresh_rate":144000}],"logical":{"scale":1.5}},"eDP-1":{"current_mode":null,"modes":[]}}"#).unwrap();
        assert_eq!(outputs[0].width, Some(3840));
        assert_eq!(outputs[0].scale, Some(1.5));
        assert_eq!(outputs[0].refresh_millihertz, Some(144000));
        assert!(!outputs[1].enabled);
        assert!(parse_outputs("[]").is_err());
        assert!(parse_outputs("broken").is_err());
    }
    #[test]
    fn compatible_file_manager_adoption_is_explicit() {
        let manager = file_manager("org.kde.dolphin.desktop").unwrap();
        assert!(manager.adopted);
        assert_eq!(manager.executable, "dolphin");
        assert!(file_manager("foreign.desktop").is_none());
    }
}
