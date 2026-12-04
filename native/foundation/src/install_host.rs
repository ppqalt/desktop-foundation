//! CachyOS installer policy. Normal desktop updates do not run this policy.
use crate::{
    Result,
    install::{Runtime, words},
    state,
};
use std::path::Path;

pub(crate) const GROUP: &str = "cachyos-host";
pub(crate) const VRAM_MARKER: &str = "cachyos-host-vram";
const DELAYED_MIRRORS_TIMER: &str = "desktop-foundation-mirrors-delay.timer";
const SYSTEM_WORKLOADS: &[&str] = &[
    "docker.service",
    "docker.socket",
    "containerd.service",
    "ollama.service",
    "ollama.socket",
];
const USER_WORKLOADS: &[&str] = &[
    "docker.service",
    "docker.socket",
    "docker-desktop.service",
    "ollama.service",
    "ollama.socket",
];

pub(crate) fn enabled_units(listing: &str, candidates: &[&str]) -> Vec<String> {
    listing
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let name = fields.next()?;
            (fields.next() == Some("enabled") && candidates.contains(&name))
                .then(|| name.to_owned())
        })
        .collect()
}

pub(crate) fn workload_startup_links(
    runtime: &mut impl Runtime,
) -> Result<(Vec<String>, Vec<String>)> {
    Ok((
        runtime.boot_enabled_units(false, SYSTEM_WORKLOADS)?,
        runtime.boot_enabled_units(true, USER_WORKLOADS)?,
    ))
}

pub(crate) fn on_demand_workloads(runtime: &mut impl Runtime) -> Result<()> {
    // Removing persistent startup links lets other units and explicit requests
    // still start these services. Existing jobs and sockets stay up.
    let (system, user) = workload_startup_links(runtime)?;
    for (enabled, command) in [
        (system, &["sudo", "systemctl", "disable"][..]),
        (user, &["systemctl", "--user", "disable"][..]),
    ] {
        if !enabled.is_empty() {
            let mut args = words(command);
            args.extend(enabled);
            runtime.command(&args)?;
        }
    }
    Ok(())
}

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
    let mut services = vec![
        "sudo",
        "systemctl",
        "enable",
        "--now",
        "ananicy-cpp.service",
        "systemd-oomd.service",
        "bpftune.service",
    ];
    if runtime
        .boot_enabled_units(false, &[DELAYED_MIRRORS_TIMER])?
        .is_empty()
    {
        services.push("cachyos-rate-mirrors.timer");
    }
    run(runtime, &services)?;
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

    on_demand_workloads(runtime)?;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_persistent_startup_links_by_exact_name_and_state() {
        let listing = "docker.service enabled disabled\ncontainerd.service static -\nollama.service enabled-runtime enabled\nollama.socket disabled disabled\nother.service enabled enabled\ndocker.socket enabled enabled\n";
        assert_eq!(
            enabled_units(listing, SYSTEM_WORKLOADS),
            ["docker.service", "docker.socket"]
        );
    }
}
