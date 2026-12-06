//! Bounded shell readiness probes; presentation actions are sent exactly once.
use crate::{Result, invalid, process};
use std::{
    path::Path,
    time::{Duration, Instant},
};

pub fn call(root: &Path, method: &[String]) -> Result<()> {
    call_inner(root, method, true)
}
/// Interactive sidebar requests dispatch once immediately. An unavailable shell
/// returns an error; an unknown toggle outcome is never retried.
pub fn call_now(root: &Path, method: &[String]) -> Result<()> {
    call_inner(root, method, false)
}
fn call_inner(root: &Path, method: &[String], wait_ready: bool) -> Result<()> {
    if method.is_empty() || method[0].is_empty() {
        return Err(invalid("Shell IPC method required"));
    }
    let performance = crate::widget_performance::suspended();
    let open = opens_widget(&method[0]);
    if performance && open {
        crate::widget_performance::wake_shell()?;
    }
    let wait_ready = (performance && open) || (!performance && wait_ready);
    let mut args = vec![
        "quickshell".into(),
        "ipc".into(),
        "--path".into(),
        root.join("shell").to_string_lossy().into_owned(),
        "call".into(),
        "foundation".into(),
    ];
    let mut probe = args.clone();
    probe.push("status".into());
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut diagnostic = String::new();
    if wait_ready {
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(invalid(format!(
                    "Desktop shell did not become ready within three seconds: {diagnostic}"
                )));
            }
            match process::checked(
                &probe,
                None,
                remaining.min(Duration::from_millis(500)),
                performance,
            ) {
                Ok(output)
                    if !performance
                        || serde_json::from_slice::<serde_json::Value>(&output.stdout)
                            .is_ok_and(|value| value.is_object()) =>
                {
                    break;
                }
                Ok(_) => diagnostic = "Waiting for widget IPC".into(),
                Err(error) => diagnostic = error.to_string(),
            }
            std::thread::sleep(
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(50)),
            );
        }
    }
    args.extend_from_slice(method);
    // An unknown outcome must never be replayed: a toggle could undo itself.
    let output = process::checked(&args, None, Duration::from_secs(3), true)?;
    use std::io::Write;
    std::io::stdout().write_all(&output.stdout)?;
    std::io::stderr().write_all(&output.stderr)?;
    Ok(())
}

fn opens_widget(method: &str) -> bool {
    matches!(
        method,
        "toggleLauncher"
            | "showLauncher"
            | "toggleClipboard"
            | "showClipboard"
            | "toggleClock"
            | "toggleControlCenter"
            | "toggleControlCenterFast"
            | "toggleMonitor"
            | "toggleBluetooth"
            | "togglePower"
            | "startScreensaver"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_explicit_widget_requests_wake_the_shell() {
        assert!(opens_widget("toggleMonitor"));
        assert!(opens_widget("showLauncher"));
        assert!(opens_widget("toggleClock"));
        assert!(opens_widget("startScreensaver"));
        assert!(!opens_widget("stopScreensaver"));
        assert!(!opens_widget("status"));
        assert!(!opens_widget("showVolume"));
        assert!(!opens_widget("reloadConfiguration"));
    }
}
