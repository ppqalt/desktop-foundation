//! Read-only, on-demand desktop accessibility preferences. No watcher/daemon.
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

pub fn oled(root: &Path) -> crate::Result<bool> {
    Ok(crate::config_layers::desktop(root)?.settings["appearance"]["oled"] == true)
}

pub fn animations_disabled(root: &Path) -> crate::Result<bool> {
    Ok(crate::config_layers::desktop(root)?.settings["motion"]["animations"] == false)
}

pub fn reduced_motion(value: &str) -> Option<bool> {
    match value.trim() {
        "false" => Some(true),
        "true" => Some(false),
        _ => None,
    }
}

pub fn read(root: &Path) -> crate::Result<Value> {
    let settings = crate::config_layers::desktop(root)?.settings;
    let oled = settings["appearance"]["oled"] == true;
    let surface_opacity = settings["appearance"]["surface_opacity"]
        .as_f64()
        .unwrap_or(0.5);
    let nested_opacity = settings["appearance"]["nested_opacity"]
        .as_f64()
        .unwrap_or(0.04);
    if std::env::var("DF_WIDGET_PERFORMANCE").as_deref() == Ok("1")
        || settings["motion"]["animations"] == false
    {
        return Ok(
            json!({"reducedMotion": true, "oled": oled, "surfaceOpacity": surface_opacity, "nestedOpacity": nested_opacity}),
        );
    }
    let reduced = std::env::var("DF_REDUCED_MOTION")
        .ok()
        .and_then(|v| match v.as_str() {
            "1" | "true" => Some(true),
            "0" | "false" => Some(false),
            _ => None,
        })
        .or_else(|| {
            let output = crate::process::run(
                &[
                    "gsettings".into(),
                    "get".into(),
                    "org.gnome.desktop.interface".into(),
                    "enable-animations".into(),
                ],
                None,
                Duration::from_secs(2),
                true,
            )
            .ok()?;
            output.status.success().then_some(())?;
            reduced_motion(std::str::from_utf8(&output.stdout).ok()?)
        });
    Ok(
        json!({"reducedMotion": reduced, "oled": oled, "surfaceOpacity": surface_opacity, "nestedOpacity": nested_opacity}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn animation_preference_is_explicit() {
        assert_eq!(reduced_motion("false\n"), Some(true));
        assert_eq!(reduced_motion("true\n"), Some(false));
        assert_eq!(reduced_motion(""), None);
        assert_eq!(reduced_motion("error"), None);
    }
}
