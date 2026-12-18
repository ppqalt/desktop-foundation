//! Explicit enrollment only. The session can recover a user credential, so it
//! must never silently capture the account password or replace another secret.
use crate::{Result, invalid, state};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const NAME: &str = "oo7.keyring-encryption-password";
const LOGIN: &str = "keyrings/v1/login.keyring";

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) fn enroll() -> Result<()> {
    prepare(false)
}
pub(crate) fn prepare(trial: bool) -> Result<()> {
    let uid = unsafe { libc::geteuid() };
    if uid == 0 {
        return Err(invalid("Enroll as the desktop user"));
    }
    let store = state::xdg("XDG_CONFIG_HOME", ".config")?.join("credstore.encrypted");
    let target = store.join(NAME);
    if target.try_exists()? {
        return Err(invalid(
            "An oo7 credential already exists. Leaving it unchanged.",
        ));
    }
    let data = state::xdg("XDG_DATA_HOME", ".local/share")?;
    let original = data.join(LOGIN);
    let meta = fs::symlink_metadata(&original)?;
    if !meta.is_file()
        || meta.uid() != uid
        || meta.mode() & 0o077 != 0
        || meta.len() == 0
        || data.join("keyrings/login.keyring").try_exists()?
    {
        return Err(invalid("Expected one private oo7 v1 Login keyring"));
    }
    let path = PathBuf::from(format!("/run/user/{uid}/df-oo7-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&path)?;
    let tmp = Scratch(path);
    state::private_directory(&tmp.0.join("keyrings/v1"))?;
    fs::copy(&original, tmp.0.join(LOGIN))?;
    let encrypted = tmp.0.join(NAME);
    eprintln!(
        "Programs running as you can recover this encrypted credential. Use only a separate keyring password. Cancel with Ctrl+C if it is your login or disk password."
    );
    let mut ask = Command::new("/usr/bin/systemd-ask-password")
        .args(["-n", "--echo=no", "Existing oo7 Login keyring password:"])
        .stdout(Stdio::piped())
        .spawn()?;
    let mut encrypt = Command::new("/usr/bin/systemd-creds");
    encrypt.args(["encrypt", "--user"]);
    if trial {
        encrypt.arg("--not-after=+5min");
    }
    let result = encrypt
        .arg("-")
        .arg(&encrypted)
        .stdin(ask.stdout.take().unwrap())
        .status();
    if !ask.wait()?.success() || !result?.success() {
        return Err(invalid("Enrollment cancelled or encryption failed"));
    }
    // Require a genuine daemon unlock against a private copy before publishing.
    let verified = Command::new("/usr/bin/systemd-run")
        .args([
            "--user",
            "--quiet",
            "--wait",
            "--collect",
            "--property=RuntimeMaxSec=20s",
        ])
        .arg(format!(
            "--property=LoadCredentialEncrypted={NAME}:{}",
            encrypted.display()
        ))
        .arg(format!("--setenv=XDG_DATA_HOME={}", tmp.0.display()))
        .arg(format!("--setenv=XDG_RUNTIME_DIR={}", tmp.0.display()))
        .args(["/usr/bin/dbus-run-session", "--"])
        .arg(std::env::current_exe()?)
        .args(["keyring", "verify-enrollment"])
        .status()?;
    if !verified.success() || fs::read(&original)? != fs::read(tmp.0.join(LOGIN))? {
        return Err(invalid(
            "Could not verify the Login keyring. No credential installed.",
        ));
    }
    if trial {
        use std::io::{IsTerminal, Write};
        if std::io::stdout().is_terminal() {
            return Err(invalid("Trial credential requires a private pipe"));
        }
        std::io::stdout().write_all(&fs::read(encrypted)?)?;
        return Ok(());
    }
    if !store.try_exists()? {
        state::private_directory(&store)?;
    }
    let m = fs::symlink_metadata(&store)?;
    if !m.is_dir() || m.uid() != uid || m.mode() & 0o022 != 0 {
        return Err(invalid("Unsafe credential directory"));
    }
    let staging = store.join(format!(".df-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&staging)?;
    let staging = Scratch(staging);
    let file = staging.0.join(NAME);
    state::atomic(&file, &fs::read(encrypted)?, 0o600)?;
    fs::hard_link(file, target)?;
    println!("Verified and enrolled oo7. The credential takes effect on the next daemon start.");
    Ok(())
}

pub(super) fn verify() -> Result<()> {
    let path = PathBuf::from(
        std::env::var_os("CREDENTIALS_DIRECTORY")
            .ok_or_else(|| invalid("Missing service credentials"))?,
    );
    if fs::metadata(path.join(NAME))?.len() == 0 {
        return Err(invalid("Empty credential"));
    }
    let mut daemon = Command::new("/usr/lib/oo7-daemon")
        .stdin(Stdio::null())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let pid = format!("u {}", daemon.id());
    let verified = loop {
        if daemon.try_wait()?.is_some() || Instant::now() >= deadline {
            break false;
        }
        if super::session_bus(&[
            "call",
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "GetConnectionUnixProcessID",
            "s",
            "org.freedesktop.secrets",
        ])
        .is_ok_and(|s| s == pid)
        {
            break matches!(super::default_collection_locked(), Ok(false));
        }
        thread::sleep(Duration::from_millis(100));
    };
    let _ = daemon.kill();
    daemon.wait()?;
    if !verified {
        return Err(invalid("Isolated keyring verification failed"));
    }
    Ok(())
}
