//! Credential-free authentication presentation. Authentication stays with PAM and greetd.
use crate::{Result, invalid, state};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
mod assets;
mod greeter;
pub mod quickshell;
mod timing;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    Boot,
    Login,
    Lock,
}
impl Stage {
    fn parse(value: &str) -> Result<Self> {
        match value {
            "boot" => Ok(Self::Boot),
            "login" => Ok(Self::Login),
            "lock" => Ok(Self::Lock),
            _ => Err(invalid("Expected boot, login or lock")),
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Boot => "boot",
            Self::Login => "login",
            Self::Lock => "lock",
        }
    }
}
macro_rules! settings {
    ($name:ident { $($key:ident:$ty:ty=$default:expr),* $(,)? }) => {
        #[derive(Clone, Debug, Serialize, Deserialize)]
        #[serde(default,deny_unknown_fields)]
        pub struct $name { $(pub $key:$ty),* }
        impl Default for $name { fn default()->Self { Self { $($key:$default),* } } }
    }
}
settings!(Movement {
    enabled: bool = true,
    mode: String = "wander".into(),
    speed: f64 = 65.,
    reference_width: f64 = 2560.,
    reference_height: f64 = 1440.,
    radius_x: f64 = 0.25,
    radius_y: f64 = 0.20,
    centre_x: f64 = 0.5,
    centre_y: f64 = 0.5,
    speed_variation: f64 = 0.15,
    steering: f64 = 0.7,
    smoothness: f64 = 1.5,
    busy_multiplier: f64 = 0.55,
    safe_margin: f64 = 24.
});
settings!(Appearance {
    font_family: String = "Google Sans Flex".into(),
    clock_size: f64 = 88.,
    date_size: f64 = 20.,
    field_size: f64 = 18.,
    font_weight: u32 = 400,
    field_width: f64 = 340.,
    field_height: f64 = 52.,
    spacing: f64 = 16.,
    radius: f64 = 18.,
    opacity: f64 = 0.25,
    outline_opacity: f64 = 0.3,
    frame_padding_x: f64 = 72.,
    frame_padding_y: f64 = 56.,
    frame_roundness: f64 = 0.5,
    frame_opacity: f64 = 0.035,
    frame_outline_width: f64 = 1.5,
    frame_outline_opacity: f64 = 0.5,
    typing_jiggle: f64 = 2.
});
settings!(Information {
    clock: bool = true,
    date: bool = true,
    clock_format: String = "HH:mm".into(),
    date_format: String = "dddd, d MMMM".into(),
    seconds: bool = false,
    username: bool = false,
    hostname: bool = false,
    battery: bool = false,
    network: bool = false,
    maintenance: bool = false,
    reboot: bool = false,
    session: bool = false
});
settings!(Animation {
    desktop_reveal: bool = false,
    enter_ms: u32 = 520,
    exit_ms: u32 = 420,
    reveal_ms: u32 = 400,
    wallpaper_ms: u32 = 500,
    easing: String = "expressive".into(),
    scale: f64 = 0.78
});
settings!(Oled {
    enabled: bool = true,
    brightness_limit: f64 = 0.8,
    display_sleep_seconds: u32 = 300,
    cursor_hide_ms: u32 = 1000
});
settings!(Behaviour {
    reveal_on_interaction: bool = true,
    conceal_after_seconds: u32 = 30,
    show_authentication: bool = false,
    allow_user_selection: bool = true
});
settings!(Wallpaper {
    source: String = "desktop".into(),
    path: String = String::new(),
    fallback: String = String::new(),
    brightness: f64 = 0.65,
    saturation: f64 = 1.,
    contrast: f64 = 1.,
    blur: f64 = 12.,
    background_blur: f64 = 0.,
    opacity: f64 = 1.,
    playback_speed: f64 = 1.,
    scaling: String = "fill".into(),
    hardware_decode: bool = true,
    muted: bool = true,
    color: String = "#000000".into()
});
settings!(Settings {
    movement: Movement = Movement::default(),
    appearance: Appearance = Appearance::default(),
    information: Information = Information::default(),
    animation: Animation = Animation::default(),
    oled: Oled = Oled::default(),
    behaviour: Behaviour = Behaviour::default(),
    wallpaper: Wallpaper = Wallpaper::default()
});
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Document {
    shared: Settings,
    boot: BTreeMap<String, Value>,
    login: BTreeMap<String, Value>,
    lock: BTreeMap<String, Value>,
    monitors: BTreeMap<String, Value>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedWallpaper {
    pub kind: String,
    pub url: String,
    pub fallback_url: String,
    pub color: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub schema: u32,
    pub stage: Stage,
    pub output: String,
    pub settings: Settings,
    pub palette: BTreeMap<String, String>,
    pub wallpaper: ResolvedWallpaper,
    pub sources: Vec<PathBuf>,
    pub diagnostics: Vec<String>,
    pub capabilities: BTreeMap<String, bool>,
    pub information: BTreeMap<String, String>,
}
fn finite(value: f64, min: f64, max: f64) -> bool {
    value.is_finite() && (min..=max).contains(&value)
}
fn colour(value: &str) -> bool {
    value.len() == 7 && value.starts_with('#') && value[1..].bytes().all(|c| c.is_ascii_hexdigit())
}
impl Settings {
    pub fn validate(&self) -> Result<()> {
        let m = &self.movement;
        let a = &self.appearance;
        let w = &self.wallpaper;
        let numbers = [
            (m.speed, 1., 300.),
            (m.reference_width, 320., 16384.),
            (m.reference_height, 200., 16384.),
            (m.radius_x, 0.01, 0.45),
            (m.radius_y, 0.01, 0.45),
            (m.centre_x, 0.1, 0.9),
            (m.centre_y, 0.1, 0.9),
            (m.speed_variation, 0., 0.5),
            (m.steering, 0.05, 5.),
            (m.smoothness, 0.1, 10.),
            (m.busy_multiplier, 0.1, 1.),
            (m.safe_margin, 0., 128.),
            (a.clock_size, 16., 200.),
            (a.date_size, 10., 64.),
            (a.field_size, 12., 48.),
            (a.field_width, 160., 800.),
            (a.field_height, 32., 120.),
            (a.spacing, 0., 64.),
            (a.radius, 0., 64.),
            (a.opacity, 0.05, 1.),
            (a.outline_opacity, 0., 1.),
            (a.frame_padding_x, 0., 160.),
            (a.frame_padding_y, 0., 160.),
            (a.frame_roundness, 0., 0.5),
            (a.frame_opacity, 0., 1.),
            (a.frame_outline_width, 0., 4.),
            (a.frame_outline_opacity, 0., 1.),
            (a.typing_jiggle, 0., 8.),
            (w.brightness, 0., 1.),
            (w.saturation, 0., 2.),
            (w.contrast, 0.25, 2.),
            (w.blur, 0., 64.),
            (w.background_blur, 0., 64.),
            (w.opacity, 0., 1.),
            (w.playback_speed, 0.25, 4.),
            (self.oled.brightness_limit, 0.05, 1.),
            (self.animation.scale, 0.5, 1.2),
        ];
        if numbers.iter().any(|&(n, min, max)| !finite(n, min, max))
            || !["wander", "orbit", "wave", "bounce"].contains(&m.mode.as_str())
            || !["desktop", "file", "solid", "procedural"].contains(&w.source.as_str())
            || !["fill", "fit", "stretch"].contains(&w.scaling.as_str())
            || !["expressive", "standard", "linear"].contains(&self.animation.easing.as_str())
            || !(100..=900).contains(&a.font_weight)
            || a.font_family.is_empty()
            || a.font_family.len() > 128
            || !colour(&w.color)
            || [
                self.animation.enter_ms,
                self.animation.exit_ms,
                self.animation.reveal_ms,
                self.animation.wallpaper_ms,
            ]
            .iter()
            .any(|n| *n > 5000)
            || self.oled.display_sleep_seconds > 86400
            || self.oled.cursor_hide_ms > 10000
            || self.behaviour.conceal_after_seconds > 3600
            || [
                self.information.clock_format.len(),
                self.information.date_format.len(),
            ]
            .iter()
            .any(|n| *n > 128)
            || [w.path.len(), w.fallback.len()].iter().any(|n| *n > 4096)
            || (self.oled.enabled && (!m.enabled || m.radius_x < 0.02 || m.radius_y < 0.02))
        {
            return Err(invalid(
                "Authentication presentation setting is outside supported bounds",
            ));
        }
        Ok(())
    }
}
fn merge(target: &mut Value, patch: Value) -> Result<()> {
    match (target, patch) {
        (Value::Object(target), Value::Object(patch)) => {
            for (name, value) in patch {
                let field = target
                    .get_mut(&name)
                    .ok_or_else(|| invalid("Unknown authentication presentation setting"))?;
                merge(field, value)?;
            }
        }
        (target, value)
            if (target.is_number() && value.is_number())
                || (target.is_boolean() && value.is_boolean())
                || (target.is_string() && value.is_string()) =>
        {
            *target = value
        }
        _ => return Err(invalid("Wrong authentication presentation setting type")),
    };
    Ok(())
}
fn resolve(document: Document, stage: Stage, output: &str) -> Result<Settings> {
    if output.len() > 128 || output.chars().any(|c| c.is_control()) || document.monitors.len() > 32
    {
        return Err(invalid("Invalid authentication output"));
    }
    let mut value = serde_json::to_value(document.shared)?;
    if matches!(stage, Stage::Login | Stage::Lock) {
        value["behaviour"]["show_authentication"] = json!(true);
    }
    let patch = match stage {
        Stage::Boot => document.boot,
        Stage::Login => document.login,
        Stage::Lock => document.lock,
    };
    merge(&mut value, serde_json::to_value(patch)?)?;
    if let Some(monitor) = document.monitors.get(output) {
        let mut common = monitor
            .as_object()
            .cloned()
            .ok_or_else(|| invalid("Invalid monitor settings"))?;
        let specific = common.remove(stage.name());
        for name in ["boot", "login", "lock"] {
            common.remove(name);
        }
        merge(&mut value, Value::Object(common))?;
        if let Some(patch) = specific {
            merge(&mut value, patch)?;
        }
    }
    let settings: Settings = serde_json::from_value(value)?;
    settings.validate()?;
    Ok(settings)
}
fn expanded(value: &str) -> Result<PathBuf> {
    if let Some(rest) = value.strip_prefix("~/") {
        Ok(state::home()?.join(rest))
    } else {
        Ok(value.into())
    }
}
fn palette(root: &Path) -> BTreeMap<String, String> {
    let keys = [
        "primary",
        "on_primary",
        "surface",
        "on_surface",
        "on_surface_variant",
        "outline",
        "error",
    ];
    let fallback = fs::read(root.join("theme/fallback/material.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<BTreeMap<String, String>>(&b).ok())
        .unwrap_or_default();
    let current = crate::theme_runtime::directory()
        .ok()
        .and_then(|p| fs::read(p.join("current/material.json")).ok())
        .and_then(|b| serde_json::from_slice::<BTreeMap<String, String>>(&b).ok())
        .unwrap_or_default();
    keys.into_iter()
        .map(|key| {
            let value = current
                .get(key)
                .or_else(|| fallback.get(key))
                .filter(|v| colour(v))
                .cloned()
                .unwrap_or_else(|| {
                    if key == "surface" {
                        "#000000".into()
                    } else {
                        "#b8ceee".into()
                    }
                });
            (key.into(), value)
        })
        .collect()
}
pub fn snapshot(root: &Path, stage: Stage, output: &str) -> View {
    let mut diagnostics = vec![];
    let mut sources = vec![root.join("config/authentication-ui.toml")];
    let settings =
        match crate::config_layers::load(root, "authentication-ui", None).and_then(|effective| {
            sources = effective.sources;
            resolve(serde_json::from_value(effective.settings)?, stage, output)
        }) {
            Ok(s) => s,
            Err(_) => {
                diagnostics.push(
                    "Invalid authentication presentation configuration; safe defaults active"
                        .into(),
                );
                let mut d = Settings::default();
                d.behaviour.show_authentication = matches!(stage, Stage::Login | Stage::Lock);
                d
            }
        };
    if let Ok(config) = state::xdg("XDG_CONFIG_HOME", ".config") {
        let user = config.join("desktop-foundation/authentication-ui.toml");
        if !sources.contains(&user) {
            sources.push(user);
        }
    }
    let mut wallpaper = ResolvedWallpaper {
        kind: "solid".into(),
        url: String::new(),
        fallback_url: String::new(),
        color: settings.wallpaper.color.clone(),
    };
    let chosen = match settings.wallpaper.source.as_str() {
        "file" => expanded(&settings.wallpaper.path).ok(),
        "desktop" => crate::theme_runtime::directory()
            .ok()
            .and_then(|home| {
                sources.push(home.join("current/wallpaper.toml"));
                crate::theme_runtime::config(root, &home).ok()
            })
            .map(|c| c.image),
        "procedural" => {
            wallpaper.kind = "procedural".into();
            None
        }
        _ => None,
    };
    if let Some(path) = chosen.filter(|p| p.is_file()) {
        wallpaper.kind = if crate::media::is_video(&path) {
            "video"
        } else {
            "image"
        }
        .into();
        wallpaper.url = state::file_uri(&path).unwrap_or_default();
        if wallpaper.kind == "video" {
            wallpaper.fallback_url = crate::media::video_frame(&path)
                .ok()
                .and_then(|p| state::file_uri(&p).ok())
                .unwrap_or_default();
        }
    }
    if !settings.wallpaper.fallback.is_empty() {
        wallpaper.fallback_url = expanded(&settings.wallpaper.fallback)
            .ok()
            .filter(|p| p.is_file())
            .and_then(|p| state::file_uri(&p).ok())
            .unwrap_or_default();
    }
    let mut information = BTreeMap::new();
    if settings.information.hostname {
        information.insert(
            "hostname".into(),
            fs::read_to_string("/proc/sys/kernel/hostname")
                .unwrap_or_default()
                .trim()
                .into(),
        );
    }
    if settings.information.username {
        information.insert("username".into(), std::env::var("USER").unwrap_or_default());
    }
    if (settings.information.maintenance || settings.information.reboot)
        && let Ok(b) = fs::read(crate::maintenance::REPORT)
        && let Ok(report) = serde_json::from_slice::<crate::maintenance::Report>(&b)
    {
        if settings.information.maintenance {
            information.insert("maintenance".into(), report.message);
        }
        if settings.information.reboot && report.reboot_recommended {
            information.insert("reboot".into(), "Reboot recommended".into());
        }
    }
    View {
        schema: 1,
        stage,
        output: output.into(),
        settings,
        palette: palette(root),
        wallpaper,
        sources,
        diagnostics,
        capabilities: BTreeMap::from([
            ("boot_graphical".into(), false),
            ("single_prompt".into(), false),
        ]),
        information,
    }
}
fn refresh_presentation(
    installed: bool,
    has_journal: bool,
    expects_greeter: bool,
    display_manager: Option<&str>,
) -> bool {
    (has_journal && installed)
        || (!has_journal
            && !installed
            && expects_greeter
            && display_manager == Some("greetd.service"))
}

pub fn refresh(root: &Path, state_dir: &Path, mut log: &fs::File) -> Result<()> {
    use std::io::Write;
    let (installed, has_journal) = assets::installation_status();
    // An empty journal left by restore keeps automatic setup disabled.
    let expects_greeter = crate::install::expects_native_greeter(state_dir);
    let manager = if !installed && !has_journal && expects_greeter {
        crate::install::system_display_manager()?
    } else {
        None
    };
    if !refresh_presentation(installed, has_journal, expects_greeter, manager.as_deref()) {
        return Ok(());
    }
    assets::export(root, log)?;
    let status = std::process::Command::new("sudo")
        .arg(root.join("scripts/foundation"))
        .args(["authentication-ui", "install"])
        .stdout(log.try_clone()?)
        .status()?;
    if !status.success() {
        return Err(invalid(format!(
            "Authentication presentation setup failed ({status})"
        )));
    }
    if manager.as_deref() == Some("greetd.service") {
        if let Err(error) = runtime_check(root, false) {
            eprintln!(
                "Native greetd presentation will use its fallback until the runtime passes validation: {error}"
            );
        } else {
            writeln!(
                log,
                "DF login presentation installed for the next greetd start."
            )?;
        }
    }
    Ok(())
}
pub fn runtime_check(root: &Path, installed: bool) -> Result<()> {
    let (qml, modules) = if installed {
        (
            Path::new(greeter::ASSETS).join("auth/RuntimeCheck.qml"),
            Path::new(greeter::ASSETS).join("qml"),
        )
    } else {
        (
            root.join("shell/auth/RuntimeCheck.qml"),
            root.join("native/auth-wallpaper/build/qml"),
        )
    };
    let result = crate::process::checked(
        &[
            "/usr/bin/env".into(),
            "QT_QPA_PLATFORM=offscreen".into(),
            "QT_QPA_PLATFORMTHEME=".into(),
            "LC_ALL=C.UTF-8".into(),
            "QT_QUICK_BACKEND=software".into(),
            "WAYLAND_DISPLAY=".into(),
            "DISPLAY=".into(),
            format!("QML_IMPORT_PATH={}", modules.display()),
            "quickshell".into(),
            "--no-color".into(),
            "--path".into(),
            qml.to_string_lossy().into(),
        ],
        None,
        std::time::Duration::from_secs(3),
        true,
    )?;
    let logs = format!(
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    if !logs.contains("DF_AUTH_RUNTIME_READY") || logs.contains("Quickshell was built against Qt") {
        return Err(invalid(
            "Authentication runtime check failed. Run df-update --local to repair Quickshell and validate the wallpaper module",
        ));
    }
    Ok(())
}
pub fn run(root: &Path, args: &[String]) -> Result<()> {
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["snapshot", "--stage", stage] => println!(
            "{}",
            serde_json::to_string(&snapshot(root, Stage::parse(stage)?, ""))?
        ),
        ["snapshot", "--stage", stage, "--output", output] => println!(
            "{}",
            serde_json::to_string(&snapshot(root, Stage::parse(stage)?, output))?
        ),
        ["export"] => assets::export(root, std::io::stdout())?,
        ["install"] => assets::install(root)?,
        ["restore"] => assets::restore()?,
        ["publish"] => assets::publish()?,
        ["activate"] => assets::activate()?,
        ["ensure-runtime"] => {
            quickshell::ensure(root)?;
            runtime_check(root, false)?;
        }
        ["check-runtime"] => runtime_check(root, false)?,
        ["check-installed-runtime"] => runtime_check(root, true)?,
        ["timeline"] => println!("{}", serde_json::to_string_pretty(&timing::collect()?)?),
        ["greeter"] => greeter::compositor()?,
        ["greeter-shell"] => greeter::shell()?,
        ["power", state] if matches!(*state, "on" | "off") => {
            if std::env::var_os("NIRI_SOCKET").is_none() {
                return Err(invalid(
                    "Display power requires the active Niri lock session",
                ));
            }
            crate::process::checked(
                &[
                    "niri".into(),
                    "msg".into(),
                    "action".into(),
                    format!("power-{state}-monitors"),
                ],
                None,
                std::time::Duration::from_secs(3),
                true,
            )?;
        }
        _ => {
            return Err(invalid(
                "Expected authentication-ui snapshot --stage boot|login|lock [--output NAME]|export|install|restore|publish|power on|off",
            ));
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn updates_provision_the_native_view_only_for_a_selected_greetd() {
        assert!(refresh_presentation(true, true, false, None));
        assert!(!refresh_presentation(
            true,
            false,
            true,
            Some("greetd.service")
        ));
        assert!(refresh_presentation(
            false,
            false,
            true,
            Some("greetd.service")
        ));
        assert!(!refresh_presentation(
            false,
            false,
            true,
            Some("gdm.service")
        ));
        assert!(!refresh_presentation(
            false,
            false,
            false,
            Some("greetd.service")
        ));
        assert!(!refresh_presentation(
            false,
            true,
            true,
            Some("greetd.service")
        ));
    }

    #[test]
    fn shipped_login_and_lock_use_matching_fades() {
        let config = include_str!("../../../config/authentication-ui.toml");
        for stage in [Stage::Login, Stage::Lock] {
            let settings = resolve(toml::from_str(config).unwrap(), stage, "").unwrap();
            assert!(settings.behaviour.show_authentication);
            let animation = settings.animation;
            assert_eq!((animation.enter_ms, animation.exit_ms), (520, 420));
            assert_eq!(animation.desktop_reveal, stage == Stage::Lock);
        }
    }
    #[test]
    fn desktop_reveal_is_scoped_to_the_lock() {
        let document = || {
            let mut d = Document::default();
            d.lock
                .insert("animation".into(), json!({"desktop_reveal":true}));
            d
        };
        assert!(
            !resolve(document(), Stage::Login, "")
                .unwrap()
                .animation
                .desktop_reveal
        );
        assert!(
            resolve(document(), Stage::Lock, "")
                .unwrap()
                .animation
                .desktop_reveal
        );
    }
    #[test]
    fn stage_and_monitor_override_shared_values() {
        let mut d = Document::default();
        d.shared.movement.speed = 50.;
        d.lock.insert("movement".into(), json!({"speed":70}));
        d.monitors.insert(
            "DP-1".into(),
            json!({"movement":{"radius_x":0.3},"lock":{"movement":{"speed":80}}}),
        );
        let s = resolve(d, Stage::Lock, "DP-1").unwrap();
        assert_eq!(s.movement.speed, 80.);
        assert_eq!(s.movement.radius_x, 0.3);
    }
    #[test]
    fn oled_does_not_allow_motion_to_freeze() {
        let mut s = Settings::default();
        s.movement.enabled = false;
        assert!(s.validate().is_err());
        s.oled.enabled = false;
        assert!(s.validate().is_ok());
        s.movement.busy_multiplier = 0.;
        assert!(s.validate().is_err());
    }
    #[test]
    fn invalid_and_unknown_values_fail_validation() {
        for patch in [
            json!({"movement":{"speed":-1}}),
            json!({"movement":{"speed":"65"}}),
            json!({"execute":"anything"}),
            json!({"wallpaper":{"brightness":9}}),
        ] {
            let d = Document {
                lock: serde_json::from_value(patch).unwrap(),
                ..Document::default()
            };
            assert!(resolve(d, Stage::Lock, "").is_err());
        }
    }
    #[test]
    fn login_and_lock_show_field_by_default() {
        assert!(
            resolve(Document::default(), Stage::Login, "")
                .unwrap()
                .behaviour
                .show_authentication
        );
        assert!(
            resolve(Document::default(), Stage::Lock, "")
                .unwrap()
                .behaviour
                .show_authentication
        );
    }
}
