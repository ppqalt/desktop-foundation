//! Provision DF's loopback Quad9 resolver or reuse an already working Blocky service.
use crate::{Result, install::words, invalid, process, state};
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

const UNIT: &str = "desktop-foundation-blocky.service";
const EXTERNAL: &str = "blocky.service";
const UNIT_PATH: &str = "/etc/systemd/system/desktop-foundation-blocky.service";
const STATE_PATH: &str = "/var/lib/desktop-foundation/dns-proxy";
const CONFIG: &str = include_str!("../../../session/system/quad9-blocky.yml");
const SERVICE: &str = include_str!("../../../session/system/desktop-foundation-blocky.service");
pub(crate) const PROTOCOL_QUERY: &str = "proto.on.quad9.net";
pub(crate) const LOOPBACK: [&str; 2] = ["127.0.0.1", "::1"];

#[derive(Clone, Copy)]
pub(crate) enum Setup {
    Terminal,
    Deployment,
}

fn unit_text() -> String {
    // Use one atomically published asset for the unit and its runtime config.
    // The configuration is public and the systemd credential is read-only.
    let mut credential = String::new();
    for ch in CONFIG.chars() {
        credential.push_str(match ch {
            '\n' => "\\n",
            '"' => "\\\"",
            '\\' => "\\\\",
            '%' => "%%",
            _ => {
                credential.push(ch);
                continue;
            }
        });
    }
    SERVICE.replacen(
        "[Service]\n",
        &format!("[Service]\nSetCredential=blocky.yml:{credential}\n"),
        1,
    )
}

fn systemctl(args: &[&str]) -> Result<String> {
    let mut command = words(&["/usr/bin/systemctl"]);
    command.extend(words(args));
    let out = process::checked(&command, None, Duration::from_secs(30), true)?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn active(unit: &str) -> bool {
    systemctl(&["is-active", unit]).is_ok_and(|status| status == "active")
}

fn enabled(unit: &str) -> bool {
    systemctl(&["is-enabled", unit]).is_ok_and(|status| status == "enabled")
}

fn has_external_blocky() -> bool {
    active(EXTERNAL) || systemctl(&["is-enabled", EXTERNAL]).is_ok()
}

pub(crate) fn quad9_quic_answer(text: &str) -> bool {
    let mut records = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let Some(answer) = records.next() else {
        return false;
    };
    (answer == "\"doq\"" || answer == format!("{PROTOCOL_QUERY} IN TXT \"doq\""))
        && records.all(|record| record == answer)
}

fn verify_loopback() -> Result<()> {
    for address in LOOPBACK {
        let output = process::checked(
            &words(&[
                "/usr/bin/dig",
                "-r",
                &format!("@{address}"),
                PROTOCOL_QUERY,
                "TXT",
                "+short",
                "+time=2",
                "+tries=1",
            ]),
            None,
            Duration::from_secs(4),
            true,
        )?;
        if !quad9_quic_answer(&String::from_utf8_lossy(&output.stdout)) {
            return Err(invalid(format!(
                "Blocky at {address} did not report Quad9 over QUIC"
            )));
        }
    }
    Ok(())
}

fn dependencies_present() -> bool {
    ["/usr/bin/blocky", "/usr/bin/dig"]
        .iter()
        .all(|path| Path::new(path).is_file())
}

fn install_dependencies() -> Result<()> {
    if !dependencies_present() {
        // Use the distribution packages without doing a partial sync upgrade.
        println!("Installing Blocky and DNS verification tools for Quad9 over QUIC…");
        let status = Command::new("/usr/bin/sudo")
            .args(["/usr/bin/pacman", "-Syu", "--needed", "blocky", "bind"])
            .status()?;
        if !status.success() || !dependencies_present() {
            return Err(invalid(
                "Quad9 over QUIC requires the blocky and bind packages",
            ));
        }
    }
    Ok(())
}

pub(crate) fn ensure(setup: Setup) -> Result<()> {
    if !dependencies_present() {
        match setup {
            Setup::Terminal => install_dependencies()?,
            Setup::Deployment => {
                return Err(invalid(
                    "Blocky dependencies are pending; rerun df-update to provision them",
                ));
            }
        }
    }
    if has_external_blocky() {
        if active(EXTERNAL) && enabled(EXTERNAL) && !active(UNIT) {
            // CachyOS Hello configures this unit and the same loopback listeners.
            return verify_loopback()
                .map_err(|error| invalid(format!("Existing Blocky setup was preserved: {error}")));
        }
        return Err(invalid(
            "Existing Blocky service is configured; Quad9 over QUIC needs a single active, boot-enabled resolver",
        ));
    }
    if fs::read_to_string(UNIT_PATH).is_ok_and(|file| file == unit_text())
        && active(UNIT)
        && enabled(UNIT)
    {
        return verify_loopback();
    }
    let mut command = match setup {
        Setup::Terminal => Command::new("/usr/bin/sudo"),
        Setup::Deployment => {
            // The older updater runs deployment in a background process group.
            // A terminal password prompt in that group cannot receive input.
            if std::env::var_os("WAYLAND_DISPLAY").is_some()
                || std::env::var_os("DISPLAY").is_some()
            {
                let mut policykit = Command::new("/usr/bin/pkexec");
                policykit.arg("--disable-internal-agent");
                policykit
            } else {
                let mut sudo = Command::new("/usr/bin/sudo");
                sudo.arg("--non-interactive");
                sudo
            }
        }
    };
    let status = command
        .arg(std::env::current_exe()?)
        .args(["--root", "/", "dns", "install-proxy"])
        .status()?;
    if !status.success() {
        return Err(invalid(format!("Blocky setup failed ({status})")));
    }
    verify_loopback()
}

fn protected(path: &Path) -> Result<()> {
    for component in path.ancestors() {
        match fs::symlink_metadata(component) {
            Ok(meta) if meta.uid() != 0 || meta.mode() & 0o022 != 0 || meta.is_symlink() => {
                return Err(invalid(format!(
                    "Unprotected DNS setup path: {}",
                    component.display()
                )));
            }
            Ok(_) => (),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn read_owned(path: &Path) -> Result<Option<String>> {
    protected(path)?;
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && meta.len() <= 65536 => Ok(Some(fs::read_to_string(path)?)),
        Ok(_) => Err(invalid(format!(
            "Expected a regular DNS setup file: {}",
            path.display()
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn may_replace(current: Option<&str>, installed: Option<&str>, pending: Option<&str>) -> bool {
    current == installed || pending.is_some_and(|pending| current == Some(pending))
}

fn await_ready() -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match verify_loopback() {
            Ok(()) => return Ok(()),
            Err(error) if Instant::now() >= deadline || !active(UNIT) => return Err(error),
            Err(_) => std::thread::sleep(Duration::from_millis(250)),
        }
    }
}

fn rollback(path: &Path, installed: Option<&str>) -> Result<()> {
    if let Some(installed) = installed {
        state::atomic(path, installed.as_bytes(), 0o644)?;
        systemctl(&["daemon-reload"])?;
        systemctl(&["restart", UNIT])?;
    } else {
        systemctl(&["disable", "--now", UNIT])?;
        fs::remove_file(path)?;
        systemctl(&["daemon-reload"])?;
    }
    Ok(())
}

pub(crate) fn install() -> Result<()> {
    // This privileged entry point uses no settings or file paths from the caller.
    if unsafe { libc::geteuid() } != 0 {
        return Err(invalid(
            "Blocky setup requires administrator authentication",
        ));
    }
    if !dependencies_present() {
        return Err(invalid(
            "Quad9 over QUIC requires the blocky and bind packages",
        ));
    }
    let path = Path::new(UNIT_PATH);
    let directory = Path::new(STATE_PATH);
    protected(directory)?;
    state::private_directory(directory)?;
    let lock = directory.join("lock");
    protected(&lock)?;
    let _guard = state::lock(&lock, Duration::from_secs(5))?;
    if has_external_blocky() {
        return Err(invalid("Existing Blocky setup was preserved"));
    }
    let installed_path = directory.join("installed");
    let pending_path = directory.join("pending");
    let installed = read_owned(&installed_path)?;
    let pending = read_owned(&pending_path)?;
    let current = read_owned(path)?;
    if !may_replace(current.as_deref(), installed.as_deref(), pending.as_deref()) {
        return Err(invalid(
            "DF's Blocky service was edited externally; preserving it",
        ));
    }
    if !systemctl(&["show", "-p", "DropInPaths", "--value", UNIT])?.is_empty() {
        return Err(invalid(
            "DF's Blocky service has administrator overrides; preserving them",
        ));
    }
    let next = unit_text();
    // Recover an interrupted publication before replacing the pending record
    // with a different version. The old bytes remain attributable on retry.
    if pending.as_ref().is_some_and(|pending| pending != &next) {
        if current != installed {
            rollback(path, installed.as_deref())?;
        }
        fs::remove_file(&pending_path)?;
    }
    if installed.as_deref() == Some(&next)
        && current.as_deref() == Some(&next)
        && pending.is_none()
        && active(UNIT)
        && enabled(UNIT)
    {
        return verify_loopback();
    }
    state::atomic(&pending_path, next.as_bytes(), 0o600)?;
    state::atomic(path, next.as_bytes(), 0o644)?;
    let activation = (|| {
        systemctl(&["daemon-reload"])?;
        systemctl(&["enable", UNIT])?;
        systemctl(&["restart", UNIT])?;
        await_ready()
    })();
    if let Err(error) = activation {
        if let Err(recovery) = rollback(path, installed.as_deref()) {
            return Err(invalid(format!(
                "Blocky setup failed: {error}; recovery pending: {recovery}"
            )));
        }
        fs::remove_file(&pending_path)?;
        return Err(error);
    }
    state::atomic(&installed_path, next.as_bytes(), 0o600)?;
    fs::remove_file(&pending_path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_quad9_doq_reply_passes_the_protocol_check() {
        assert!(quad9_quic_answer("\"doq\"\n"));
        assert!(quad9_quic_answer("proto.on.quad9.net IN TXT \"doq\"\n"));
        assert!(!quad9_quic_answer("proto.on.quad9.net IN TXT \"dot\"\n"));
        assert!(!quad9_quic_answer("\"dot\"\n\"doq\""));
        assert!(!quad9_quic_answer("resolver says doq"));
    }

    #[test]
    fn replacing_the_unit_requires_ownership_or_an_interrupted_publication() {
        assert!(may_replace(None, None, None));
        assert!(may_replace(Some("old"), Some("old"), None));
        assert!(may_replace(Some("pending"), Some("old"), Some("pending")));
        assert!(!may_replace(Some("unowned"), None, None));
        assert!(!may_replace(Some("edited"), Some("old"), Some("pending")));
        assert!(!may_replace(None, Some("old"), None));
    }
}
