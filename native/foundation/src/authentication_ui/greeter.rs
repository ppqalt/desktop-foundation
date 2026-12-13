//! The greeter owns only presentation. greetd owns PAM and session launch.
use super::*;
use std::{
    io::{BufRead, BufReader},
    os::unix::process::CommandExt,
    process::{Command, Stdio},
};

pub(super) const ASSETS: &str = "/usr/share/desktop-foundation/authentication";
fn command(program: &str) -> Command {
    let mut command = Command::new(program);
    command
        .env("DF_AUTH_ASSETS", ASSETS)
        .env("QML_IMPORT_PATH", format!("{ASSETS}/qml"))
        .env("QSG_RHI_BACKEND", "opengl")
        .env("QT_QPA_PLATFORMTHEME", "")
        .env_remove("LC_ALL")
        .env("LC_NUMERIC", "C")
        .env("QT_QUICK_CONTROLS_STYLE", "Basic")
        .env("QT_LOGGING_RULES", "quickshell.service.greetd.debug=false");
    command
}
fn failure_marker() -> Result<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .ok_or_else(|| invalid("Greeter runtime directory unavailable"))?;
    use std::os::unix::fs::MetadataExt;
    let metadata = fs::symlink_metadata(&runtime)?;
    if !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
    {
        return Err(invalid("Unsafe greeter runtime directory"));
    }
    Ok(runtime.join("desktop-foundation-greeter-failed"))
}
pub(super) fn compositor() -> Result<()> {
    if super::runtime_check(Path::new("/"), true).is_err() {
        return Err(Command::new("/usr/bin/agreety")
            .args(["--cmd", "/usr/bin/niri-session"])
            .exec()
            .into());
    }
    let marker = failure_marker()?;
    if marker.exists() {
        fs::remove_file(&marker)?;
    }
    if unsafe { libc::geteuid() } == 0 {
        return Err(invalid(
            "The login compositor must run as the unprivileged greeter account",
        ));
    }
    let status = command("/usr/bin/dbus-run-session")
        .env_remove("NIRI_SOCKET")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .args([
            "--",
            "/usr/bin/niri",
            "--config",
            &format!("{ASSETS}/niri.kdl"),
        ])
        .status()?;
    if marker.exists() || !status.success() {
        let _ = fs::remove_file(marker);
        // Plain, conventional PAM login remains available if the GPU UI fails.
        let error = Command::new("/usr/bin/agreety")
            .args(["--cmd", "/usr/bin/niri-session"])
            .exec();
        return Err(error.into());
    }
    Ok(())
}
pub(super) fn shell() -> Result<()> {
    let mut launched = false;
    let status = match command("/usr/bin/quickshell")
        .args(["--no-color", "--path", &format!("{ASSETS}/greet.qml")])
        .stdout(Stdio::piped())
        .spawn()
    {
        Ok(mut child) => {
            if let Some(output) = child.stdout.take() {
                for line in BufReader::new(output)
                    .lines()
                    .map_while(std::result::Result::ok)
                {
                    if line.ends_with("DF_GREETER_LAUNCHED") {
                        launched = true;
                    }
                    // No PAM data or password input is copied into logs.
                }
            }
            child.wait()
        }
        Err(error) => Err(error),
    };
    if !launched || !status.as_ref().is_ok_and(|s| s.success()) {
        state::atomic(&failure_marker()?, b"UI failed\n", 0o600)?;
    }
    // This socket belongs to the private greeter compositor, never the desktop.
    let _ = crate::process::checked(
        &[
            "/usr/bin/niri".into(),
            "msg".into(),
            "action".into(),
            "quit".into(),
            "--skip-confirmation".into(),
        ],
        None,
        std::time::Duration::from_secs(3),
        true,
    );
    Ok(())
}
