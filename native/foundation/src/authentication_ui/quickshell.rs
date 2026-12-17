//! Repair only known, pinned Quickshell builds. Never build at login or as root.
use crate::{Result, invalid, state};
use std::{path::Path, process::Command, time::Duration};

fn release(package: &str) -> Result<&str> {
    let rel = package.trim().strip_prefix("quickshell 0.3.2-")
        .filter(|s| s.split('.').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())))
        .ok_or_else(||invalid("No matching DF Quickshell recipe. Install a Quickshell build matching the installed Qt and retry."))?;
    Ok(rel)
}

pub fn ensure(root: &Path) -> Result<()> {
    let recipe = root.join("patches/quickshell/PKGBUILD");
    if !recipe.is_file() {
        return Ok(());
    }
    let probe = || {
        Command::new("/usr/bin/quickshell")
            .arg("--private-check-compat")
            .output()
    };
    let result = probe()?;
    if result.status.success() {
        return Ok(());
    }
    let warning = String::from_utf8_lossy(&result.stderr).to_string()
        + &String::from_utf8_lossy(&result.stdout);
    if !warning.contains("Quickshell was built against Qt") || unsafe { libc::geteuid() } == 0 {
        return Err(invalid(format!(
            "Cannot safely repair Quickshell: {warning}"
        )));
    }
    let installed = Command::new("/usr/bin/pacman")
        .args(["-Q", "quickshell"])
        .output()?;
    if !installed.status.success() {
        return Err(invalid("Cannot identify the installed Quickshell package"));
    }
    let rel = release(std::str::from_utf8(&installed.stdout).unwrap_or_default())?;
    let dir = state::xdg("XDG_CACHE_HOME", ".cache")?.join("desktop-foundation/quickshell-package");
    state::private_directory(&dir)?;
    let _guard = state::lock(&dir.join("lock"), Duration::from_secs(5))?;
    state::atomic(&dir.join("PKGBUILD"), &std::fs::read(recipe)?, 0o600)?;
    println!("Rebuilding Quickshell for the installed Qt. The active desktop stays running.");
    let status = Command::new("/usr/bin/makepkg")
        .current_dir(&dir)
        .env("DF_QS_RELEASE", rel)
        .env("PKGDEST", &dir)
        .env("BUILDDIR", &dir)
        .args([
            "--cleanbuild",
            "--force",
            "--syncdeps",
            "--check",
            "--install",
            "--clean",
        ])
        .status()?;
    if !status.success() || !probe()?.status.success() {
        return Err(invalid(
            "Quickshell repair failed. The text greeter remains available.",
        ));
    }
    Ok(())
}

#[test]
fn keep_distro_release_without_downgrading_other_versions() {
    assert_eq!(release("quickshell 0.3.2-1.1\n").unwrap(), "1.1");
    assert_eq!(release("quickshell 0.3.2-1").unwrap(), "1");
    for package in [
        "quickshell 0.3.3-1",
        "quickshell-git 0.3.2-1",
        "quickshell 0.3.2-1..1",
        "quickshell 0.3.2-",
    ] {
        assert!(release(package).is_err());
    }
}
