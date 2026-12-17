//! Finite semantic-palette renderers. No renderer starts or controls an app.
use crate::{Result, input_config, invalid, state, theme};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

pub const VERSION: &str = "rust-v7-tower-fastfetch";

fn grayscale(hex: &str) -> Option<String> {
    let hex = hex.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let rgb = u32::from_str_radix(hex, 16).ok()?;
    let gray = (299 * (rgb >> 16) + 587 * ((rgb >> 8) & 255) + 114 * (rgb & 255) + 500) / 1000;
    Some(format!("#{gray:02x}{gray:02x}{gray:02x}"))
}

fn neutralize_roles(palette: &mut Value) {
    if let Some(roles) = palette.as_object_mut() {
        for (role, value) in roles {
            if role == "material" {
                neutralize_roles(value);
            } else if let Some(gray) = value.as_str().and_then(grayscale) {
                *value = Value::String(gray);
            }
        }
    }
}

pub fn read(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
pub fn write(path: &Path, value: &str) -> Result<()> {
    fs::create_dir_all(
        path.parent()
            .ok_or_else(|| invalid("Missing output directory"))?,
    )?;
    state::atomic(path, value.as_bytes(), 0o644)
}
pub fn write_json(path: &Path, value: &Value) -> Result<()> {
    write(path, &(serde_json::to_string_pretty(value)? + "\n"))
}
pub fn role<'a>(palette: &'a Value, key: &str) -> Result<&'a str> {
    let color = palette[key]
        .as_str()
        .ok_or_else(|| invalid(format!("Missing palette role: {key}")))?;
    if color.len() != 7
        || !color.starts_with('#')
        || !color[1..].bytes().all(|c| c.is_ascii_hexdigit())
    {
        return Err(invalid(format!("Invalid palette role: {key}")));
    }
    Ok(color)
}
pub fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        if name == "__pycache__" || path.extension().is_some_and(|e| e == "pyc") {
            continue;
        }
        let target = to.join(name);
        if path.is_dir() {
            copy_tree(&path, &target)?;
        } else if path.is_file() {
            fs::copy(&path, target)?;
        } else {
            return Err(invalid(format!("Unsupported template: {}", path.display())));
        }
    }
    Ok(())
}
fn toml_config(path: &Path) -> Result<Value> {
    let text = fs::read_to_string(path)?;
    if text.len() > 65536 {
        return Err(invalid(format!(
            "Configuration too large: {}",
            path.display()
        )));
    }
    let value: toml::Value = toml::from_str(&text)
        .map_err(|error| invalid(format!("Invalid configuration {}: {error}", path.display())))?;
    Ok(serde_json::to_value(value)?)
}
fn guard_legacy(path: &Path, original: &str, replacement: &str) -> Result<()> {
    match fs::read(path) {
        Ok(data) if format!("{:x}", Sha256::digest(&data)) != original => Err(invalid(format!(
            "Customized legacy configuration {} needs migration to {}; preserve the old file and move it aside after migrating",
            path.display(),
            replacement
        ))),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}
fn number(value: &Value) -> Result<String> {
    if value.is_number() {
        Ok(value.to_string())
    } else {
        Err(invalid("Shared configuration requires a number"))
    }
}
fn quoted(value: &str) -> String {
    serde_json::to_string(value).expect("string serialization")
}
pub fn effective_input(root: &Path, profile: &str) -> Result<input_config::EffectiveInput> {
    if profile.is_empty()
        || !profile
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    {
        return Err(invalid("Invalid profile name"));
    }
    guard_legacy(
        &root.join("config/input.lua"),
        "d237b12d34a6abc5627a0b33a2bfdb7d3b01c635d741ab773cc0a720e2fcad3a",
        "config/input.toml",
    )?;
    let path = root.join("config/input.toml");
    input_config::load(
        toml_config(&path)?,
        &path,
        &root.join("profiles").join(profile),
        &input_config::user_config()?,
    )
}
pub fn effective_appearance(root: &Path, profile: &str) -> Result<crate::config_layers::Effective> {
    guard_legacy(
        &root.join("config/window-appearance.lua"),
        "63c236a4357d46bc0ae3813a03ec7f23e2111139b08dd56a400643390f4317dd",
        "config/window-appearance.toml",
    )?;
    let result = crate::config_layers::load(root, "window-appearance", Some(profile))?;
    let v = &result.settings;
    for (value, name, max) in [
        (
            &v["overview"]["corner_radius"],
            "overview.corner_radius",
            128.0,
        ),
        (
            &v["overview"]["feather_width"],
            "overview.feather_width",
            128.0,
        ),
        (&v["shadow"]["spread"], "shadow.spread", 128.0),
    ] {
        if !value
            .as_f64()
            .is_some_and(|n| n.is_finite() && (0.0..=max).contains(&n))
        {
            return Err(invalid(format!("{name} must be from 0 to {max}")));
        }
    }
    if !v["overview"]["feather_enabled"].is_boolean() {
        return Err(invalid("overview.feather_enabled must be boolean"));
    }
    if !v["blur"]["popupEnabled"].is_boolean() {
        return Err(invalid("blur.popupEnabled must be boolean"));
    }
    Ok(result)
}
pub fn niri(root: &Path, profile: &str, semantic: Option<&Value>) -> Result<String> {
    if profile.is_empty()
        || !profile
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    {
        return Err(invalid("Invalid profile name"));
    }
    let v = effective_appearance(root, profile)?.settings;
    let input = effective_input(root, profile)?;
    let keyboard = input.settings;
    let monitor: toml::Value =
        toml::from_str(&fs::read_to_string(root.join("config/monitor.toml"))?)
            .map_err(|e| invalid(e.to_string()))?;
    let radius = monitor
        .get("corner_radius")
        .map(|v| {
            v.as_integer()
                .ok_or_else(|| invalid("Invalid monitor radius"))
        })
        .transpose()?
        .unwrap_or(14);
    if !(0..=32).contains(&radius) {
        return Err(invalid("Monitor radius must be from 0 to 32"));
    }
    let mut text = fs::read_to_string(root.join("theme/templates/niri.kdl.in"))?;
    let direct_shortcuts = crate::shortcut_transport::supported();
    if direct_shortcuts {
        text = text.replace(
            "include @config@",
            &crate::shortcut_transport::configuration(root)?,
        );
    }
    text = text.replace(
        "@monitor_slide@",
        if !crate::niri_package::stock_recovery_active()?
            && crate::niri_features::layer_slide_supported()?
        {
            "slide-from \"right\""
        } else {
            ""
        },
    );
    if crate::ui_preferences::animations_disabled(root)? {
        text = text.replacen("animations {", "animations {\n    off;", 1);
    }
    let shadow = |opacity: &Value| -> Result<String> {
        let alpha = opacity
            .as_f64()
            .filter(|v| (0.0..=1.0).contains(v))
            .ok_or_else(|| invalid("Invalid shadow opacity"))?;
        // Match Python's ties-to-even rounding used by existing bundles.
        Ok(quoted(&format!(
            "{}{:02x}",
            role(&v["shadow"], "color")?,
            (alpha * 255.0).round_ties_even() as u8
        )))
    };
    let offset = (v["blur"]["radius"]
        .as_f64()
        .ok_or_else(|| invalid("Missing blur radius"))?
        * v["blur"]["strength"]
            .as_f64()
            .ok_or_else(|| invalid("Missing blur strength"))?
        / 3.0)
        .max(1.0);
    let saturation = 1.0
        + v["blur"]["saturationBoost"]
            .as_f64()
            .ok_or_else(|| invalid("Missing saturation"))?;
    let shadow_x = v["shadow"]["offset"]["x"]
        .as_f64()
        .ok_or_else(|| invalid("Missing shadow offset"))?;
    let implicit_palette = if semantic.is_none() {
        state::xdg("XDG_STATE_HOME", ".local/state")
            .ok()
            .and_then(|state| {
                read(&state.join("desktop-foundation/theme/current/semantic.json")).ok()
            })
            .or_else(|| read(&root.join("theme/generated.json")).ok())
    } else {
        None
    };
    let oled = crate::ui_preferences::oled(root)?;
    let border = |key: &str, fallback: &str| -> Result<String> {
        let color = if let Some(p) = semantic.or(implicit_palette.as_ref()) {
            role(p, key)?
        } else {
            role(&v["focus"], fallback)?
        };
        let neutral = if oled { grayscale(color) } else { None };
        Ok(quoted(neutral.as_deref().unwrap_or(color)))
    };
    let entries = [
        (
            "config",
            quoted(&root.join("compositor/niri/config.kdl").to_string_lossy()),
        ),
        ("root", quoted(&root.to_string_lossy())),
        (
            "qt_platform_theme",
            quoted(
                &std::env::var("QT_QPA_PLATFORMTHEME")
                    .ok()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "qt6ct".into()),
            ),
        ),
        (
            "session_start",
            quoted(&root.join("scripts/session-start").to_string_lossy()),
        ),
        ("layout", serde_json::to_string(&keyboard.layout)?),
        ("repeat_delay", keyboard.repeat_delay.to_string()),
        ("repeat_rate", keyboard.repeat_rate.to_string()),
        ("gaps", number(&v["spacing"]["betweenWindows"])?),
        ("edge", number(&v["spacing"]["desktopEdge"])?),
        ("border_width", number(&v["focus"]["borderWidth"])?),
        ("active_border", border("windowActive", "activeBorder")?),
        (
            "inactive_border",
            border("windowInactive", "inactiveBorder")?,
        ),
        (
            "shadow_state",
            if v["shadow"]["enabled"]
                .as_bool()
                .ok_or_else(|| invalid("Invalid shadow enabled setting"))?
            {
                "on".into()
            } else {
                "off".into()
            },
        ),
        ("shadow_range", number(&v["shadow"]["range"])?),
        ("shadow_spread", number(&v["shadow"]["spread"])?),
        ("shadow_x", number(&v["shadow"]["offset"]["x"])?),
        ("shadow_left_x", (-shadow_x).to_string()),
        ("shadow_y", number(&v["shadow"]["offset"]["y"])?),
        ("shadow_active", shadow(&v["shadow"]["activeOpacity"])?),
        ("shadow_inactive", shadow(&v["shadow"]["inactiveOpacity"])?),
        ("blur_passes", number(&v["blur"]["qualityPasses"])?),
        ("blur_offset", offset.to_string()),
        ("blur_noise", number(&v["blur"]["noise"])?),
        ("blur_saturation", saturation.to_string()),
        ("popup_blur", v["blur"]["popupEnabled"].to_string()),
        ("rounding", number(&v["rounding"])?),
        ("opacity", number(&v["opacity"]["active"])?),
        ("monitor_radius", radius.to_string()),
        (
            "monitor_edge_radius",
            crate::monitor::sidebar_edge_radius(root, radius as u32)?.to_string(),
        ),
    ];
    for (key, value) in entries {
        text = text.replace(&format!("@{key}@"), &value);
    }
    let mut overview = String::new();
    if oled {
        overview.push_str("backdrop-color \"#000000\"; ");
    }
    if keyboard.overview_ctrl_scroll {
        // This setting requires the scoped compositor capability. Stock Niri
        // rejects it during deployment validation; never replace it with a
        // global wheel binding that would intercept application zoom.
        overview.push_str("ctrl-scroll-workspaces true; ");
    }
    // The owned package capability is independent of the user's wheel shortcut.
    // Stock recovery masks custom nodes while preserving their TOML preferences.
    let overview_requested = input
        .managed_overview
        .unwrap_or(keyboard.overview_ctrl_scroll);
    // An installed replacement can have additional syntax while the old
    // compositor is still running. Wait for the session's verified activation.
    let overview_ready = !overview_requested
        || crate::niri_package::read(&crate::niri_package::Paths::environment()?)?
            .is_none_or(|journal| journal.capability.is_some());
    if overview_requested
        && overview_ready
        && crate::process::run(
            &[
                "niri".into(),
                "validate".into(),
                "-c".into(),
                "/dev/stdin".into(),
            ],
            Some(b"overview { workspace-corner-radius 24; workspace-feather 4; }\n".to_vec()),
            std::time::Duration::from_secs(2),
            true,
        )
        .is_ok_and(|output| output.status.success())
    {
        let width = if v["overview"]["feather_enabled"] == true {
            number(&v["overview"]["feather_width"])?
        } else {
            "0".into()
        };
        overview.push_str(&format!(
            "workspace-corner-radius {}; workspace-feather {width}; ",
            number(&v["overview"]["corner_radius"])?
        ));
    }
    if !overview.is_empty() {
        text = crate::niri_features::combine(&format!("overview {{ {overview}}}\n"), &text)?;
    }
    let desktop = crate::config_layers::desktop(root)?;
    let widgets = &desktop.settings["widgets"];
    for feature in ["transparency", "local_ai", "monitor"] {
        if widgets[feature] != false {
            let path = root
                .join("compositor/niri")
                .join(format!("{feature}-bindings.kdl"));
            if direct_shortcuts && feature == "monitor" {
                text = crate::niri_features::combine(
                    &crate::shortcut_transport::bindings(&path)?,
                    &text,
                )?;
            } else {
                text.push_str(&format!("include {}\n", quoted(&path.to_string_lossy())));
            }
        }
    }
    if widgets["recording"] != false {
        text = crate::niri_features::combine(&crate::recording::bindings(root)?, &text)?;
    }
    let host = root.join("profiles").join(profile).join("niri.kdl");
    if host.is_file() {
        text.push_str(&format!("include {}\n", quoted(&host.to_string_lossy())));
    }
    text = crate::niri_features::with_live_overview(&text, oled)?;
    text = crate::niri_features::with_desktop_reveal(text);
    crate::niri_features::combine(
        &crate::niri_features::render(root, profile)?,
        &text.replace("} ", "}; "),
    )
}

pub fn terminal(root: &Path) -> Result<()> {
    let terminal = root.join("terminal");
    let p = read(&terminal.join("palette.json"))?;
    let color = |key: &str| -> Result<&str> {
        let v = p[key]
            .as_str()
            .ok_or_else(|| invalid(format!("Missing terminal color: {key}")))?;
        if v.len() != 6 || !v.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(invalid("Invalid terminal color"));
        }
        Ok(v)
    };
    let mut kitty =
        String::from("# Generated by the Rust theme renderer; edit terminal/palette.json.\n");
    for (name, key) in [
        ("background", "background"),
        ("foreground", "foreground"),
        ("cursor", "accent"),
        ("selection_background", "selection"),
        ("selection_foreground", "foreground"),
        ("url_color", "accent"),
    ] {
        kitty.push_str(&format!("{name} #{}\n", color(key)?));
    }
    let ansi = p["ansi"]
        .as_array()
        .filter(|v| v.len() == 16)
        .ok_or_else(|| invalid("Expected 16 terminal ANSI colors"))?;
    for (index, value) in ansi.iter().enumerate() {
        let value = value
            .as_str()
            .filter(|s| s.len() == 6 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            .ok_or_else(|| invalid("Invalid ANSI color"))?;
        kitty.push_str(&format!("color{index} #{value}\n"));
    }
    write(&terminal.join("kitty/colors.conf"), &kitty)?;
    let mut fish = String::from("# Generated from terminal/palette.json.\n");
    for key in ["foreground", "muted", "accent", "error"] {
        fish.push_str(&format!("set -g foundation_{key} {}\n", color(key)?));
    }
    for (key, value) in [
        ("normal", "foreground"),
        ("command", "foreground"),
        ("param", "foreground"),
        ("comment", "muted"),
        ("autosuggestion", "muted"),
        ("error", "error"),
        ("quote", "accent"),
        ("operator", "accent"),
        ("escape", "accent"),
        ("redirection", "accent"),
        ("end", "accent"),
        ("valid_path", "foreground"),
    ] {
        fish.push_str(&format!("set -g fish_color_{key} {}\n", color(value)?));
    }
    write(&terminal.join("fish/theme.fish"), &fish)?;
    let mut config = read(&terminal.join("fastfetch/config.jsonc"))?;
    let rgb = |key| -> Result<String> {
        let c = color(key)?;
        Ok([0, 2, 4]
            .into_iter()
            .map(|i| {
                u8::from_str_radix(&c[i..i + 2], 16)
                    .expect("validated hex")
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join(";"))
    };
    if config["display"]["color"]["keys"].is_null() {
        config["display"]["color"]["keys"] = json!(format!("38;2;{}", rgb("muted")?));
    }
    if config["logo"]["color"].is_null() {
        config["logo"]["color"] =
            json!({"1":format!("38;2;{}",rgb("accent")?),"2":format!("38;2;{}",rgb("accent")?)});
    }
    write_json(&terminal.join("fastfetch/config.jsonc"), &config)
}

pub fn spotify_colors(p: &Value) -> Result<String> {
    let mut result = String::from("[DesktopFoundation]\n");
    for (key, value) in [
        ("text", "foreground"),
        ("subtext", "muted"),
        ("main", "background"),
        ("sidebar", "background"),
        ("player", "background"),
        ("card", "elevated"),
        ("shadow", ""),
        ("selected-row", "selected"),
        ("button", "accent"),
        ("button-active", "accentStrong"),
        ("button-disabled", "border"),
        ("tab-active", "selected"),
        ("notification", "elevated"),
        ("notification-error", "error"),
        ("misc", "muted"),
        ("highlight", "elevated"),
        ("highlight-elevated", "selected"),
    ] {
        result.push_str(&format!(
            "{key} = {}\n",
            if value.is_empty() {
                "000000"
            } else {
                &role(p, value)?[1..]
            }
        ));
    }
    Ok(result)
}
fn btop(p: &Value) -> Result<String> {
    let mut result = String::from("# Desktop Foundation; generated from semantic palette roles.\n");
    let mut roles: Vec<(String, &str)> = [
        ("main_bg", "background"),
        ("main_fg", "foreground"),
        ("title", "foreground"),
        ("hi_fg", "accent"),
        ("selected_bg", "selected"),
        ("selected_fg", "foreground"),
        ("inactive_fg", "muted"),
        ("graph_text", "muted"),
        ("meter_bg", "border"),
        ("proc_misc", "accent"),
        ("cpu_box", "border"),
        ("mem_box", "border"),
        ("net_box", "border"),
        ("proc_box", "border"),
        ("div_line", "border"),
        ("proc_pause_bg", "selected"),
        ("proc_follow_bg", "selected"),
        ("proc_banner_bg", "elevated"),
        ("proc_banner_fg", "foreground"),
        ("followed_bg", "selected"),
        ("followed_fg", "foreground"),
    ]
    .into_iter()
    .map(|(a, b)| (a.into(), b))
    .collect();
    for graph in [
        "temp",
        "cpu",
        "free",
        "cached",
        "available",
        "used",
        "download",
        "upload",
        "process",
    ] {
        roles.push((format!("{graph}_start"), "border"));
        roles.push((format!("{graph}_mid"), "accent"));
        roles.push((
            format!("{graph}_end"),
            if ["temp", "cpu", "used", "process"].contains(&graph) {
                "error"
            } else {
                "accentStrong"
            },
        ));
    }
    for (key, value) in roles {
        result.push_str(&format!("theme[{key}]=\"{}\"\n", role(p, value)?));
    }
    Ok(result)
}
pub fn brave(p: &Value) -> Result<Value> {
    let mut colors = serde_json::Map::new();
    for (key, value) in [
        ("frame", "background"),
        ("frame_inactive", "background"),
        ("toolbar", "elevated"),
        ("toolbar_text", "foreground"),
        ("tab_text", "foreground"),
        ("tab_background_text", "muted"),
        ("tab_background_text_inactive", "muted"),
        ("background_tab", "background"),
        ("background_tab_inactive", "background"),
        ("bookmark_text", "foreground"),
        ("button_background", "selected"),
        ("toolbar_button_icon", "accent"),
        ("ntp_background", "background"),
        ("ntp_text", "foreground"),
        ("ntp_link", "accent"),
        ("omnibox_background", "background"),
        ("omnibox_text", "foreground"),
    ] {
        let c = role(p, value)?;
        colors.insert(
            key.into(),
            json!([1, 3, 5].map(|i| u8::from_str_radix(&c[i..i + 2], 16).expect("validated hex"))),
        );
    }
    let digest = Sha256::digest(serde_json::to_vec(p)?);
    let version = format!(
        "1.{}.{}.{}",
        u16::from_be_bytes([digest[0], digest[1]]),
        u16::from_be_bytes([digest[2], digest[3]]),
        u16::from_be_bytes([digest[4], digest[5]])
    );
    Ok(
        json!({"manifest_version":3,"name":"Desktop Foundation Graphite","version":version,"description":"Desktop Foundation wallpaper theme","theme":{"colors":colors}}),
    )
}
/// Colour roles only: GTK keeps its native widget layout and behavior.
pub fn gtk_colors(p: &Value, modern: bool) -> Result<String> {
    let roles = [
        ("accent_bg_color", "accent"),
        ("accent_fg_color", "background"),
        ("accent_color", "accent"),
        ("destructive_bg_color", "error"),
        ("destructive_fg_color", "background"),
        ("destructive_color", "error"),
        ("window_bg_color", "background"),
        ("window_fg_color", "foreground"),
        ("view_bg_color", "background"),
        ("view_fg_color", "foreground"),
        ("headerbar_bg_color", "elevated"),
        ("headerbar_fg_color", "foreground"),
        ("headerbar_backdrop_color", "elevated"),
        ("sidebar_bg_color", "elevated"),
        ("sidebar_fg_color", "foreground"),
        ("sidebar_backdrop_color", "elevated"),
        ("secondary_sidebar_bg_color", "background"),
        ("secondary_sidebar_fg_color", "foreground"),
        ("secondary_sidebar_backdrop_color", "background"),
        ("card_bg_color", "elevated"),
        ("card_fg_color", "foreground"),
        ("popover_bg_color", "elevated"),
        ("popover_fg_color", "foreground"),
        ("dialog_bg_color", "elevated"),
        ("dialog_fg_color", "foreground"),
        ("borders", "border"),
        ("theme_bg_color", "background"),
        ("theme_fg_color", "foreground"),
        ("theme_base_color", "background"),
        ("theme_text_color", "foreground"),
        ("theme_selected_bg_color", "accent"),
        ("theme_selected_fg_color", "background"),
        ("theme_unfocused_bg_color", "background"),
        ("theme_unfocused_fg_color", "muted"),
        ("theme_unfocused_base_color", "background"),
        ("theme_unfocused_text_color", "muted"),
        ("theme_unfocused_selected_bg_color", "selected"),
        ("theme_unfocused_selected_fg_color", "foreground"),
    ];
    let mut css = String::from(
        "/* Desktop Foundation palette; generated with the current theme revision. */\n",
    );
    for (name, key) in roles {
        css.push_str(&format!("@define-color {name} {};\n", role(p, key)?));
    }
    if modern {
        css.push_str(":root {\n");
        for (name, key) in roles {
            // libadwaita 1.6+ uses native CSS properties. GTK3 only gets the
            // named-colour compatibility block above; it cannot parse variables.
            if !name.starts_with("theme_") && name != "borders" {
                css.push_str(&format!(
                    "  --{}: {};\n",
                    name.replace('_', "-"),
                    role(p, key)?
                ));
            }
        }
        css.push_str("}\n");
    }
    Ok(css)
}

pub fn render(root: &Path, target: &Path, p: &Value, profile: &str, reset: bool) -> Result<()> {
    for name in ["kitty", "fish", "fastfetch"] {
        copy_tree(
            &root.join("terminal").join(name),
            &target.join("terminal").join(name),
        )?;
    }
    let backend = shell_words::quote(
        &root
            .join("native/foundation/target/release/desktop-foundationctl")
            .to_string_lossy(),
    )
    .into_owned();
    let owner = shell_words::quote(&root.to_string_lossy()).into_owned();
    write(
        &target.join("terminal/fastfetch/packages"),
        &format!(
            "#!/usr/bin/env bash\nset -euo pipefail\nsource_path=${{BASH_SOURCE[0]}}\n[[ $source_path == */* ]] || source_path=./$source_path\nexec {backend} --root {owner} system packages --config \"${{source_path%/*}}/packages.jsonc\" \"$@\"\n"
        ),
    )?;
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(
        target.join("terminal/fastfetch/packages"),
        fs::Permissions::from_mode(0o755),
    )?;
    let mut t = read(&root.join("theme/fallback/terminal.json"))?;
    if !reset {
        t = theme::terminal_palette(p, &t)?;
    }
    write_json(&target.join("terminal/palette.json"), &t)?;
    fs::copy(
        root.join("theme/fallback/fastfetch.json"),
        target.join("terminal/fastfetch/config.jsonc"),
    )?;
    terminal(target)?;
    let mut notifications = fs::read_to_string(root.join("theme/fallback/notifications.conf"))?;
    if !reset {
        for (old, key) in [
            ("#171b22f5", "background"),
            ("#b7bec9", "foreground"),
            ("#2b323d", "border"),
            ("#dce2ea", "foreground"),
        ] {
            let mut value = role(p, key)?.to_string();
            if old.ends_with("f5") {
                value.push_str("f5");
            }
            notifications = notifications.replace(old, &value);
        }
    }
    let alpha = crate::config_layers::desktop(root)?.settings["appearance"]["surface_opacity"]
        .as_f64()
        .unwrap_or(0.5);
    notifications = notifications
        .lines()
        .map(|line| {
            if let Some(color) = line.strip_prefix("background-color=") {
                format!(
                    "background-color={}{:02x}",
                    &color[..7],
                    (alpha * 255.0).round() as u8
                )
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    write(&target.join("notifications.conf"), &notifications)?;
    write_json(&target.join("semantic.json"), p)?;
    let mut shell_palette = p.clone();
    if crate::ui_preferences::oled(root)? {
        neutralize_roles(&mut shell_palette);
    }
    write_json(&target.join("shell-palette.json"), &shell_palette)?;
    write(&target.join("niri.kdl"), &niri(root, profile, Some(p))?)?;
    write_json(&target.join("brave/manifest.json"), &brave(p)?)?;
    write_json(
        &target.join("brave/policy.json"),
        &json!({"BrowserThemeColor":role(p,"elevated")?}),
    )?;
    write_json(
        &target.join("gtk.json"),
        &json!({"colorScheme":"prefer-dark","accent":theme::gtk_accent(p)?}),
    )?;
    crate::qt_theme::render_palette(target, p)?;
    write(&target.join("gtk-3.0/gtk.css"), &gtk_colors(p, false)?)?;
    write(&target.join("gtk-4.0/gtk.css"), &gtk_colors(p, true)?)?;
    write(&target.join("spotify/color.ini"), &spotify_colors(p)?)?;
    write(
        &target.join("btop/desktop-foundation.theme"),
        &btop(&shell_palette)?,
    )?;
    write_json(
        &target.join("adapters.json"),
        &read(&root.join("theme/adapters.json"))?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oled_roles_neutralize_both_shell_palettes_without_changing_metadata() {
        let mut palette = json!({
            "accent": "#adc6ff",
            "source": "wallpaper.png",
            "material": {"primary": "#adc6ff", "background": "#000000"}
        });
        neutralize_roles(&mut palette);
        assert_eq!(palette["accent"], "#c5c5c5");
        assert_eq!(palette["material"]["primary"], "#c5c5c5");
        assert_eq!(palette["material"]["background"], "#000000");
        assert_eq!(palette["source"], "wallpaper.png");
    }
}
