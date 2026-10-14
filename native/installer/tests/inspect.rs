use foundation_installer::{
    CommandSpec, Output, Runner,
    inspect::{ProbePaths, inspect_with_for},
};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Host {
    base: PathBuf,
    source: PathBuf,
    paths: ProbePaths,
}
impl Host {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "foundation-inspection-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let source = base.join("source");
        let system = base.join("system");
        let home = base.join("home");
        let bin = base.join("bin");
        for dir in [
            source.join("packages"),
            source.join("config"),
            source.join("apps"),
            bin.clone(),
        ] {
            fs::create_dir_all(dir).unwrap();
        }
        for name in ["core", "personal", "greeter", "firmware"] {
            fs::write(source.join(format!("packages/{name}.txt")), "niri\nkitty\n").unwrap();
        }
        fs::write(source.join("config/application-roles.json"), "{}").unwrap();
        fs::write(source.join("apps/personal.json"),r#"{"chatgpt":{"package":"chatgpt-desktop-bin","executable":"chatgpt","desktop":"chatgpt.desktop"},"vesktop":{"package":"vesktop-bin","executable":"vesktop","desktop":"vesktop.desktop"}}"#).unwrap();
        let paths = ProbePaths {
            system,
            home: home.clone(),
            config: home.join("config"),
            data: home.join("data"),
            state: home.join("state"),
            search: vec![bin.clone()],
        };
        let result = Self {
            base,
            source,
            paths,
        };
        for name in [
            "pacman",
            "sudo",
            "niri",
            "systemctl",
            "busctl",
            "xdg-mime",
            "rustup",
            "dolphin",
            "chatgpt",
            "vesktop",
            "gsettings",
        ] {
            let path = bin.join(name);
            fs::write(&path, "fixture").unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        result.write(
            "etc/os-release",
            "ID=cachyos\nID_LIKE=arch\nPRETTY_NAME=CachyOS\n",
        );
        result.write(
            "proc/cpuinfo",
            "processor\t: 0\nmodel name : Fixture CPU\nprocessor\t: 1\n",
        );
        result.write("proc/sys/kernel/osrelease", "fixture-kernel\n");
        result.write(
            "proc/modules",
            "nvidia 123 1 - Live 0\namdgpu 123 1 - Live 0\n",
        );
        result.write("proc/mounts", "/dev/mapper/root / btrfs rw 0 0\n");
        result.write("boot/limine.conf", "fixture boot config\n");
        result.write("etc/dracut.conf.d/fixture.conf", "fixture\n");
        result.write("sys/bus/pci/devices/0000:01:00.0/class", "0x030000");
        result.write("sys/bus/pci/devices/0000:01:00.0/vendor", "0x10de");
        result.write("sys/bus/pci/devices/0000:01:00.0/device", "0x2487");
        symlink(
            "../../../drivers/nvidia",
            result
                .paths
                .system
                .join("sys/bus/pci/devices/0000:01:00.0/driver"),
        )
        .unwrap();
        result.write("sys/bus/pci/devices/0000:02:00.0/class", "0x030000");
        result.write("sys/bus/pci/devices/0000:02:00.0/vendor", "0x1002");
        result.write("sys/bus/pci/devices/0000:02:00.0/device", "0x1234");
        symlink(
            "../../../drivers/amdgpu",
            result
                .paths
                .system
                .join("sys/bus/pci/devices/0000:02:00.0/driver"),
        )
        .unwrap();
        result.write("etc/systemd/system/placeholder", "");
        symlink(
            "/usr/lib/systemd/system/sddm.service",
            result
                .paths
                .system
                .join("etc/systemd/system/display-manager.service"),
        )
        .unwrap();
        result.write("usr/share/dbus-1/services/org.freedesktop.secrets.service","[D-BUS Service]\nName=org.freedesktop.secrets\nExec=/usr/bin/gnome-keyring-daemon --start\n");
        for (name, exe) in [
            ("org.kde.dolphin.desktop", "dolphin"),
            ("chatgpt.desktop", "chatgpt"),
            ("vesktop.desktop", "vesktop"),
        ] {
            result.write(
                &format!("usr/share/applications/{name}"),
                &format!("[Desktop Entry]\nType=Application\nName=Fixture\nExec={exe} %U\n"),
            );
        }
        let state = result.paths.state.join("desktop-foundation/theme");
        fs::create_dir_all(&state).unwrap();
        fs::write(state.join("profile.json"), r#"{"profile":"custom-host"}"#).unwrap();
        result
    }
    fn write(&self, name: &str, text: &str) {
        let p = self.paths.system.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}
#[derive(Default)]
struct Probe {
    calls: Vec<CommandSpec>,
}
impl Runner for Probe {
    fn run(&mut self, c: &CommandSpec) -> Result<Output, String> {
        self.calls.push(c.clone());
        let mut o = Output {
            success: true,
            code: Some(0),
            ..Output::default()
        };
        let first = c.args.first().map(String::as_str);
        match c.program.as_str(){
 "pacman"=>match first{Some("-Q")=>o.stdout="niri-blur 1\nkitty 1\nchatgpt-bin 1\nvesktop 1\ngnome-keyring 1\n".into(),Some("-T")=>{o.success=false;o.code=Some(127);o.stdout="paru\nbase-devel\n".into();},Some("-Si")=>o.stdout="Name : paru\nName : base-devel\n".into(),Some("-Qqo")=>{let p=if c.args[1].ends_with("chatgpt"){"chatgpt-bin"}else{"vesktop"};o.stdout=format!("{p}\n{p}\n");},_=>{}},
 "niri"=>o.stdout=r#"{"DP-1":{"current_mode":0,"modes":[{"width":3840,"height":2160,"refresh_rate":144000}],"logical":{"scale":1.5}}}"#.into(),
 "busctl"=>{o.success=false;o.code=Some(1);},
 "rustup"=>o.stdout="1.98.1-x86_64-unknown-linux-gnu (default)\n".into(),
 "xdg-mime"=>if c.args.last().map(String::as_str)==Some("inode/directory"){o.stdout="org.kde.dolphin.desktop\n".into();},
 "systemctl"=>if c.args.iter().any(|a|a=="show"){o.stdout="Id=bluetooth.service\nLoadState=loaded\nActiveState=active\nUnitFileState=enabled\n".into();}else if !c.args.last().is_some_and(|a|a=="sddm.service"){o.success=false;o.code=Some(3);},
 other=>panic!("unexpected probe {other}"),
 }
        Ok(o)
    }
}
#[test]
fn full_hybrid_host_discovery_reuses_existing_desktop_and_inactive_credential_provider() {
    let host = Host::new();
    let mut runner = Probe::default();
    let facts = inspect_with_for(&host.source, &host.source, &host.paths, &mut runner).unwrap();
    assert_eq!(facts.os_id, "cachyos");
    assert!(facts.arch_family);
    assert_eq!(facts.cpu.logical_processors, 2);
    assert_eq!(facts.boot.bootloader.as_deref(), Some("limine"));
    assert_eq!(facts.boot.initramfs.as_deref(), Some("dracut"));
    assert_eq!(facts.gpus.len(), 2);
    assert_eq!(facts.gpus[0].driver.as_deref(), Some("nvidia"));
    assert_eq!(facts.outputs[0].scale, Some(1.5));
    assert_eq!(facts.dm.selected.as_deref(), Some("sddm"));
    assert!(facts.keyring_owner.unwrap().contains("gnome-keyring"));
    assert_eq!(facts.file_manager.unwrap().executable, "dolphin");
    assert_eq!(facts.adopted_app_packages["chatgpt"], "chatgpt-bin");
    assert_eq!(facts.adopted_app_packages["vesktop"], "vesktop");
    assert_eq!(facts.installed_profile.as_deref(), Some("custom-host"));
    assert_eq!(
        runner
            .calls
            .iter()
            .filter(|c| c.program == "pacman" && c.args.first().map(String::as_str) == Some("-T"))
            .count(),
        1
    );
    assert!(runner.calls.iter().all(|c| !c.interactive));
    assert!(
        !host
            .paths
            .state
            .join("desktop-foundation/installer")
            .exists()
    );
}
#[test]
fn malformed_manifest_and_unrelated_personal_app_launcher_are_refused_without_writes() {
    let host = Host::new();
    host.write(
        "usr/share/applications/chatgpt.desktop",
        "[Desktop Entry]\nType=Application\nExec=sh -c unsafe\n",
    );
    let manifest = host.paths.state.join("desktop-foundation/manifest.json");
    fs::write(&manifest, "not json").unwrap();
    let mut r = Probe::default();
    let facts = inspect_with_for(&host.source, &host.source, &host.paths, &mut r).unwrap();
    assert!(!facts.adopted_app_packages.contains_key("chatgpt"));
    assert!(facts.adopted_app_packages.contains_key("vesktop"));
    assert!(!facts.ownership_conflicts.is_empty());
    assert_eq!(fs::read_to_string(manifest).unwrap(), "not json");
}
#[test]
fn non_niri_desktop_reports_drm_capabilities_without_inventing_current_scaling() {
    let host = Host::new();
    fs::remove_file(host.paths.search[0].join("niri")).unwrap();
    host.write("sys/class/drm/card0-DP-1/status", "connected\n");
    host.write("sys/class/drm/card0-DP-1/modes", "3840x2160\n2560x1440\n");
    let facts = inspect_with_for(
        &host.source,
        &host.source,
        &host.paths,
        &mut Probe::default(),
    )
    .unwrap();
    assert_eq!(facts.outputs[0].name, "DP-1");
    assert_eq!(facts.outputs[0].source, "drm-capabilities");
    assert_eq!(facts.outputs[0].available_modes.len(), 2);
    assert_eq!(facts.outputs[0].scale, None);
    assert_eq!(facts.outputs[0].refresh_millihertz, None);
    assert!(
        facts
            .warnings
            .iter()
            .any(|s| s.contains("unknown outside Niri"))
    );
}
