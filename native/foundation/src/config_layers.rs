//! Bounded partial TOML overrides shared by desktop and appearance settings.
use crate::{Result, invalid, state};
use serde::Serialize;
use serde_json::Value;
use std::{
    fs,
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

#[derive(Serialize)]
pub struct Effective {
    pub settings: Value,
    pub sources: Vec<PathBuf>,
}

fn read(path: &Path) -> Result<Value> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid(format!(
            "Configuration must be a regular file: {}",
            path.display()
        )));
    }
    let mut text = String::new();
    file.take(65537).read_to_string(&mut text)?;
    if text.len() > 65536 {
        return Err(invalid(format!(
            "Configuration exceeds 64 KiB: {}",
            path.display()
        )));
    }
    let value: toml::Value = toml::from_str(&text)
        .map_err(|e| invalid(format!("Invalid configuration {}: {e}", path.display())))?;
    Ok(serde_json::to_value(value)?)
}

fn merge(base: &mut Value, change: Value, key: &str) -> Result<()> {
    if let (Some(table), Some(values)) = (base.as_object_mut(), change.as_object()) {
        for (name, value) in values {
            let key = format!("{key}.{name}");
            if (key == format!("niri.outputs.{name}")
                || key.starts_with("niri.outputs.")
                || [
                    "authentication-ui.boot.",
                    "authentication-ui.login.",
                    "authentication-ui.lock.",
                    "authentication-ui.monitors.",
                ]
                .iter()
                .any(|prefix| key.starts_with(prefix)))
                && !table.contains_key(name)
            {
                table.insert(name.clone(), value.clone());
                continue;
            }
            let target = table
                .get_mut(name)
                .ok_or_else(|| invalid(format!("Unknown setting {key}")))?;
            merge(target, value.clone(), &key)?;
        }
    } else if ((base.is_number() || base.is_null()) && change.is_number())
        || (base.is_boolean() && change.is_boolean())
        || (base.is_string() && change.is_string())
    {
        *base = change;
    } else {
        return Err(invalid(format!("Wrong type for setting {key}")));
    }
    Ok(())
}

pub fn load_at(root: &Path, name: &str, profile: Option<&str>, config: &Path) -> Result<Effective> {
    load_at_with(root, name, profile, config, Ok)
}

pub fn load_at_with(
    root: &Path,
    name: &str,
    profile: Option<&str>,
    config: &Path,
    normalize: impl FnOnce(Value) -> Result<Value>,
) -> Result<Effective> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    {
        return Err(invalid("Invalid configuration name"));
    }
    let base = root.join("config").join(format!("{name}.toml"));
    let mut result = Effective {
        settings: normalize(read(&base)?)?,
        sources: vec![base],
    };
    let mut paths = Vec::new();
    if matches!(name, "desktop" | "window-appearance")
        && crate::install::focused_preset(
            &state::xdg("XDG_STATE_HOME", ".local/state")?.join("desktop-foundation"),
        )
    {
        let preset = if name == "desktop" {
            "focused.toml"
        } else {
            "focused-window-appearance.toml"
        };
        paths.push(root.join("config/presets").join(preset));
    }
    if let Some(profile) = profile {
        if profile.is_empty()
            || !profile
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
        {
            return Err(invalid("Invalid profile name"));
        }
        paths.push(
            root.join("profiles")
                .join(profile)
                .join(format!("{name}.toml")),
        );
    }
    let directory = config.join("desktop-foundation");
    match fs::read_dir(directory.join(format!("{name}.d"))) {
        Ok(entries) => {
            let mut parts = Vec::new();
            for entry in entries {
                let path = entry?.path();
                if path.extension().is_some_and(|e| e == "toml") {
                    parts.push(path);
                }
            }
            parts.sort();
            paths.extend(parts);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    paths.push(directory.join(format!("{name}.toml")));
    for path in paths {
        let value = match read(&path) {
            Ok(value) => value,
            Err(crate::Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        merge(&mut result.settings, value, name)
            .map_err(|e| invalid(format!("{}: {e}", path.display())))?;
        result.sources.push(path);
    }
    Ok(result)
}

pub fn load(root: &Path, name: &str, profile: Option<&str>) -> Result<Effective> {
    load_at(
        root,
        name,
        profile,
        &state::xdg("XDG_CONFIG_HOME", ".config")?,
    )
}

pub fn desktop(root: &Path) -> Result<Effective> {
    let result = load(root, "desktop", None)?;
    let v = &result.settings;
    if !v["appearance"]["oled"].is_boolean() {
        return Err(invalid("appearance.oled must be true or false"));
    }
    for key in ["surface_opacity", "nested_opacity"] {
        if v["appearance"].get(key).is_some_and(|value| {
            !value
                .as_f64()
                .is_some_and(|alpha| alpha.is_finite() && (0.0..=1.0).contains(&alpha))
        }) {
            return Err(invalid(format!(
                "appearance.{key} must be between zero and one"
            )));
        }
    }
    if !v["motion"]["animations"].is_boolean() {
        return Err(invalid("motion.animations must be true or false"));
    }
    for key in [
        "wallpaper_only",
        "clock_at_login_allowed",
        "recording",
        "transparency",
        "local_ai",
        "monitor",
    ] {
        if v["widgets"]
            .get(key)
            .is_some_and(|value| !value.is_boolean())
        {
            return Err(invalid(format!("widgets.{key} must be true or false")));
        }
    }
    let player = v["media"]["home_player"]
        .as_str()
        .ok_or_else(|| invalid("Invalid Home player"))?;
    if player.len() > 128
        || !player
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    {
        return Err(invalid(
            "Home player must be an MPRIS name fragment, or empty",
        ));
    }
    if !v["screen_corners"]["radius"]
        .as_u64()
        .is_some_and(|n| n <= 128)
        || !v["screen_corners"]["enabled"].is_boolean()
        || !v["screen_corners"]["cover_fullscreen"].is_boolean()
    {
        return Err(invalid(
            "Screen corner radius must be an integer from 0 to 128",
        ));
    }
    Ok(result)
}
