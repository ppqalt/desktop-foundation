//! Deployment-time session definitions. Login never generates these files.
use crate::{Result, invalid, local_ai, state as durable, theme_render};
use std::{
    collections::HashSet,
    env, fs,
    path::{Path, PathBuf},
};
pub type Target = (PathBuf, PathBuf);
pub fn quote(path: &Path) -> String {
    format!(
        "\"{}\"",
        path.to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
            .replace('\n', "\\n")
    )
}
fn executable(name: &str, fallback: PathBuf) -> PathBuf {
    env::var_os("PATH")
        .into_iter()
        .flat_map(|p| env::split_paths(&p).collect::<Vec<_>>())
        .map(|p| p.join(name))
        .find(|p| p.is_file())
        .unwrap_or(fallback)
}
pub fn definitions(root: &Path, state: &Path) -> Vec<(String, String)> {
    let common = "[Unit]\nPartOf=desktop-foundation-session.target graphical-session.target\nConditionEnvironment=WAYLAND_DISPLAY\nStartLimitIntervalSec=60\nStartLimitBurst=3\n";
    let mako = executable("mako", state.join("bin/mako"));
    let mut units=vec![
 ("desktop-foundation-recording.socket".into(),"[Unit]\nDescription=Desktop Foundation recording requests\nPartOf=niri.service graphical-session.target\n[Socket]\nListenDatagram=%t/desktop-foundation-recording/requests.sock\nSocketMode=0600\nDirectoryMode=0700\nRemoveOnStop=yes\n".into()),
 ("desktop-foundation-recording.service".into(),format!("[Unit]\nDescription=Desktop Foundation recording owner\nPartOf=niri.service graphical-session.target\nRequires=desktop-foundation-recording.socket\nAfter=desktop-foundation-recording.socket\nStartLimitIntervalSec=0\n[Service]\nType=exec\nExecStart={} serve\nExecStopPost={} cleanup\nRestart=no\nKillMode=mixed\nKillSignal=SIGINT\nTimeoutStopSec=75\nUMask=0077\n",quote(&root.join("scripts/record")),quote(&root.join("scripts/record")))),
 ("desktop-foundation-transparency.socket".into(),"[Unit]\nDescription=Desktop Foundation Transparency requests\nPartOf=niri.service graphical-session.target\n[Socket]\nListenDatagram=%t/desktop-foundation-transparency.sock\nSocketMode=0600\nRemoveOnStop=yes\n".into()),
 ("desktop-foundation-transparency.service".into(),format!("[Unit]\nDescription=Desktop Foundation Transparency audio owner\nPartOf=niri.service graphical-session.target\nRequires=desktop-foundation-transparency.socket\nAfter=desktop-foundation-transparency.socket\nStartLimitIntervalSec=60\nStartLimitBurst=3\n[Service]\nType=exec\nExecStart={} serve\nExecStopPost={} recover\nRestart=on-failure\nRestartSec=2\nTimeoutStopSec=8\nUMask=0077\n",quote(&root.join("scripts/transparency")),quote(&root.join("scripts/transparency")))),
 ("desktop-foundation-transparency-resume.service".into(),format!("[Unit]\nDescription=Desktop Foundation pending audio restoration\nPartOf=niri.service graphical-session.target\nAfter=pipewire-pulse.service\n[Service]\nType=oneshot\nExecStart={} resume\nUMask=0077\n",quote(&root.join("scripts/transparency")))),
 ("desktop-foundation-replay-start.service".into(),format!("[Unit]\nDescription=Desktop Foundation configured replay startup\nConditionEnvironment=NIRI_SOCKET\nConditionEnvironment=WAYLAND_DISPLAY\nPartOf=niri.service graphical-session.target\n[Service]\nType=oneshot\nRemainAfterExit=yes\nExecStart={} autostart\nUMask=0077\n",quote(&root.join("scripts/record")))),
 ("desktop-foundation-monitor.service".into(),format!("[Unit]\nDescription=Desktop Foundation btop sidebar\nPartOf=niri.service graphical-session.target\nAfter=niri.service\nConditionEnvironment=NIRI_SOCKET\nStartLimitIntervalSec=0\n[Service]\nType=exec\nExecStart={} serve-warm\nRestart=no\nKillMode=mixed\nSendSIGHUP=no\nTimeoutStopSec=3\nUMask=0077\n",quote(&root.join("scripts/monitor")))),
 ("desktop-foundation-session.target".into(),"[Unit]\nDescription=Desktop foundation interactive session\nPartOf=graphical-session.target\nWants=desktop-foundation-proton.timer desktop-foundation-audio.service desktop-foundation-lock-events.service desktop-foundation-transparency-resume.service desktop-foundation-replay-start.service desktop-foundation-shell.service desktop-foundation-notifications.service desktop-foundation-clipboard-init.service desktop-foundation-clipboard.service hyprpolkitagent.service\n".into()),
 ("desktop-foundation-shell.service".into(),format!("{common}[Service]\nType=exec\nExecStart={}\nRestart=on-failure\nRestartSec=1\n",quote(&root.join("scripts/run-shell")))),
 ("desktop-foundation-clipboard-init.service".into(),format!("{common}[Service]\nType=oneshot\nRemainAfterExit=yes\nExecStart={} --root {} clipboard init\nUMask=0077\n",quote(&root.join("native/foundation/target/release/desktop-foundationctl")),quote(root))),
 ("desktop-foundation-clipboard.service".into(),format!("{common}Requires=desktop-foundation-clipboard-init.service\nAfter=desktop-foundation-clipboard-init.service\n[Service]\nType=exec\nExecStart={}\nRestart=on-failure\nRestartSec=1\nUMask=0077\n",quote(&root.join("scripts/clipboard-watch")))),
 ("desktop-foundation-notifications.service".into(),format!("{common}ConditionEnvironment=NIRI_SOCKET\n[Service]\nType=dbus\nBusName=org.freedesktop.Notifications\nExecCondition={}\nExecStart={} --config {}\nRestart=on-failure\nRestartSec=1\n",quote(&root.join("scripts/notification-owner-check")),quote(&mako),quote(&state.join("theme/current/notifications.conf"))))];
    units.push(("desktop-foundation-lock.service".into(), format!("[Unit]\nDescription=Desktop Foundation secure session lock\nPartOf=niri.service graphical-session.target\nAssertEnvironment=WAYLAND_DISPLAY\nAssertPathExists=/etc/pam.d/desktop-foundation-lock\nAssertFileIsExecutable=/usr/bin/swaylock\nStartLimitIntervalSec=30\nStartLimitBurst=5\n[Service]\nType=notify\nNotifyAccess=all\nExecStart={} serve\nRestart=on-failure\nRestartSec=0.25\nTimeoutStartSec=12\nTimeoutStopSec=2\nKillMode=control-group\nUMask=0077\n", quote(&root.join("scripts/lock-screen")))));
    units.push(("desktop-foundation-audio.service".into(), format!("[Unit]\nDescription=Desktop Foundation native audio connection\nPartOf=desktop-foundation-session.target graphical-session.target\nAfter=pipewire-pulse.service\nWants=pipewire-pulse.service\nStartLimitIntervalSec=0\n[Service]\nType=exec\nExecStart={} --root {} audio-service\nRestart=on-failure\nRestartSec=1\nTimeoutStopSec=5\nUMask=0077\n", quote(&root.join("native/foundation/target/release/desktop-foundationctl")), quote(root))));
    units.push(("desktop-foundation-lock-events.service".into(), format!("{common}[Service]\nType=exec\nExecStart={} watch\nRestart=on-failure\nRestartSec=1\nUMask=0077\n", quote(&root.join("scripts/lock-screen")))));
    for (name, script) in [
        ("wallpaper", "niri-wallpaper-start"),
        ("clipboard-persist", "clipboard-persist"),
    ] {
        units.push((format!("desktop-foundation-{name}.service"),format!("[Unit]\nDescription=Desktop foundation Niri {name}\nPartOf=niri.service graphical-session.target\nAfter=niri.service\nConditionEnvironment=NIRI_SOCKET\nStartLimitIntervalSec=60\nStartLimitBurst=3\n[Service]\nExecStart={}\nRestart=on-failure\nRestartSec=1\nUMask=0077\n[Install]\nWantedBy=niri.service\n",quote(&root.join("scripts").join(script)))));
    }
    units.push((
        "desktop-foundation-vram-focus.service".into(),
        format!("[Unit]\nDescription=GPU memory protection for the focused Niri application\nPartOf=niri.service graphical-session.target\nAfter=niri.service dmemcg-booster-user.service\nConditionEnvironment=NIRI_SOCKET\nConditionFileIsExecutable=/usr/bin/niri-focused-booster\n\n[Service]\nType=exec\nExecCondition=/usr/bin/test -f {}\nExecCondition=/usr/bin/grep -qw dmem /sys/fs/cgroup/cgroup.controllers\nExecStart=/usr/bin/niri-focused-booster\nRestart=on-failure\nRestartSec=2\n", quote(&state.join(crate::install_host::VRAM_MARKER))),
    ));
    units.push(("desktop-foundation-proton.timer".into(),
        "[Unit]\nDescription=Check deferred Steam setup and completed maintenance\nPartOf=desktop-foundation-session.target\n[Timer]\nOnActiveSec=2min\nOnUnitInactiveSec=15min\n".into()));
    units.push(("desktop-foundation-proton.service".into(),format!(
        "[Unit]\nDescription=DF user Steam maintenance\nConditionPathExists={}\n[Service]\nType=oneshot\nUMask=0077\nTimeoutStartSec=1h\nExecStart={} --root {} maintenance proton\n",
        state.join("steam/enabled").to_string_lossy().replace('%',"%%"),
        quote(&root.join("native/foundation/target/release/desktop-foundationctl")),quote(root))));
    for (name, definition) in &mut units {
        crate::widget_performance::configure_unit(name, definition);
    }
    units
}
fn keyring_source(root: &Path, profile: &str, name: &str) -> Result<PathBuf> {
    if profile.is_empty()
        || !profile
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    {
        return Err(invalid("Invalid keyring profile name"));
    }
    let candidate = root
        .join("profiles")
        .join(profile)
        .join("session/keyring")
        .join(name);
    match fs::symlink_metadata(&candidate) {
        Ok(info) if info.is_file() => Ok(candidate),
        Ok(_) => Err(invalid("Profile keyring override must be a regular file")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(root.join("session/keyring").join(name))
        }
        Err(error) => Err(error.into()),
    }
}
// Match desktop IDs exactly. NoDisplay keeps file associations and desktop actions usable.
const HIDDEN_LAUNCHERS: &[&str] = &[
    "blueman-adapters.desktop",
    "cmake-gui.desktop",
    "lstopo.desktop",
    "nvidia-settings.desktop",
    "qt6ct.desktop",
    "qv4l2.desktop",
    "qvidcap.desktop",
    "vkcube.desktop",
    "vkcubepp.desktop",
    "vim.desktop",
    "micro.desktop",
    "btop.desktop",
    "winetricks.desktop",
];

fn launcher_override(entry: &str) -> Result<String> {
    let mut result = String::new();
    let mut inserted = false;
    let mut main = false;
    for line in entry.lines() {
        if line.starts_with('[') {
            main = line == "[Desktop Entry]";
        }
        if main && line.starts_with("NoDisplay=") {
            continue;
        }
        result.push_str(line);
        result.push('\n');
        if line == "[Desktop Entry]" {
            result.push_str("NoDisplay=true\n");
            inserted = true;
        }
    }
    if !inserted {
        return Err(invalid("Expected an application desktop entry"));
    }
    Ok(result)
}

fn launcher_targets(
    vendor_dir: &Path,
    state: &Path,
    data: &Path,
    recorded: &HashSet<PathBuf>,
    write: bool,
) -> Result<Vec<Target>> {
    let mut targets = Vec::new();
    for name in HIDDEN_LAUNCHERS {
        let path = data.join("applications").join(name);
        let source = state.join("launchers").join(name);
        let vendor = vendor_dir.join(name);
        if !vendor.try_exists()? {
            // Retain a deployed link across temporary package removal.
            if recorded.contains(&path) {
                targets.push((path, source));
            }
            continue;
        }
        if write {
            let content = launcher_override(&fs::read_to_string(vendor)?)?;
            if fs::read_to_string(&source).ok().as_deref() != Some(&content) {
                theme_render::write(&source, &content)?;
            }
        }
        targets.push((path, source));
    }
    Ok(targets)
}

pub fn targets(
    root: &Path,
    config: &Path,
    state: &Path,
    data: &Path,
    recorded: &HashSet<PathBuf>,
    write: bool,
    profile: &str,
) -> Result<Vec<Target>> {
    let generated = state.join("session-units");
    if write {
        durable::private_directory(&generated)?;
    }
    let mut targets = Vec::new();
    for (name, content) in definitions(root, state) {
        let source = generated.join(&name);
        if write && fs::read_to_string(&source).ok().as_deref() != Some(&content) {
            theme_render::write(&source, &content)?;
        }
        targets.push((config.join("systemd/user").join(&name), source.clone()));
        if [
            "desktop-foundation-wallpaper.service",
            "desktop-foundation-clipboard-persist.service",
            "desktop-foundation-vram-focus.service",
        ]
        .contains(&name.as_str())
        {
            targets.push((
                config.join("systemd/user/niri.service.wants").join(&name),
                source,
            ));
        }
    }
    let activation = data.join("dbus-1/services/org.freedesktop.secrets.service");
    // A user-selected provider and its login integration remain user-owned.
    // Previously journaled paths still follow the deployment's profile.
    let manage_keyring = recorded.contains(&activation)
        || match fs::symlink_metadata(&activation) {
            Ok(_) => false,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            Err(error) => return Err(error.into()),
        };
    if manage_keyring {
        targets.push((
            activation,
            keyring_source(root, profile, "org.freedesktop.secrets.service")?,
        ));
        for name in [
            "gnome-keyring-pkcs11.desktop",
            "gnome-keyring-secrets.desktop",
        ] {
            targets.push((
                config.join("autostart").join(name),
                keyring_source(root, profile, name)?,
            ));
        }
        for (name, source) in [
            (
                "default.target.wants/oo7-daemon.service",
                "/usr/lib/systemd/user/oo7-daemon.service",
            ),
            ("gnome-keyring-daemon.service", "/dev/null"),
            ("gnome-keyring-daemon.socket", "/dev/null"),
        ] {
            let path = config.join("systemd/user").join(name);
            let source = PathBuf::from(source);
            if !recorded.contains(&path) && fs::read_link(&path).ok().as_ref() == Some(&source) {
                continue;
            }
            targets.push((path, source));
        }
    }
    targets.extend([
        (
            config.join("systemd/user/mako.service"),
            config.join("systemd/user/desktop-foundation-notifications.service"),
        ),
        (
            config.join("autostart/blueman.desktop"),
            root.join("session/bluetooth/blueman.desktop"),
        ),
        (
            config.join("autostart/arch-update-tray.desktop"),
            root.join("session/autostart/arch-update-tray.desktop"),
        ),
    ]);
    targets.extend(launcher_targets(
        Path::new("/usr/share/applications"),
        state,
        data,
        recorded,
        write,
    )?);
    let path = data.join("applications/desktop-foundation-odysseus.desktop");
    let source = state.join("launchers/odysseus.desktop");
    let configured = local_ai::plan(root)?["configured"] == true;
    if configured || recorded.contains(&path) {
        if write {
            theme_render::write(
                &source,
                &format!(
                    "[Desktop Entry]\nType=Application\nName=Odysseus\nComment=Open local AI\nExec={} start\nIcon=applications-science\nTerminal=false\nCategories=Utility;\nKeywords=Ollama;Odysseus;Odusseys;local;AI;\n{}",
                    quote(&root.join("scripts/local-ai")),
                    if configured { "" } else { "Hidden=true\n" }
                ),
            )?;
        }
        targets.push((path, source));
    }
    Ok(targets)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn launcher_filter_preserves_actions_and_comments() {
        let entry = "# vendor\n[Desktop Entry]\nNoDisplay=false\nName=Bluetooth Adapters\nExec=blueman-adapters\n[Desktop Action test]\nName=Test\n";
        let hidden = launcher_override(entry).unwrap();
        assert_eq!(hidden, entry.replace("NoDisplay=false", "NoDisplay=true"));
        assert_eq!(launcher_override(&hidden).unwrap(), hidden);
        assert_eq!(HIDDEN_LAUNCHERS.len(), 13);
        assert!(!HIDDEN_LAUNCHERS.contains(&"cachyos-hello.desktop"));
        assert!(!HIDDEN_LAUNCHERS.contains(&"blueman-manager.desktop"));
    }

    #[test]
    fn launcher_plan_is_read_only_and_refreshes_vendor_entries() {
        let temp = std::env::temp_dir().join(format!("df-launcher-test-{}", std::process::id()));
        fs::create_dir(&temp).unwrap();
        let data = temp.join("data");
        let state = temp.join("state");
        let vendor = temp.join("applications");
        fs::create_dir(&vendor).unwrap();
        for name in HIDDEN_LAUNCHERS
            .iter()
            .copied()
            .chain(["cachyos-hello.desktop", "blueman-manager.desktop"])
        {
            fs::write(vendor.join(name), "[Desktop Entry]\nExec=original\n").unwrap();
        }
        let mut recorded = HashSet::new();
        let plan = launcher_targets(&vendor, &state, &data, &recorded, false).unwrap();
        assert_eq!(plan.len(), 13);
        assert!(!state.exists() && !data.exists());
        let written = launcher_targets(&vendor, &state, &data, &recorded, true).unwrap();
        assert_eq!(plan, written);
        for (path, target) in &written {
            recorded.insert(path.clone());
            assert_eq!(
                fs::read_to_string(target).unwrap(),
                "[Desktop Entry]\nNoDisplay=true\nExec=original\n"
            );
        }
        fs::remove_file(vendor.join("micro.desktop")).unwrap();
        fs::write(
            vendor.join("vim.desktop"),
            "[Desktop Entry]\nExec=updated\n",
        )
        .unwrap();
        assert_eq!(
            launcher_targets(&vendor, &state, &data, &recorded, true).unwrap(),
            plan
        );
        assert!(
            fs::read_to_string(state.join("launchers/vim.desktop"))
                .unwrap()
                .contains("Exec=updated")
        );
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn quotes_systemd_paths_without_interpreting_specifiers() {
        assert_eq!(
            quote(Path::new("/a %name/with \"quotes\"")),
            "\"/a %%name/with \\\"quotes\\\"\""
        );
    }
    #[test]
    fn session_does_not_start_optional_sidebar_or_ai() {
        let units = definitions(Path::new("/source"), Path::new("/state"));
        let target = &units
            .iter()
            .find(|(name, _)| name == "desktop-foundation-session.target")
            .unwrap()
            .1;
        assert!(!target.contains("monitor.service"));
        assert!(!target.contains("ollama"));
        assert!(!target.contains("odysseus"));
        assert!(target.contains("clipboard.service"));
    }
    #[test]
    fn replay_startup_leaves_the_socket_dormant_until_capture_is_requested() {
        let units = definitions(Path::new("/source"), Path::new("/state"));
        let unit = &units
            .iter()
            .find(|(n, _)| n == "desktop-foundation-replay-start.service")
            .unwrap()
            .1;
        assert!(!unit.contains("desktop-foundation-recording.socket"));
        assert!(unit.contains("autostart"));
        assert!(!unit.contains("gpu-screen-recorder"));
        let target = &units
            .iter()
            .find(|(n, _)| n == "desktop-foundation-session.target")
            .unwrap()
            .1;
        assert!(target.contains("desktop-foundation-replay-start.service"));
    }

    #[test]
    fn vram_booster_runs_only_for_a_configured_niri_session_on_a_supported_kernel() {
        let state = Path::new("/custom state");
        let units = definitions(Path::new("/source"), state);
        let (_, unit) = units
            .iter()
            .find(|(name, _)| name == "desktop-foundation-vram-focus.service")
            .unwrap();
        assert!(unit.contains("PartOf=niri.service graphical-session.target"));
        assert!(unit.contains("ConditionEnvironment=NIRI_SOCKET"));
        assert!(
            unit.contains("ExecCondition=/usr/bin/test -f \"/custom state/cachyos-host-vram\"")
        );
        assert!(
            unit.contains("ExecCondition=/usr/bin/grep -qw dmem /sys/fs/cgroup/cgroup.controllers")
        );
    }
}
