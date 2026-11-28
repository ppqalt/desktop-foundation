//! Screensaver configuration and bounded, read-only game identification.
use crate::{Result, config_layers, invalid, state};
use serde_json::{Value, json};
use std::{fs, io::Read, path::Path, time::Duration};

pub fn validate(value: &Value) -> Result<()> {
    let g = &value["general"];
    if !g["enabled"].is_boolean()
        || !matches!(g["selected"].as_str(), Some("matrix" | "dvd"))
        || !g["idle_seconds"]
            .as_u64()
            .is_some_and(|n| (10..=86400).contains(&n))
        || !g["display_off_seconds"]
            .as_u64()
            .is_some_and(|n| n <= 86400)
        || !g["fps_limit"]
            .as_u64()
            .is_some_and(|n| n == 0 || (15..=360).contains(&n))
        || !g["exclude_apps"]
            .as_str()
            .is_some_and(|s| s.len() <= 4096 && !s.contains(['\n', '\r']))
    {
        return Err(invalid("Invalid screensaver general settings"));
    }
    for (section, key, low, high) in [
        ("general", "brightness", 0.05, 1.0),
        ("general", "speed", 0.1, 4.0),
        ("general", "size", 0.25, 4.0),
        ("matrix", "trail_length", 0.1, 2.0),
        ("matrix", "glyph_cycle", 0.0, 1.0),
        ("matrix", "bloom", 0.0, 0.5),
        ("dvd", "speed", 10.0, 1000.0),
    ] {
        if !value[section][key]
            .as_f64()
            .is_some_and(|v| v.is_finite() && (low..=high).contains(&v))
        {
            return Err(invalid(format!("{section}.{key} must be {low}..{high}")));
        }
    }
    for (section, key, low, high) in [("matrix", "columns", 20, 240), ("dvd", "width", 40, 800)] {
        if !value[section][key]
            .as_u64()
            .is_some_and(|v| (low..=high).contains(&v))
        {
            return Err(invalid(format!("{section}.{key} must be {low}..{high}")));
        }
    }
    Ok(())
}
pub fn settings(root: &Path) -> Result<config_layers::Effective> {
    let result = config_layers::load(root, "screensaver", None)?;
    validate(&result.settings)?;
    Ok(result)
}
fn set(root: &Path, key: &str, text: &str) -> Result<()> {
    let (section, field) = key
        .split_once('.')
        .ok_or_else(|| invalid("Expected section.key"))?;
    let mut effective = settings(root)?;
    let previous = effective
        .settings
        .get(section)
        .and_then(|v| v.get(field))
        .ok_or_else(|| invalid("Unknown screensaver setting"))?;
    let value = if previous.is_string() {
        Value::String(text.into())
    } else {
        serde_json::from_str(text).map_err(|_| invalid("Invalid screensaver value"))?
    };
    effective.settings[section][field] = value.clone();
    validate(&effective.settings)?;
    let directory = state::xdg("XDG_CONFIG_HOME", ".config")?.join("desktop-foundation");
    state::private_directory(&directory)?;
    let _guard = state::lock(&directory.join(".screensaver.lock"), Duration::from_secs(2))?;
    let path = directory.join("screensaver.toml");
    let old = state::optional_text(&path, 65536)?;
    if fs::symlink_metadata(&path).is_ok() && old.is_none() {
        return Err(invalid("Refusing nonregular screensaver settings"));
    }
    let mut document: toml::Value = toml::from_str(old.as_deref().unwrap_or(""))
        .map_err(|e| invalid(format!("Invalid screensaver TOML: {e}")))?;
    let table = document
        .as_table_mut()
        .ok_or_else(|| invalid("Expected TOML table"))?;
    let section = table
        .entry(section)
        .or_insert_with(|| toml::Value::Table(Default::default()))
        .as_table_mut()
        .ok_or_else(|| invalid("Expected settings section"))?;
    section.insert(
        field.into(),
        toml::Value::try_from(value).map_err(|e| invalid(e.to_string()))?,
    );
    if let Some(old) = &old {
        let backup = directory.join("screensaver.toml.before-ui");
        if fs::symlink_metadata(&backup).is_err() {
            state::atomic(&backup, old.as_bytes(), 0o600)?;
        }
    }
    let text = toml::to_string_pretty(&document).map_err(|e| invalid(e.to_string()))?;
    state::atomic(&path, text.as_bytes(), 0o600)?;
    println!("{}", serde_json::to_string(&settings(root)?)?);
    Ok(())
}
fn steam_game(pid: u32) -> bool {
    let Ok(file) = fs::File::open(format!("/proc/{pid}/environ")) else {
        return false;
    };
    let mut data = Vec::new();
    if file.take(65537).read_to_end(&mut data).is_err() || data.len() > 65536 {
        return false;
    }
    data.split(|v| *v == 0).any(|entry| {
        [b"SteamAppId=".as_slice(), b"SteamGameId=".as_slice()]
            .iter()
            .any(|key| {
                entry
                    .strip_prefix(*key)
                    .is_some_and(|v| !v.is_empty() && v != b"0" && v.iter().all(u8::is_ascii_digit))
            })
    })
}
pub fn run(root: &Path, args: &[String]) -> Result<()> {
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["settings"] => println!("{}", serde_json::to_string(&settings(root)?)?),
        ["set", key, value] => return set(root, key, value),
        ["games", pids @ ..] if pids.len() <= 128 => {
            let pids = pids
                .iter()
                .map(|p| p.parse::<u32>().map_err(|_| invalid("Invalid process ID")))
                .collect::<Result<Vec<_>>>()?;
            println!(
                "{}",
                json!({"pids": pids.into_iter().filter(|pid| steam_game(*pid)).collect::<Vec<_>>()})
            );
        }
        ["session"] => {
            let result = crate::process::checked(
                &[
                    "systemctl".into(),
                    "--user".into(),
                    "show".into(),
                    "desktop-foundation-lock.service".into(),
                    "--property=ActiveState".into(),
                    "--value".into(),
                ],
                None,
                Duration::from_secs(2),
                true,
            )?;
            let status = String::from_utf8_lossy(&result.stdout);
            println!(
                "{}",
                json!({"locked": matches!(status.trim(), "active" | "activating" | "reloading" | "deactivating")})
            );
        }
        ["start"] => return crate::shell::call(root, &["startScreensaver".into()]).map(|_| ()),
        ["stop"] => return crate::shell::call(root, &["stopScreensaver".into()]).map(|_| ()),
        ["displays", action @ ("off" | "on")] => {
            crate::process::checked(
                &[
                    "niri".into(),
                    "msg".into(),
                    "action".into(),
                    format!("power-{action}-monitors"),
                ],
                None,
                Duration::from_secs(3),
                true,
            )?;
            println!("{{}}");
        }
        _ => {
            return Err(invalid(
                "Expected screensaver settings|set KEY VALUE|games [PID...]|start|stop|displays on|off",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn defaults() -> Value {
        serde_json::to_value(
            toml::from_str::<toml::Value>(include_str!("../../../config/screensaver.toml"))
                .unwrap(),
        )
        .unwrap()
    }
    #[test]
    fn oled_defaults_and_invalid_settings() {
        let value = defaults();
        validate(&value).unwrap();
        assert_eq!(value["general"]["idle_seconds"], 120);
        assert_eq!(value["general"]["display_off_seconds"], 0);
        assert_eq!(value["general"]["selected"], "matrix");
        for (section, key, bad) in [
            ("general", "selected", json!("unknown")),
            ("general", "enabled", json!(1)),
            ("general", "idle_seconds", json!(-1)),
            ("general", "brightness", json!(1.1)),
            ("general", "fps_limit", json!(1)),
            ("matrix", "trail_length", json!(0)),
            ("dvd", "width", json!(10000)),
        ] {
            let mut candidate = value.clone();
            candidate[section][key] = bad;
            assert!(validate(&candidate).is_err(), "{section}.{key}");
        }
    }
}
