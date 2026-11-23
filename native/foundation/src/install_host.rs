//! CachyOS installer policy. Normal desktop updates do not run this policy.
use crate::{
    Result,
    install::{Runtime, words},
    state,
};
use std::path::Path;

pub(crate) const GROUP: &str = "cachyos-host";
pub(crate) const VRAM_MARKER: &str = "cachyos-host-vram";

pub(crate) fn is_cachyos(os_release: &str) -> bool {
    os_release.lines().any(|line| {
        matches!(
            line.trim(),
            "ID=cachyos" | "ID=\"cachyos\"" | "ID='cachyos'"
        )
    })
}

fn run(runtime: &mut impl Runtime, command: &[&str]) -> Result<()> {
    runtime.command(&words(command))
}

fn active(runtime: &mut impl Runtime, unit: &str) -> Result<bool> {
    runtime.query(&words(&["systemctl", "is-active", "--quiet", unit]))
}

fn firewall(runtime: &mut impl Runtime) -> Result<()> {
    if active(runtime, "ufw.service")? {
        return run(runtime, &["sudo", "systemctl", "enable", "ufw.service"]);
    }
    for unit in [
        "firewalld.service",
        "nftables.service",
        "iptables.service",
        "ip6tables.service",
        "sshd.service",
        "sshd.socket",
    ] {
        if active(runtime, unit)?
            || runtime.query(&words(&["systemctl", "is-enabled", "--quiet", unit]))?
        {
            eprintln!(
                "UFW setup skipped because {unit} is configured. Review firewall or remote access policy first."
            );
            return Ok(());
        }
    }
    if runtime.remote_install() {
        eprintln!("UFW setup skipped during a remote install.");
        return Ok(());
    }
    // A configured but stopped UFW may have deliberate policy choices.
    // Enable its existing rules without resetting or replacing them.
    run(runtime, &["sudo", "ufw", "--force", "enable"])?;
    run(
        runtime,
        &["sudo", "systemctl", "enable", "--now", "ufw.service"],
    )
}

pub(crate) fn apply(
    root: &Path,
    state_dir: &Path,
    runtime: &mut impl Runtime,
    managed_network: bool,
) -> Result<()> {
    run(
        runtime,
        &[
            "sudo",
            "systemctl",
            "enable",
            "--now",
            "ananicy-cpp.service",
            "systemd-oomd.service",
            "bpftune.service",
            "cachyos-rate-mirrors.timer",
        ],
    )?;
    run(runtime, &["systemctl", "--user", "enable", "psd.service"])?;
    run(
        runtime,
        &[
            "systemctl",
            "--user",
            "enable",
            "--now",
            "arch-update.timer",
        ],
    )?;
    if runtime.has_dmem() {
        run(
            runtime,
            &[
                "sudo",
                "systemctl",
                "enable",
                "--now",
                "dmemcg-booster-system.service",
            ],
        )?;
        run(
            runtime,
            &[
                "systemctl",
                "--user",
                "enable",
                "dmemcg-booster-user.service",
            ],
        )?;
        state::atomic(&state_dir.join(VRAM_MARKER), b"enabled\n", 0o600)?;
    } else {
        eprintln!("VRAM tools installed. The running kernel does not expose the dmem controller.");
    }

    // Disable startup links without interrupting running containers or jobs.
    for unit in ["docker.service", "docker.socket", "ollama.service"] {
        if runtime.query(&words(&["systemctl", "is-enabled", "--quiet", unit]))? {
            run(runtime, &["sudo", "systemctl", "disable", unit])?;
        }
    }

    firewall(runtime)?;
    if managed_network && !runtime.remote_install() {
        let dns = root.join("scripts/dns");
        let dns = dns
            .to_str()
            .ok_or_else(|| crate::invalid("DNS helper path is not UTF-8"))?;
        let result = runtime.resolved_plugin_configured().and_then(|configured| {
            if configured {
                run(
                    runtime,
                    &[
                        "sudo",
                        "systemctl",
                        "enable",
                        "--now",
                        "systemd-resolved.service",
                    ],
                )?;
            }
            run(runtime, &[dns, "apply"])
        });
        if let Err(error) = result {
            eprintln!(
                "DNS setup needs attention: {error}. Run scripts/dns apply for the resolver diagnostic."
            );
        }
    } else if managed_network {
        eprintln!(
            "DNS setup deferred during a remote install. Run scripts/dns apply from a local session."
        );
    }

    let rank_marker = state_dir.join("cachyos-mirrors-ranked");
    if !rank_marker.is_file() {
        match run(
            runtime,
            &["sudo", "systemctl", "start", "cachyos-rate-mirrors.service"],
        ) {
            Ok(()) => state::atomic(&rank_marker, b"ranked\n", 0o600)?,
            Err(error) => {
                eprintln!("Initial mirror ranking failed and will be retried on reinstall: {error}")
            }
        }
    }
    Ok(())
}
