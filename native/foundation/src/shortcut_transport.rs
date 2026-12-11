//! Bounded, private datagram endpoints used by compositor shortcuts.
use crate::{Result, invalid, state};
use serde::Deserialize;
use std::{
    fs::{self, File},
    io,
    os::{
        fd::AsRawFd,
        unix::{
            fs::{FileTypeExt, MetadataExt, PermissionsExt},
            net::UnixDatagram,
        },
    },
    path::{Path, PathBuf},
    time::Duration,
};

pub const AUDIO: &str = "desktop-foundation-volume-keys.sock";
pub const UI: &str = "desktop-foundation-ui-keys.sock";
pub struct Receiver {
    socket: UnixDatagram,
    path: PathBuf,
    identity: (u64, u64),
    _owner: File,
}
impl Receiver {
    pub fn bind(name: &str) -> Result<Self> {
        let runtime = state::xdg("XDG_RUNTIME_DIR", ".runtime")?;
        let metadata = fs::metadata(&runtime)?;
        let uid = unsafe { libc::geteuid() };
        if !metadata.is_dir() || metadata.uid() != uid || metadata.mode() & 0o077 != 0 {
            return Err(invalid(
                "Shortcut transport requires a private runtime directory",
            ));
        }
        let path = runtime.join(name);
        let owner = state::lock(&path.with_extension("owner"), Duration::from_secs(1))?;
        if let Ok(metadata) = fs::symlink_metadata(&path) {
            if !metadata.file_type().is_socket() || metadata.uid() != uid {
                return Err(invalid("Shortcut socket path is not owned"));
            }
            let probe = UnixDatagram::unbound()?;
            probe.set_nonblocking(true)?;
            match probe.connect(&path) {
                Ok(()) => return Err(invalid("Shortcut endpoint is already active")),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                    ) => {}
                Err(error) => return Err(error.into()),
            }
            fs::remove_file(&path)?;
        }
        let socket = UnixDatagram::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        socket.set_nonblocking(true)?;
        let metadata = fs::metadata(&path)?;
        Ok(Self {
            socket,
            path,
            identity: (metadata.dev(), metadata.ino()),
            _owner: owner,
        })
    }
    pub fn fd(&self) -> i32 {
        self.socket.as_raw_fd()
    }
    pub fn receive(&self) -> Result<Option<Vec<u8>>> {
        let mut bytes = [0; 1025];
        match self.socket.recv(&mut bytes) {
            Ok(size) if size <= 1024 => Ok(Some(bytes[..size].to_vec())),
            Ok(_) => Ok(Some(Vec::new())),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
}
impl Drop for Receiver {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path).is_ok_and(|metadata| {
            metadata.file_type().is_socket() && (metadata.dev(), metadata.ino()) == self.identity
        }) {
            let _ = fs::remove_file(&self.path);
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiRequest {
    pub action: String,
}
pub fn ui_action(action: &str) -> bool {
    matches!(
        action,
        "toggleLauncher"
            | "toggleClipboard"
            | "toggleBluetooth"
            | "togglePower"
            | "toggleClock"
            | "toggleControlCenterFast"
            | "toggleMonitor"
            | "nextMedia"
            | "previousMedia"
            | "toggleMedia"
            | "toggleOtherMedia"
            | "startScreensaver"
    )
}

/// Require both installed syntax and the active compositor during an upgrade.
pub fn supported() -> bool {
    if !crate::niri_package::stock_recovery_active().is_ok_and(|active| !active) {
        return false;
    }
    if std::env::var_os("NIRI_SOCKET").is_some()
        && !crate::niri_features::layer_slide_request(&serde_json::json!("ActionDispatch"))
            .is_ok_and(|value| value["Ok"]["ActionDispatch"] == true)
    {
        return false;
    }
    crate::process::run(
        &[
            "niri".into(),
            "validate".into(),
            "-c".into(),
            "/dev/stdin".into(),
        ],
        Some(b"binds { F24 { send-to-socket \"df-probe.sock\" \"probe\"; }; }\n".to_vec()),
        Duration::from_secs(2),
        true,
    )
    .is_ok_and(|output| output.status.success())
}

pub fn configuration(root: &Path) -> Result<String> {
    let directory = root.join("compositor/niri");
    let mut document: kdl::KdlDocument = fs::read_to_string(directory.join("config.kdl"))?
        .parse()
        .map_err(|error| invalid(format!("Invalid Niri source module: {error}")))?;
    let mut nodes = Vec::new();
    for mut node in document.nodes().iter().cloned() {
        if node.name().value() == "include" {
            let include = node
                .get(0)
                .and_then(|entry| entry.value().as_string())
                .ok_or_else(|| invalid("Niri include requires a string path"))?;
            let path = if Path::new(include).is_absolute() {
                PathBuf::from(include)
            } else {
                directory.join(include)
            };
            if path == directory.join("bindings.kdl") {
                let bindings: kdl::KdlDocument = bindings(&path)?.parse().map_err(|error| {
                    invalid(format!("Invalid generated shortcut bindings: {error}"))
                })?;
                nodes.extend(bindings.nodes().iter().cloned());
                continue;
            }
            node.entries_mut()[0].set_value(path.to_string_lossy().into_owned());
        }
        nodes.push(node);
    }
    *document.nodes_mut() = nodes;
    Ok(document.to_string())
}

pub fn bindings(path: &Path) -> Result<String> {
    let mut document: kdl::KdlDocument = fs::read_to_string(path)?
        .parse()
        .map_err(|error| invalid(format!("Invalid binding module: {error}")))?;
    if let Some(binds) = document
        .get_mut("binds")
        .and_then(|node| node.children_mut().as_mut())
    {
        for binding in binds.nodes_mut() {
            if binding.get("allow-when-locked").is_some() {
                continue;
            }
            let Some(actions) = binding.children_mut().as_mut() else {
                continue;
            };
            if actions.nodes().len() != 1 {
                continue;
            }
            let action = &actions.nodes()[0];
            if action.name().value() != "spawn-sh" {
                continue;
            }
            let Some(command) = action.get(0).and_then(|value| value.value().as_string()) else {
                continue;
            };
            let Ok(arguments) = shell_words::split(command) else {
                continue;
            };
            let values: Vec<&str> = arguments.iter().map(String::as_str).collect();
            let endpoint = match values.as_slice() {
                [
                    "exec",
                    "$DF_FOUNDATION_ROOT/scripts/volume",
                    direction @ ("up" | "down"),
                ] => Some((
                    AUDIO,
                    serde_json::json!({"op":"step", "delta":if *direction == "up" {3} else {-3}}),
                )),
                [
                    "exec",
                    "$DF_FOUNDATION_ROOT/scripts/foundation",
                    "shell",
                    "call",
                    action,
                ] if ui_action(action) => Some((UI, serde_json::json!({"action":action}))),
                [
                    "exec",
                    "$DF_FOUNDATION_ROOT/scripts/foundation",
                    "screensaver",
                    "start",
                ] => Some((UI, serde_json::json!({"action":"startScreensaver"}))),
                ["exec", script] => match *script {
                    "$DF_FOUNDATION_ROOT/scripts/launcher" => Some("toggleLauncher"),
                    "$DF_FOUNDATION_ROOT/scripts/clipboard" => Some("toggleClipboard"),
                    "$DF_FOUNDATION_ROOT/scripts/bluetooth-popup" => Some("toggleBluetooth"),
                    "$DF_FOUNDATION_ROOT/scripts/power-menu" => Some("togglePower"),
                    "$DF_FOUNDATION_ROOT/scripts/clock" => Some("toggleClock"),
                    "$DF_FOUNDATION_ROOT/scripts/control-center" => Some("toggleControlCenterFast"),
                    _ => None,
                }
                .map(|action| (UI, serde_json::json!({"action":action}))),
                ["exec", "$DF_FOUNDATION_ROOT/scripts/monitor", "toggle"] => {
                    Some((UI, serde_json::json!({"action":"toggleMonitor"})))
                }
                _ => None,
            };
            if let Some((endpoint, payload)) = endpoint {
                let mut action = action.clone();
                action.set_name("send-to-socket");
                action.entries_mut().clear();
                action.push(endpoint);
                action.push(payload.to_string());
                let fallback = if endpoint == AUDIO {
                    format!("{command} --confirmed")
                } else {
                    command.to_owned()
                };
                action.insert("fallback", fallback);
                actions.nodes_mut()[0] = action;
            }
        }
    }
    Ok(document.to_string())
}
