//! Session-local widget suspension. Recording and desktop services have separate owners.
use crate::{Result, invalid, process, state};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const MARKER: &str = "desktop-foundation-widgets-suspended";
const MODE_ENV: &[u8] = b"DF_WIDGET_PERFORMANCE=1\n";
const SHELL: &str = "desktop-foundation-shell.service";
const MONITOR: &str = "desktop-foundation-monitor.service";

pub(crate) fn configure_unit(name: &str, definition: &mut String) {
    if matches!(name, SHELL | MONITOR) {
        definition.insert_str(
            definition
                .find("[Service]\n")
                .expect("widget service definition")
                + "[Service]\n".len(),
            &format!("EnvironmentFile=-%t/{MARKER}\n"),
        );
    }
}

fn marker() -> Result<PathBuf> {
    env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute() && dir.is_dir())
        .map(|dir| dir.join(MARKER))
        .ok_or_else(|| invalid("Widgets require an XDG runtime directory"))
}

pub(crate) fn suspended() -> bool {
    marker().is_ok_and(|path| path.exists())
}

fn clear(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn systemctl(args: &[&str]) -> Result<String> {
    let args = ["systemctl", "--user"]
        .into_iter()
        .chain(args.iter().copied())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let output = process::checked(&args, None, Duration::from_secs(8), true)?;
    String::from_utf8(output.stdout).map_err(|error| invalid(error.to_string()))
}

fn shell_state() -> Result<String> {
    systemctl(&["show", "--property=ActiveState", "--value", SHELL])
}

fn check_widget_work(root: &Path) -> Result<()> {
    let command = [
        "quickshell".into(),
        "ipc".into(),
        "--path".into(),
        root.join("shell").to_string_lossy().into_owned(),
        "call".into(),
        "foundation".into(),
        "widgetWorkPending".into(),
    ];
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match shell_state()?.trim() {
            "inactive" | "failed" => return Ok(()),
            "active" => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if !remaining.is_zero()
                    && let Ok(output) = process::checked(
                        &command,
                        None,
                        remaining.min(Duration::from_millis(300)),
                        true,
                    )
                {
                    match std::str::from_utf8(&output.stdout).map(str::trim) {
                        Ok("false") => return Ok(()),
                        Ok("true") => {
                            return Err(invalid(
                                "A widget action is still running. Let it finish and try again.",
                            ));
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(invalid(
                "Could not check whether the widget shell is busy. Try again shortly.",
            ));
        }
        std::thread::sleep(remaining.min(Duration::from_millis(40)));
    }
}

fn suspend(marker: &Path, stop: impl FnOnce() -> Result<()>) -> Result<()> {
    // Publish before stopping so the next shell starts in on-demand mode.
    state::atomic(marker, MODE_ENV, 0o600)?;
    // Keep the guard installed if stopping fails. Both on and off can be retried.
    stop()
}

fn restore(marker: &Path, start: impl FnOnce() -> Result<()>) -> Result<()> {
    clear(marker)?;
    if let Err(error) = start() {
        state::atomic(marker, MODE_ENV, 0o600)?;
        return Err(error);
    }
    Ok(())
}

fn normal_config() -> Result<PathBuf> {
    let path = match env::var_os("NIRI_CONFIG").filter(|v| !v.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => state::xdg("XDG_CONFIG_HOME", ".config")?.join("niri/config.kdl"),
    };
    if !path.is_absolute() || !path.is_file() {
        return Err(invalid("Cannot locate the active Niri configuration"));
    }
    Ok(path)
}

fn overlay(normal: &Path) -> Result<String> {
    let path = normal
        .to_str()
        .ok_or_else(|| invalid("Niri configuration path must be UTF-8"))?;
    Ok(format!(
        "include {}\nanimations {{ off; }}\nlayout {{ shadow {{ off; }}; }}\n",
        serde_json::to_string(path)?
    ))
}

fn niri(args: &[&str], path: &Path) -> Result<()> {
    let mut command = vec!["niri".into()];
    command.extend(args.iter().map(|arg| (*arg).into()));
    command.push(
        path.to_str()
            .ok_or_else(|| invalid("Niri configuration path must be UTF-8"))?
            .into(),
    );
    process::checked(&command, None, Duration::from_secs(5), true).map(drop)
}

fn load_config(path: &Path) -> Result<()> {
    niri(&["msg", "action", "load-config-file", "--path"], path)
}

pub(crate) fn wake_shell() -> Result<()> {
    let _lock = state::lock(&marker()?.with_extension("lock"), Duration::from_secs(8))?;
    start_shell()
}

fn start_shell() -> Result<()> {
    let current = shell_state()?;
    // Clean on-demand exits also count toward systemd's start limit.
    // Reset only for an explicit start, leaving automatic crash retries bounded.
    if current.trim() == "inactive"
        || (current.trim() == "failed"
            && systemctl(&["show", "--property=Result", "--value", SHELL])?.trim()
                == "start-limit-hit")
    {
        systemctl(&["reset-failed", SHELL])?;
    }
    systemctl(&["start", SHELL])?;
    if shell_state()?.trim() != "active" {
        return Err(invalid("The widget shell did not start"));
    }
    Ok(())
}

pub fn run(root: &Path, args: &[String]) -> Result<()> {
    if matches!(args, [action] if action == "shortcut" || action == "toggle") {
        let result = transition(root, &["toggle".into()]);
        let (summary, detail) = match &result {
            Err(error) => ("Ultimate Performance could not switch", error.to_string()),
            Ok(()) if suspended() => (
                "Ultimate Performance on",
                "Widgets load on demand. Animations and shadows are off.".into(),
            ),
            Ok(()) => (
                "Ultimate Performance off",
                "Normal desktop restored.".into(),
            ),
        };
        if let Err(error) = process::checked(
            &[
                "notify-send".into(),
                "--app-name=Desktop Foundation".into(),
                "--hint=string:x-canonical-private-synchronous:desktop-foundation-widget-performance".into(),
                summary.into(),
                detail,
            ],
            None,
            Duration::from_secs(2),
            true,
        ) {
            eprintln!("Performance notification could not be delivered: {error}");
        }
        return result;
    }
    transition(root, args)
}

fn transition(root: &Path, args: &[String]) -> Result<()> {
    let action = match args {
        [action]
            if matches!(
                action.as_str(),
                "on" | "off" | "toggle" | "status" | "session-start"
            ) =>
        {
            action.as_str()
        }
        _ => return Err(invalid("Expected widget-performance on|off|toggle|status")),
    };
    let marker = marker()?;
    let _lock = state::lock(&marker.with_extension("lock"), Duration::from_secs(30))?;
    let enabled = marker.try_exists()?;
    let temporary_config = marker.with_extension("kdl");
    match action {
        "session-start" => {
            clear(&marker)?;
            return clear(&temporary_config);
        }
        "status" => {
            println!("{}", serde_json::json!({"enabled": enabled}));
            return Ok(());
        }
        "on" if enabled => return Ok(()),
        "off" if !enabled => return Ok(()),
        _ => {}
    }

    let normal = normal_config()?;
    check_widget_work(root)?;
    if enabled {
        // Put the shell back in resident mode on its next startup.
        systemctl(&["stop", SHELL])?;
        restore(&marker, || {
            load_config(&normal)?;
            if let Err(error) = start_shell() {
                load_config(&temporary_config)?;
                return Err(error);
            }
            Ok(())
        })?;
        clear(&temporary_config)?;
        println!("Widget performance mode off");
    } else {
        state::atomic(&temporary_config, overlay(&normal)?.as_bytes(), 0o600)?;
        niri(&["validate", "--config"], &temporary_config)?;
        let result = suspend(&marker, || {
            load_config(&temporary_config)?;
            systemctl(&["stop", MONITOR, SHELL]).map(drop)
        });
        if let Err(error) = result {
            if let Err(rollback) = restore(&marker, || {
                load_config(&normal)?;
                start_shell()
            }) {
                return Err(invalid(format!(
                    "{error}. Restoring widgets also failed: {rollback}"
                )));
            }
            return Err(error);
        }
        println!("Widget performance mode on");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_widget_units_receive_the_mode() {
        let units = crate::deploy_units::definitions(Path::new("/checkout"), Path::new("/state"));
        let guarded: Vec<_> = units
            .iter()
            .filter_map(|(name, definition)| definition.contains(MARKER).then_some(name.as_str()))
            .collect();
        assert_eq!(guarded, [MONITOR, SHELL]);
    }

    #[test]
    fn overlay_inherits_the_regular_configuration() {
        assert_eq!(
            overlay(Path::new("/example/foo \"bar\".kdl")).unwrap(),
            "include \"/example/foo \\\"bar\\\".kdl\"\nanimations { off; }\nlayout { shadow { off; }; }\n"
        );
    }

    #[test]
    fn publishes_before_stop_and_restores_mode_on_failed_start() {
        let path = env::temp_dir().join(format!("df-widget-performance-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let marker = path.join(MARKER);
        assert!(
            suspend(&marker, || {
                assert!(marker.exists());
                Err(invalid("stop failed"))
            })
            .is_err()
        );
        assert!(marker.exists());
        assert!(
            restore(&marker, || {
                assert!(!marker.exists());
                Err(invalid("start failed"))
            })
            .is_err()
        );
        assert!(marker.exists());
        assert_eq!(fs::read(&marker).unwrap(), MODE_ENV);
        restore(&marker, || Ok(())).unwrap();
        assert!(!marker.exists());
        fs::remove_dir(path).unwrap();
    }
}
