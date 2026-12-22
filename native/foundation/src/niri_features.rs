//! Managed fork features composed with native output and binding overrides.
use crate::{Result, config_layers, invalid, process, state};
use kdl::{KdlDocument, KdlNode};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    renderer: String,
    hdr: bool,
    hdr_mode: String,
    sdr_white_nits: f64,
    peak_luminance_nits: f64,
    tearing: String,
    vrr: bool,
    minimize_shortcut: String,
    minimized_strip: bool,
    #[serde(default)]
    outputs: BTreeMap<String, OutputOverride>,
}
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct OutputOverride {
    hdr: Option<bool>,
    hdr_mode: Option<String>,
    sdr_white_nits: Option<f64>,
    peak_luminance_nits: Option<f64>,
    tearing: Option<String>,
    vrr: Option<bool>,
}
impl Settings {
    fn validate(&self) -> Result<()> {
        if !matches!(self.renderer.as_str(), "auto" | "vulkan" | "gles") {
            return Err(invalid("niri.renderer must be auto, vulkan or gles"));
        }
        if !matches!(self.hdr_mode.as_str(), "on" | "auto")
            || self.outputs.values().any(|o| {
                o.hdr_mode
                    .as_deref()
                    .is_some_and(|m| !matches!(m, "on" | "auto"))
            })
        {
            return Err(invalid("niri.hdr_mode must be on or auto"));
        }
        validate_output(self.sdr_white_nits, self.peak_luminance_nits, &self.tearing)?;
        for (name, value) in &self.outputs {
            if name.is_empty() || name.len() > 256 || name.chars().any(char::is_control) {
                return Err(invalid("Invalid Niri output selector"));
            }
            validate_output(
                value.sdr_white_nits.unwrap_or(self.sdr_white_nits),
                value
                    .peak_luminance_nits
                    .unwrap_or(self.peak_luminance_nits),
                value.tearing.as_deref().unwrap_or(&self.tearing),
            )?;
        }
        if !self.minimize_shortcut.is_empty() {
            shortcut(&self.minimize_shortcut)?;
        }
        Ok(())
    }
    fn override_for(&self, name: &str) -> OutputOverride {
        self.outputs
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
            .unwrap_or_default()
    }
}
fn validate_output(white: f64, peak: f64, tearing: &str) -> Result<()> {
    if !(1.0..=10000.0).contains(&white)
        || !peak.is_finite()
        || !(0.0..=10000.0).contains(&peak)
        || (peak != 0.0 && peak < white)
    {
        return Err(invalid(
            "Niri luminance requires SDR white 1..10000 and peak 0 (EDID) or at least SDR white",
        ));
    }
    if !matches!(tearing, "always" | "fullscreen" | "off") {
        return Err(invalid("niri.tearing must be always, fullscreen or off"));
    }
    Ok(())
}
pub fn settings(root: &Path, profile: &str) -> Result<config_layers::Effective> {
    let value = config_layers::load(root, "niri", Some(profile))?;
    let parsed: Settings = serde_json::from_value(value.settings.clone())
        .map_err(|error| invalid(format!("Invalid Niri settings: {error}")))?;
    parsed.validate()?;
    Ok(value)
}
fn parse(source: &str) -> Result<KdlDocument> {
    source
        .parse()
        .map_err(|error| invalid(format!("Cannot inspect Niri KDL: {error}")))
}
fn argument(node: &KdlNode) -> Result<&str> {
    node.get(0)
        .and_then(|entry| entry.value().as_string())
        .ok_or_else(|| invalid("Niri include/output requires a string argument"))
}
fn bounded(path: &Path) -> Result<String> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid("Niri include must be a regular file"));
    }
    let mut value = String::new();
    file.take(262145).read_to_string(&mut value)?;
    if value.len() > 262144 {
        return Err(invalid("Niri include exceeds 256 KiB"));
    }
    Ok(value)
}
fn shortcut(value: &str) -> Result<String> {
    if value.len() > 128
        || value
            .chars()
            .any(|c| !(c.is_ascii_alphanumeric() || c == '+' || c == '_'))
    {
        return Err(invalid("Invalid Niri minimize shortcut"));
    }
    let mut parts: Vec<_> = value.split('+').map(str::to_ascii_lowercase).collect();
    let key = parts
        .pop()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid("Empty shortcut key"))?;
    for part in &mut parts {
        *part = match part.as_str() {
            "control" => "ctrl".into(),
            "mod4" => "super".into(),
            "ctrl" | "shift" | "alt" | "super" | "mod" | "mod5" => part.clone(),
            _ => return Err(invalid("Unknown shortcut modifier")),
        };
    }
    parts.sort();
    parts.dedup();
    parts.push(key);
    Ok(parts.join("+"))
}
#[derive(Default)]
struct Inventory {
    outputs: Vec<KdlNode>,
    shortcuts: BTreeSet<String>,
    minimized: bool,
    render_device: Option<PathBuf>,
    files: usize,
}
impl Inventory {
    fn document(
        &mut self,
        document: &KdlDocument,
        parent: &Path,
        stack: &mut Vec<PathBuf>,
    ) -> Result<()> {
        for node in document.nodes() {
            match node.name().value() {
                "include" => {
                    let name = argument(node)?;
                    let path = if let Some(tail) = name.strip_prefix("~/") {
                        state::home()?.join(tail)
                    } else {
                        parent.join(name)
                    };
                    let optional = node
                        .get("optional")
                        .and_then(|e| e.value().as_bool())
                        .unwrap_or(false);
                    if optional && !path.try_exists()? {
                        continue;
                    }
                    self.file(&path, stack)?;
                }
                "output" => {
                    argument(node)?;
                    self.outputs.push(node.clone());
                }
                "binds" => {
                    if let Some(children) = node.children() {
                        for binding in children.nodes() {
                            if let Ok(key) = shortcut(binding.name().value()) {
                                self.shortcuts.insert(key);
                            }
                        }
                    }
                }
                "minimized-windows" => self.minimized = true,
                "debug" => {
                    if let Some(children) = node.children()
                        && let Some(device) = children.get("render-drm-device")
                    {
                        self.render_device = Some(argument(device)?.into());
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
    fn file(&mut self, path: &Path, stack: &mut Vec<PathBuf>) -> Result<()> {
        if stack.len() >= 16 || self.files >= 128 {
            return Err(invalid("Niri include limit exceeded"));
        }
        let canonical = path.canonicalize()?;
        if stack.contains(&canonical) {
            return Err(invalid("Niri include cycle"));
        }
        self.files += 1;
        stack.push(canonical);
        let result = self.document(
            &parse(&bounded(path)?)?,
            path.parent().unwrap_or(Path::new(".")),
            stack,
        );
        stack.pop();
        result
    }
    fn load(root: &Path, profile: &str) -> Result<Self> {
        let mut inventory = Self::default();
        inventory.file(&root.join("compositor/niri/config.kdl"), &mut Vec::new())?;
        for name in [
            "transparency-bindings.kdl",
            "local_ai-bindings.kdl",
            "monitor-bindings.kdl",
        ] {
            let path = root.join("compositor/niri").join(name);
            if path.try_exists()? {
                inventory.file(&path, &mut Vec::new())?;
            }
        }
        if root.join("config/recording.toml").try_exists()? {
            inventory.document(
                &parse(&crate::recording::bindings(root)?)?,
                root,
                &mut Vec::new(),
            )?;
        }
        let path = root.join("profiles").join(profile).join("niri.kdl");
        if path.try_exists()? {
            inventory.file(&path, &mut Vec::new())?;
        }
        Ok(inventory)
    }
}
fn connectors(sysfs: &Path) -> Result<Vec<String>> {
    let mut names = BTreeSet::new();
    for entry in fs::read_dir(sysfs)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("card") {
            continue;
        }
        let Some((_, connector)) = name.split_once('-') else {
            continue;
        };
        if fs::read_to_string(entry.path().join("status")).is_ok_and(|s| s.trim() == "connected") {
            names.insert(connector.to_owned());
        }
    }
    Ok(names.into_iter().collect())
}
fn marker(names: &[String]) -> Result<String> {
    Ok(format!(
        "// DF connected outputs: {}",
        serde_json::to_string(names)?
    ))
}
fn primary_gpu(sysfs: &Path, render_device: Option<&Path>) -> Option<(u32, u32)> {
    let read = |path: &Path| -> Option<(u32, u32)> {
        let number = |name| {
            fs::read_to_string(path.join(name))
                .ok()
                .and_then(|v| u32::from_str_radix(v.trim().trim_start_matches("0x"), 16).ok())
        };
        Some((number("vendor")?, number("device")?))
    };
    if let Some(device) = render_device {
        return read(&sysfs.join(device.file_name()?).join("device"));
    }
    let mut cards: Vec<_> = fs::read_dir(sysfs)
        .ok()?
        .filter_map(|entry| entry.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().is_some_and(|s| {
                s.to_string_lossy()
                    .strip_prefix("card")
                    .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
            })
        })
        .collect();
    cards.sort();
    let card = cards
        .iter()
        .find(|p| fs::read_to_string(p.join("device/boot_vga")).is_ok_and(|s| s.trim() == "1"))
        .or_else(|| {
            if cards.len() == 1 {
                cards.first()
            } else {
                None
            }
        })?;
    read(&card.join("device"))
}
fn compatible_vulkan(summary: &str, primary: (u32, u32)) -> bool {
    summary.split("\nGPU").any(|block| {
        let fields: BTreeMap<_, _> = block
            .lines()
            .filter_map(|line| line.trim().split_once('='))
            .map(|(key, value)| (key.trim(), value.trim()))
            .collect();
        let number = |name| {
            fields
                .get(name)
                .and_then(|v| u32::from_str_radix(v.trim_start_matches("0x"), 16).ok())
        };
        let physical = fields.get("deviceType").is_some_and(|v| {
            matches!(
                *v,
                "PHYSICAL_DEVICE_TYPE_DISCRETE_GPU" | "PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU"
            )
        });
        physical
            && number("vendorID").zip(number("deviceID")) == Some(primary)
            && fields.get("apiVersion").is_some_and(|v| {
                v.split('.')
                    .take(2)
                    .filter_map(|x| x.parse::<u32>().ok())
                    .collect::<Vec<_>>()
                    .as_slice()
                    >= [1, 3].as_slice()
            })
    })
}
fn vulkan_available(inventory: &Inventory) -> bool {
    let Some(primary) = primary_gpu(
        Path::new("/sys/class/drm"),
        inventory.render_device.as_deref(),
    ) else {
        return false;
    };
    process::checked(
        &["vulkaninfo".into(), "--summary".into()],
        None,
        Duration::from_secs(5),
        true,
    )
    .is_ok_and(|output| compatible_vulkan(&String::from_utf8_lossy(&output.stdout), primary))
}
fn supported() -> bool {
    let snippet = b"debug { vulkan-renderer; }\noutput \"DF-probe\" { hdr mode=\"on\" { reference-luminance 203; }; allow-tearing \"always\"; variable-refresh-rate; }\nminimized-windows { on; }\nbinds { \"Ctrl+Shift+F\" { minimize-window; }; }\n";
    process::checked(
        &[
            "niri".into(),
            "validate".into(),
            "-c".into(),
            "/dev/stdin".into(),
        ],
        Some(snippet.to_vec()),
        Duration::from_secs(2),
        true,
    )
    .is_ok()
}
fn add_default(children: &mut KdlDocument, name: &str, source: &str) -> Result<()> {
    if children.get(name).is_none() {
        children
            .nodes_mut()
            .extend(parse(source)?.nodes().iter().cloned());
    }
    Ok(())
}
fn compose(
    settings: &Settings,
    inventory: &Inventory,
    names: &[String],
    vulkan: bool,
) -> Result<String> {
    settings.validate()?;
    let mut text = marker(names)? + "\n";
    if settings.renderer == "vulkan" || (settings.renderer == "auto" && vulkan) {
        text.push_str("debug { vulkan-renderer; }\n");
    }
    let mut nodes = inventory.outputs.clone();
    for name in names {
        let mut output = KdlNode::new("output");
        output.push(name.as_str());
        nodes.push(output);
    }
    for mut node in nodes {
        let values = settings.override_for(argument(&node)?);
        let children = node.children_mut().get_or_insert_with(KdlDocument::new);
        if values.hdr.unwrap_or(settings.hdr) {
            let peak = values
                .peak_luminance_nits
                .unwrap_or(settings.peak_luminance_nits);
            let mut hdr = format!(
                "hdr mode=\"{}\" {{ reference-luminance {};",
                values.hdr_mode.as_deref().unwrap_or(&settings.hdr_mode),
                values.sdr_white_nits.unwrap_or(settings.sdr_white_nits)
            );
            if peak != 0.0 {
                hdr.push_str(&format!(" peak-luminance {peak};"));
            }
            hdr.push_str(" }\n");
            add_default(children, "hdr", &hdr)?;
        }
        if values.vrr.unwrap_or(settings.vrr) {
            add_default(children, "variable-refresh-rate", "variable-refresh-rate\n")?;
        }
        let tearing = values.tearing.as_deref().unwrap_or(&settings.tearing);
        {
            let tearing = if tearing == "off" { "never" } else { tearing };
            add_default(
                children,
                "allow-tearing",
                &format!("allow-tearing \"{tearing}\"\n"),
            )?;
        }
        node.fmt();
        text.push_str(&node.to_string());
        text.push('\n');
    }
    if !inventory.minimized {
        text.push_str(if settings.minimized_strip {
            "minimized-windows { on; }\n"
        } else {
            "minimized-windows { off; }\n"
        });
    }
    if !settings.minimize_shortcut.is_empty()
        && !inventory
            .shortcuts
            .contains(&shortcut(&settings.minimize_shortcut)?)
    {
        text.push_str(&format!(
            "binds {{ {} repeat=false {{ minimize-window; }}; }}\n",
            serde_json::to_string(&settings.minimize_shortcut)?
        ));
    }
    Ok(text)
}
fn unsupported_vrr() -> BTreeSet<String> {
    if std::env::var_os("NIRI_SOCKET").is_none() {
        return BTreeSet::new();
    }
    let output = process::checked(
        &[
            "niri".into(),
            "msg".into(),
            "--json".into(),
            "outputs".into(),
        ],
        None,
        Duration::from_secs(2),
        true,
    );
    output
        .ok()
        .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(name, output)| {
            (output
                .get("vrr_supported")
                .and_then(serde_json::Value::as_bool)
                == Some(false))
            .then_some(name)
        })
        .collect()
}
pub fn render(root: &Path, profile: &str) -> Result<String> {
    let effective = settings(root, profile)?;
    if !supported() {
        return Ok(String::new());
    }
    let mut settings: Settings = serde_json::from_value(effective.settings)?;
    // During startup the compositor performs its own DRM negotiation. During
    // reload, avoid requesting VRR on connectors it explicitly reports unsupported.
    for name in unsupported_vrr() {
        let key = settings
            .outputs
            .keys()
            .find(|key| key.eq_ignore_ascii_case(&name))
            .cloned()
            .unwrap_or(name);
        settings.outputs.entry(key).or_default().vrr = Some(false);
    }
    let inventory = Inventory::load(root, profile)?;
    let vulkan = settings.renderer == "auto" && vulkan_available(&inventory);
    compose(
        &settings,
        &inventory,
        &connectors(Path::new("/sys/class/drm"))?,
        vulkan,
    )
}
/// Merge singleton blocks when composing settings into one Niri file.
pub fn combine(features: &str, base: &str) -> Result<String> {
    if features.is_empty() {
        return Ok(base.to_owned());
    }
    let mut extra = parse(features)?;
    let mut document = parse(base)?;
    for block in ["binds", "overview"] {
        let Some(position) = extra
            .nodes()
            .iter()
            .position(|node| node.name().value() == block)
        else {
            continue;
        };
        let node = extra.nodes_mut().remove(position);
        if let Some(target) = document.get_mut(block) {
            if let Some(children) = node.children() {
                let target = target.children_mut().get_or_insert_with(KdlDocument::new);
                let key = |node: &KdlNode| {
                    if block == "binds" {
                        shortcut(node.name().value()).ok()
                    } else {
                        Some(node.name().value().to_owned())
                    }
                };
                let occupied: BTreeSet<_> = target.nodes().iter().filter_map(key).collect();
                target.nodes_mut().extend(
                    children
                        .nodes()
                        .iter()
                        .filter(|node| key(node).is_some_and(|key| !occupied.contains(&key)))
                        .cloned(),
                );
            }
        } else {
            document.nodes_mut().push(node);
        }
    }
    Ok(extra.to_string() + &document.to_string())
}
pub fn refresh(root: &Path) -> Result<()> {
    if !supported() {
        return Ok(());
    }
    let theme = state::xdg("XDG_STATE_HOME", ".local/state")?.join("desktop-foundation/theme");
    let current = theme.join("current/niri.kdl");
    if !current.try_exists()? {
        return Ok(());
    }
    let expected = marker(&connectors(Path::new("/sys/class/drm"))?)?;
    let source = bounded(&current)?;
    if source.lines().any(|line| line == expected)
        && !live_overview_needs_refresh(&source)
        && source.contains("send-to-socket") == crate::shortcut_transport::supported()
    {
        return Ok(());
    }
    crate::theme_runtime::reconfigure(root)
}

const LIVE_OVERVIEW_MARKER: &str = "// DF live overview backdrop enabled";
const LIVE_OVERVIEW_OLED_MARKER: &str = "// DF live overview backdrop disabled for OLED";
const LIVE_OVERVIEW_RULE: &str =
    "layer-rule { match namespace=\"^mpvpaper$\"; overview-backdrop true; }\n";

// Keep the stock compositor recovery path free of DF-only layer properties.
// User layer rules follow this default and can override it.
pub fn with_desktop_reveal(source: String) -> String {
    const RULE: &str = "layer-rule { match namespace=\"^(wallpaper|mpvpaper)$\" layer=\"background\"; map-fade-ms 850; }\nlayer-rule { match namespace=\"^(wallpaper|mpvpaper)$\" layer=\"background\" at-startup=true; map-fade-ms 560; }\n";
    if supports_layer_rule(RULE) {
        format!("{RULE}{source}")
    } else {
        source
    }
}

fn live_overview_supported() -> bool {
    if std::env::var_os("NIRI_SOCKET").is_none()
        || !layer_slide_request(&serde_json::json!("OverviewBackdrop"))
            .is_ok_and(|reply| reply["Ok"]["OverviewBackdrop"]["surfaces"].is_u64())
    {
        return false;
    }
    supports_layer_rule(LIVE_OVERVIEW_RULE)
}

fn supports_layer_rule(rule: &str) -> bool {
    process::checked(
        &[
            "niri".into(),
            "validate".into(),
            "-c".into(),
            "/dev/stdin".into(),
        ],
        Some(rule.as_bytes().to_vec()),
        Duration::from_secs(2),
        true,
    )
    .is_ok()
}

/// Opt in the existing player only after both running and installed compositors support it.
/// Prepending leaves later explicit layer rules authoritative.
pub fn with_live_overview(source: &str, oled: bool) -> Result<String> {
    if oled {
        return Ok(format!("{LIVE_OVERVIEW_OLED_MARKER}\n{source}"));
    }
    if !live_overview_supported() {
        return Ok(source.to_owned());
    }
    Ok(format!(
        "{LIVE_OVERVIEW_MARKER}\n{LIVE_OVERVIEW_RULE}{source}"
    ))
}

fn live_overview_needs_refresh(source: &str) -> bool {
    if source.lines().any(|line| line == LIVE_OVERVIEW_OLED_MARKER) {
        return false;
    }
    source.lines().any(|line| line == LIVE_OVERVIEW_MARKER) != live_overview_supported()
}

/// Query the running compositor, never infer IPC support from an installed binary.
pub fn layer_slide_supported() -> Result<bool> {
    if std::env::var_os("NIRI_SOCKET").is_none() {
        return Ok(false);
    }
    let reply = layer_slide_request(&serde_json::json!("LayerShellSlides"))?;
    if reply.get("Err").and_then(serde_json::Value::as_str) == Some("error parsing request") {
        return Ok(false);
    }
    if reply
        .get("Ok")
        .and_then(|v| v.get("LayerShellSlides"))
        .is_some_and(serde_json::Value::is_array)
    {
        return Ok(true);
    }
    Err(invalid(
        "Niri returned an invalid layer slide capability reply",
    ))
}

pub fn set_layer_slide(pid: u32, progress: f64) -> Result<()> {
    if !progress.is_finite() || !(0.0..=1.0).contains(&progress) {
        return Err(invalid(
            "Sidebar progress must be finite and between zero and one",
        ));
    }
    let reply = layer_slide_request(&serde_json::json!({"LayerShellSlide": {
        "namespace":"desktop-foundation:monitor", "pid":pid, "progress":progress
    }}))?;
    if reply.get("Ok") == Some(&serde_json::json!("Handled")) {
        Ok(())
    } else {
        Err(invalid(format!(
            "Niri layer slide: {}",
            reply.get("Err").unwrap_or(&reply)
        )))
    }
}

pub(crate) fn layer_slide_request(request: &serde_json::Value) -> Result<serde_json::Value> {
    use std::{
        io::{BufRead, BufReader, Write},
        os::{fd::AsRawFd, unix::net::UnixStream},
    };
    let socket =
        std::env::var_os("NIRI_SOCKET").ok_or_else(|| invalid("Niri socket unavailable"))?;
    let mut stream = UnixStream::connect(socket)?;
    let mut credentials: libc::ucred = unsafe { std::mem::zeroed() };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    if unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut credentials as *mut libc::ucred).cast(),
            &mut length,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    if credentials.uid != unsafe { libc::geteuid() } {
        return Err(invalid("Niri socket has a different owner"));
    }
    stream.set_read_timeout(Some(Duration::from_millis(250)))?;
    stream.set_write_timeout(Some(Duration::from_millis(250)))?;
    writeln!(stream, "{request}")?;
    let mut reply = Vec::new();
    BufReader::new(stream)
        .take(65_537)
        .read_until(b'\n', &mut reply)?;
    if reply.len() > 65_536 || reply.last() != Some(&b'\n') {
        return Err(invalid(
            "Niri layer slide reply exceeded its bound or was incomplete",
        ));
    }
    Ok(serde_json::from_slice(&reply)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn defaults() -> Settings {
        toml::from_str(include_str!("../../../config/niri.toml")).unwrap()
    }
    #[test]
    fn bindings_are_merged_into_one_generated_block() {
        let output = combine(
            "binds { Ctrl+Shift+F { minimize-window; }; }\n",
            "binds { Super+Q { close-window; }; }\n",
        )
        .unwrap();
        let document = parse(&output).unwrap();
        assert_eq!(
            document
                .nodes()
                .iter()
                .filter(|n| n.name().value() == "binds")
                .count(),
            1
        );
        assert_eq!(
            document
                .get("binds")
                .unwrap()
                .children()
                .unwrap()
                .nodes()
                .len(),
            2
        );
    }
    #[test]
    fn generated_shortcut_conflicts_preserve_the_existing_action() {
        let output = combine(
            "binds { Ctrl+Shift+F { minimize-window; }; }\n",
            "binds { Shift+Control+F { close-window; }; }\n",
        )
        .unwrap();
        assert!(!output.contains("minimize-window"));
        assert!(output.contains("close-window"));
    }
    #[test]
    fn revised_defaults_and_native_overrides() {
        let settings = defaults();
        assert!(!settings.hdr);
        assert_eq!(settings.renderer, "gles");
        assert_eq!(settings.tearing, "off");
        assert!(!settings.vrr);
        let mut inventory = Inventory::default();
        inventory.document(&parse("output \"DP-1\" { mode \"2560x1440@279.961\"; allow-tearing \"never\"; hdr mode=\"auto\"; }\nbinds { Shift+Control+F { spawn \"custom\"; }; }\n").unwrap(), Path::new("/"), &mut Vec::new()).unwrap();
        let rendered = compose(&settings, &inventory, &["DP-2".into()], true).unwrap();
        assert!(!rendered.contains("vulkan-renderer"));
        assert!(rendered.contains("279.961"));
        assert!(rendered.contains("allow-tearing \"never\""));
        assert_eq!(rendered.matches("allow-tearing \"never\"").count(), 2);
        assert!(!rendered.contains("variable-refresh-rate"));
        assert!(!rendered.contains("minimize-window"));
        assert!(!rendered.contains("mode=\"on\""));
        assert!(rendered.contains("minimized-windows { on; }"));
    }
    #[test]
    fn explicit_display_features_remain_available() {
        let mut settings = defaults();
        settings.renderer = "auto".into();
        settings.tearing = "fullscreen".into();
        settings.vrr = true;
        let rendered = compose(&settings, &Inventory::default(), &["DP-1".into()], true).unwrap();
        assert!(rendered.contains("vulkan-renderer"));
        assert!(rendered.contains("allow-tearing \"fullscreen\""));
        assert!(rendered.contains("variable-refresh-rate"));
    }
    #[test]
    fn unsupported_vulkan_uses_gles_and_hdr_is_opt_in() {
        let mut settings = defaults();
        let rendered = compose(&settings, &Inventory::default(), &["DP-1".into()], false).unwrap();
        assert!(!rendered.contains("vulkan-renderer"));
        settings.hdr = true;
        let rendered = compose(&settings, &Inventory::default(), &["DP-1".into()], false).unwrap();
        assert!(rendered.contains("reference-luminance 203"));
        assert!(!rendered.contains("peak-luminance"));
        settings.tearing = "invalid".into();
        assert!(settings.validate().is_err());
    }
    #[test]
    fn vulkan_must_match_primary_physical_gpu() {
        let summary = "GPU0:\n vendorID = 0x10de\n deviceID = 0x2504\n deviceType = PHYSICAL_DEVICE_TYPE_DISCRETE_GPU\n apiVersion = 1.3.0\n";
        assert!(compatible_vulkan(summary, (0x10de, 0x2504)));
        assert!(!compatible_vulkan(summary, (0x1002, 0x1234)));
        assert!(!compatible_vulkan(
            &summary.replace("DISCRETE_GPU", "CPU"),
            (0x10de, 0x2504)
        ));
    }
}
