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
        .env("DF_AUTH_STAGE", "login")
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
fn console_login() -> Result<()> {
    // The fallback still goes through greetd and PAM.
    Err(Command::new("/usr/bin/agreety")
        .args(["--cmd", "/usr/bin/niri-session"])
        .exec()
        .into())
}

pub(super) fn compositor() -> Result<()> {
    if unsafe { libc::geteuid() } == 0 {
        return Err(invalid(
            "The login compositor must run as the unprivileged greeter account",
        ));
    }
    eprintln!("DF_AUTH_EVENT event=greeter_start");
    if let Err(error) = super::runtime_check(Path::new("/"), true) {
        eprintln!("Native greeter runtime unavailable: {error}");
        return console_login();
    }
    let marker = match failure_marker() {
        Ok(marker) => marker,
        Err(error) => {
            eprintln!("Greeter runtime unavailable: {error}");
            return console_login();
        }
    };
    if let Err(error) = fs::remove_file(&marker)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        eprintln!("Could not clear previous greeter failure: {error}");
        return console_login();
    }
    eprintln!("DF_AUTH_EVENT event=greeter_compositor_start");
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
        .status();
    eprintln!("DF_AUTH_EVENT event=greeter_compositor_exit");
    if let Err(error) = &status {
        eprintln!("Could not start the greeter compositor: {error}");
    }
    if marker.exists() || !status.is_ok_and(|status| status.success()) {
        let _ = fs::remove_file(marker);
        return console_login();
    }
    Ok(())
}
pub(super) fn shell() -> Result<()> {
    eprintln!("DF_AUTH_EVENT event=greeter_shell_start");
    let mut launched = false;
    let mut shell = command("/usr/bin/quickshell");
    shell.env_remove("DF_TRIAL_ACCOUNT");
    use std::os::unix::fs::MetadataExt;
    let hint = Path::new("/run/df-unified-account");
    if let Ok(meta) = std::fs::symlink_metadata(hint)
        && meta.is_file()
        && meta.uid() == 0
        && meta.mode() & 0o022 == 0
        && (1..=32).contains(&meta.len())
        && let Ok(user) = std::fs::read_to_string(hint)
        && user
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    {
        shell.env("DF_TRIAL_ACCOUNT", user);
    }
    let status = match shell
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
                    for event in [
                        "authentication_ready",
                        "session_launch_requested",
                        "session_launch_accepted",
                        "wallpaper_frame_rendered stage=login",
                    ] {
                        if line.ends_with(&format!("DF_AUTH_EVENT event={event}")) {
                            eprintln!("DF_AUTH_EVENT event={event}");
                        }
                    }
                    // Only fixed event names leave the greeter log pipe.
                }
            }
            child.wait()
        }
        Err(error) => Err(error),
    };
    eprintln!("DF_AUTH_EVENT event=greeter_shell_exit launched={launched}");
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
