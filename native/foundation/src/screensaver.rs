//! Screensaver configuration and bounded, read-only game identification.
use crate::{Result, config_layers, invalid, state};
use serde_json::{Value, json};
use std::{fs, io::Read, path::Path, time::Duration};

const LEGACY_CONTROLS: [&str; 4] = ["brightness", "size", "fps_limit", "speed"];

pub fn validate(value: &Value) -> Result<()> {
    let g = &value["general"];
    if g["schema_version"].as_u64() != Some(2)
        || !g["enabled"].is_boolean()
        || !matches!(g["selected"].as_str(), Some("matrix" | "dvd"))
        || !g["idle_seconds"]
            .as_u64()
            .is_some_and(|n| (10..=86400).contains(&n))
        || !g["display_off_seconds"]
            .as_u64()
            .is_some_and(|n| n <= 86400)
        || !g["exclude_apps"]
            .as_str()
            .is_some_and(|s| s.len() <= 4096 && !s.contains(['\n', '\r']))
    {
        return Err(invalid("Invalid screensaver general settings"));
    }
    for (section, key, low, high) in [
        ("matrix", "brightness", 0.05, 1.0),
        ("matrix", "speed", 0.1, 4.0),
        ("matrix", "size", 0.25, 4.0),
        ("dvd", "brightness", 0.05, 1.0),
        ("dvd", "size", 0.25, 4.0),
        ("matrix", "trail_length", 0.1, 2.0),
        ("matrix", "glyph_cycle", 0.0, 1.0),
        ("matrix", "bloom", 0.0, 0.5),
        ("dvd", "speed", 1.0, 4000.0),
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
    for saver in ["matrix", "dvd"] {
        if !value[saver]["fps_limit"]
            .as_u64()
            .is_some_and(|n| n == 0 || (15..=360).contains(&n))
        {
            return Err(invalid("Frame limit must be 0 or 15..360"));
        }
    }
    Ok(())
}
pub fn settings(root: &Path) -> Result<config_layers::Effective> {
    let mut defaults = Value::Null;
    let mut result = config_layers::load_at_with(
        root,
        "screensaver",
        None,
        &state::xdg("XDG_CONFIG_HOME", ".config")?,
        |mut base| {
            defaults = base.clone();
            // Null represents an absent optional numeric override inside this
            // loader only. Merge all layers before resolving legacy controls.
            for key in LEGACY_CONTROLS {
                base["general"][key] = Value::Null;
            }
            base["general"]["schema_version"] = Value::Null;
            for saver in ["matrix", "dvd"] {
                for key in ["brightness", "size", "fps_limit"] {
                    base[saver][key] = Value::Null;
                }
            }
            base["matrix"]["speed"] = Value::Null;
            Ok(base)
        },
    )?;
    let v = &mut result.settings;
    let independent = v["general"]["schema_version"].as_u64() == Some(2);
    if !v["general"]["schema_version"].is_null() && !independent {
        return Err(invalid("Unsupported screensaver schema version"));
    }
    for saver in ["matrix", "dvd"] {
        for key in ["brightness", "size", "fps_limit"] {
            if v[saver][key].is_null() {
                v[saver][key] = if !independent && !v["general"][key].is_null() {
                    v["general"][key].clone()
                } else {
                    defaults[saver][key].clone()
                };
            }
        }
    }
    if v["matrix"]["speed"].is_null() {
        v["matrix"]["speed"] = if !independent && !v["general"]["speed"].is_null() {
            v["general"]["speed"].clone()
        } else {
            defaults["matrix"]["speed"].clone()
        };
    }
    if !independent && !v["general"]["speed"].is_null() {
        let multiplier = v["general"]["speed"]
            .as_f64()
            .ok_or_else(|| invalid("Invalid legacy speed"))?;
        let speed = v["dvd"]["speed"]
            .as_f64()
            .ok_or_else(|| invalid("Invalid DVD speed"))?;
        v["dvd"]["speed"] = json!(speed * multiplier);
    }
    let general = v["general"]
        .as_object_mut()
        .ok_or_else(|| invalid("Expected general settings"))?;
    for key in LEGACY_CONTROLS {
        general.remove(key);
    }
    general.insert("schema_version".into(), json!(2));
    validate(v)?;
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
    migrate(root)?;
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
    table
        .entry("general")
        .or_insert_with(|| toml::Value::Table(Default::default()))
        .as_table_mut()
        .ok_or_else(|| invalid("Expected general section"))?
        .insert("schema_version".into(), toml::Value::Integer(2));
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
fn migrate(root: &Path) -> Result<config_layers::Effective> {
    let directory = state::xdg("XDG_CONFIG_HOME", ".config")?.join("desktop-foundation");
    state::private_directory(&directory)?;
    let _guard = state::lock(&directory.join(".screensaver.lock"), Duration::from_secs(2))?;
    let effective = settings(root)?;
    let path = directory.join("screensaver.toml");
    let old = state::optional_text(&path, 65536)?;
    if fs::symlink_metadata(&path).is_ok() && old.is_none() {
        return Err(invalid("Refusing nonregular settings"));
    }
    let mut has_legacy = false;
    let mut versioned = false;
    for source in effective.sources.iter().skip(1) {
        let text = state::optional_text(source, 65536)?
            .ok_or_else(|| invalid("Unsafe settings source"))?;
        let value: toml::Value = toml::from_str(&text).map_err(|e| invalid(e.to_string()))?;
        if source == &path {
            versioned = value
                .get("general")
                .and_then(|g| g.get("schema_version"))
                .and_then(toml::Value::as_integer)
                == Some(2);
        }
        has_legacy |= LEGACY_CONTROLS
            .iter()
            .any(|key| value.get("general").and_then(|g| g.get(*key)).is_some());
    }
    if has_legacy && !versioned {
        if let Some(old) = old {
            let backup = directory.join("screensaver.toml.before-independent-controls");
            if fs::symlink_metadata(&backup).is_err() {
                state::atomic(&backup, old.as_bytes(), 0o600)?;
            }
        }
        // One atomic highest-priority snapshot preserves the merged old values.
        // Version 2 ignores legacy shared keys in untouched lower drop-ins.
        let value =
            toml::Value::try_from(&effective.settings).map_err(|e| invalid(e.to_string()))?;
        let text = toml::to_string_pretty(&value).map_err(|e| invalid(e.to_string()))?;
        state::atomic(&path, text.as_bytes(), 0o600)?;
    }
    settings(root)
}

pub fn run(root: &Path, args: &[String]) -> Result<()> {
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["migrate"] => println!("{}", serde_json::to_string(&migrate(root)?)?),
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
        assert_eq!(value["general"]["enabled"], false);
        assert_eq!(value["general"]["idle_seconds"], 120);
        assert_eq!(value["general"]["display_off_seconds"], 0);
        assert_eq!(value["general"]["selected"], "matrix");
        for (section, key, bad) in [
            ("general", "selected", json!("unknown")),
            ("general", "enabled", json!(1)),
            ("general", "idle_seconds", json!(-1)),
            ("matrix", "brightness", json!(1.1)),
            ("dvd", "fps_limit", json!(1)),
            ("matrix", "trail_length", json!(0)),
            ("dvd", "width", json!(10000)),
        ] {
            let mut candidate = value.clone();
            candidate[section][key] = bad;
            assert!(validate(&candidate).is_err(), "{section}.{key}");
        }
    }
}
