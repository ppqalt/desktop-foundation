//! Inert audio and network fixtures; never calls the desktop services.
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    time::Duration,
};

fn audio_snapshot(volume: u32) -> Value {
    json!({"audio":{"available":true,"output":"speakers","input":"mic",
        "outputs":[{"name":"speakers","volume":volume,"muted":false}],
        "inputs":[{"name":"mic","volume":50,"muted":false}],
        "applications":[{"id":42,"name":"Music","serial":"100","volume":50,"muted":false},
        {"id":43,"name":"Music","label":"Music · Game","serial":"101","volume":25,"muted":false}]}})
}
fn request(stream: &UnixStream) -> Value {
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
const FAKE: &str = r##"#!/bin/sh
name=${0##*/}
{ printf '%s' "$name"; for arg do printf '\t%s' "$arg"; done; printf '\n'; } >> "$DF_CONTROL_LOG"
[ "${DF_FAIL_CONTROL:-}" != "$name" ] || exit 8
case "$name $*" in
'pactl --format=json info') printf '%s\n' '{"default_sink_name":"speakers","default_source_name":"mic"}';;
'pactl --format=json list sinks') printf '%s\n' '[{"index":1,"name":"speakers","description":"Speakers","mute":false,"volume":{"mono":{"value":32768}}}]';;
'pactl --format=json list sources') printf '%s\n' '[{"index":1,"name":"mic","description":"Microphone","mute":false,"volume":{"mono":{"value":32768}}},{"name":"speakers.monitor"}]';;
'pactl --format=json list sink-inputs') printf '%s\n' '[{"index":42,"properties":{"object.serial":"100","application.name":"Music"},"volume":{"mono":{"value":32768}}},{"index":43,"properties":{"object.serial":"101","application.name":"Music","media.name":"Game"},"volume":{"mono":{"value":16384}}}]';;
'pactl --format=json list source-outputs') printf '%s\n' '[{"index":42}]';;
'nmcli '*general) printf '%s\n' 'enabled:enabled:connected:full';;
'nmcli '*device\ status) printf '%s\n' 'enp4s0:ethernet:connected:Office\:LAN' 'wlan0:wifi:disconnected:';;
'nmcli '*connection\ show) printf '%s\n' 'Office\:LAN:12345678-abcd-1234-abcd-123456789abc:802-3-ethernet:enp4s0';;
esac
"##;
struct Fixture {
    base: PathBuf,
    log: PathBuf,
    bin: PathBuf,
    runtime: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "foundation-control-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let bin = base.join("bin");
        let runtime = base.join("runtime");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir(&runtime).unwrap();
        fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).unwrap();
        for name in ["pactl", "nmcli", "quickshell", "arch-update"] {
            let file = bin.join(name);
            fs::write(&file, FAKE).unwrap();
            fs::set_permissions(file, fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self {
            log: base.join("calls"),
            base,
            bin,
            runtime,
        }
    }
    fn call(&self, args: &[&str], failure: Option<&str>) -> Output {
        let socket = self.runtime.join("desktop-foundation-audio.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut child = self
            .command(args, failure)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while child.try_wait().unwrap().is_none() {
            if std::time::Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("Control request timed out: {args:?}");
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let message = request(&stream);
                    let response = if failure == Some("audio")
                        || message["percent"].as_u64().is_some_and(|p| p > 100)
                        || (message["op"] == "stream-volume"
                            && message["id"] == 42
                            && message["serial"] != "100")
                    {
                        json!({"error":"Rejected audio request"})
                    } else if message["op"] == "snapshot" {
                        audio_snapshot(50)
                    } else {
                        writeln!(
                            fs::OpenOptions::new()
                                .create(true)
                                .append(true)
                                .open(self.base.join("requests"))
                                .unwrap(),
                            "{message}"
                        )
                        .unwrap();
                        json!({"success":true})
                    };
                    writeln!(stream, "{response}").unwrap();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                Err(e) => panic!("{e}"),
            }
        }
        fs::remove_file(socket).unwrap();
        child.wait_with_output().unwrap()
    }
    fn command(&self, args: &[&str], failure: Option<&str>) -> Command {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut command = Command::new(env!("CARGO_BIN_EXE_desktop-foundationctl"));
        command
            .args(["--root", root.to_str().unwrap(), "control-center"])
            .args(args)
            .env("HOME", &self.base)
            .env("XDG_CACHE_HOME", self.base.join("cache"))
            .env("XDG_RUNTIME_DIR", &self.runtime)
            .env("PATH", &self.bin)
            .env("DF_CONTROL_LOG", &self.log)
            .env_remove("DF_FAIL_CONTROL");
        if let Some(value) = failure {
            command.env("DF_FAIL_CONTROL", value);
        }
        command
    }
    fn cache_write(&self, value: &Value) -> Output {
        use std::io::Write;
        let mut child = self
            .command(&["snapshot-cache", "write"], None)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(value).unwrap())
            .unwrap();
        child.wait_with_output().unwrap()
    }
    fn cache_file(&self) -> PathBuf {
        self.base
            .join("cache/desktop-foundation/control-center/snapshot-v1.json")
    }
    fn calls(&self) -> Vec<Vec<String>> {
        fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(|line| line.split('\t').map(String::from).collect())
            .collect()
    }
    fn ok(&self, args: &[&str]) -> Value {
        let output = self.call(args, None);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }
}
#[test]
fn remembered_snapshots_round_trip_privately_without_querying_or_reapplying() {
    use std::os::unix::fs::MetadataExt;
    let f = Fixture::new();
    assert!(f.ok(&["snapshot-cache", "read"])["snapshot"].is_null());
    assert!(f.calls().is_empty());
    let snapshot = f.ok(&["snapshot"]);
    fs::remove_file(&f.log).unwrap();
    let result = f.cache_write(&snapshot);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(f.ok(&["snapshot-cache", "read"])["snapshot"], snapshot);
    let first = fs::metadata(f.cache_file()).unwrap();
    assert_eq!(first.permissions().mode() & 0o777, 0o600);
    assert!(f.cache_write(&snapshot).status.success());
    assert_eq!(fs::metadata(f.cache_file()).unwrap().ino(), first.ino());
    assert!(
        f.calls().is_empty(),
        "Reading/writing display cache must not touch devices"
    );
    let mut audio = snapshot["audio"].clone();
    audio["outputs"][0]["volume"] = 63.into();
    assert!(
        f.cache_write(&serde_json::json!({"audio": audio}))
            .status
            .success()
    );
    let restored = f.ok(&["snapshot-cache", "read"]);
    assert_eq!(restored["snapshot"]["audio"]["outputs"][0]["volume"], 63);
    assert_eq!(restored["snapshot"]["network"], snapshot["network"]);
}
#[test]
fn corrupt_future_and_unsafe_snapshot_files_are_ignored_and_preserved() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let snapshot = f.ok(&["snapshot"]);
    assert!(f.cache_write(&snapshot).status.success());
    let path = f.cache_file();
    for bytes in [
        b"broken".to_vec(),
        b"{\"version\":99}".to_vec(),
        vec![b' '; 1024 * 1024 + 1],
    ] {
        fs::write(&path, &bytes).unwrap();
        assert!(f.ok(&["snapshot-cache", "read"])["snapshot"].is_null());
        assert!(!f.cache_write(&snapshot).status.success());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
    fs::remove_file(&path).unwrap();
    let foreign = f.base.join("foreign");
    fs::write(&foreign, "keep").unwrap();
    symlink(&foreign, &path).unwrap();
    assert!(f.ok(&["snapshot-cache", "read"])["snapshot"].is_null());
    assert!(!f.cache_write(&snapshot).status.success());
    assert_eq!(fs::read_to_string(foreign).unwrap(), "keep");
}
#[test]
fn invalid_cached_device_values_never_replace_a_good_snapshot() {
    let f = Fixture::new();
    let snapshot = f.ok(&["snapshot"]);
    assert!(f.cache_write(&snapshot).status.success());
    let original = fs::read(f.cache_file()).unwrap();
    let mut invalid = snapshot.clone();
    invalid["audio"]["outputs"][0]["volume"] = 101.into();
    assert!(!f.cache_write(&invalid).status.success());
    invalid = snapshot.clone();
    invalid["network"]["connections"][0]["uuid"] = "--help".into();
    assert!(!f.cache_write(&invalid).status.success());
    invalid = snapshot.clone();
    invalid["audio"]["applications"][0]["serial"] = serde_json::Value::Null;
    assert!(!f.cache_write(&invalid).status.success());
    assert_eq!(fs::read(f.cache_file()).unwrap(), original);
    let mut large_network = snapshot["network"].clone();
    large_network["devices"] = serde_json::json!(vec![
        serde_json::json!({
            "name":"n".repeat(3000),"kind":"wifi","state":"connected","connection":"Example"
        });
        200
    ]);
    assert!(
        f.cache_write(&serde_json::json!({"network":large_network}))
            .status
            .success()
    );
    let retained = fs::read(f.cache_file()).unwrap();
    let mut large_audio = snapshot["audio"].clone();
    large_audio["outputs"] = serde_json::json!(vec![
        serde_json::json!({
            "name":"a".repeat(3000),"volume":50,"muted":false
        });
        200
    ]);
    assert!(
        !f.cache_write(&serde_json::json!({"audio":large_audio}))
            .status
            .success()
    );
    assert_eq!(fs::read(f.cache_file()).unwrap(), retained);
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}
#[test]
fn snapshot_handles_escaped_names_and_isolates_service_failures() {
    let f = Fixture::new();
    let value = f.ok(&["snapshot"]);
    assert_eq!(value["audio"]["outputs"][0]["volume"], 50);
    assert_eq!(value["audio"]["applications"][0]["name"], "Music");
    assert_eq!(value["audio"]["applications"][0]["serial"], "100");
    assert_eq!(value["audio"]["applications"].as_array().unwrap().len(), 2);
    assert_eq!(value["audio"]["applications"][1]["volume"], 25);
    assert_eq!(value["audio"]["applications"][1]["label"], "Music · Game");
    assert_eq!(value["audio"]["inputs"].as_array().unwrap().len(), 1);
    assert_eq!(value["network"]["connections"][0]["name"], "Office:LAN");
    assert_eq!(value["network"]["connections"][0]["active"], true);
    assert_eq!(value["network"]["devices"][0]["connection"], "Office:LAN");
    assert!(!f.calls().iter().flatten().any(|s| s.contains("password")));
    for (failed, available, unavailable) in
        [("audio", "network", "audio"), ("nmcli", "audio", "network")]
    {
        let output = f.call(&["snapshot"], Some(failed));
        assert!(output.status.success());
        let data: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(data[available]["available"], true);
        assert_eq!(data[unavailable]["available"], false);
        assert!(data[unavailable]["error"].is_string());
    }
}
#[test]
fn audio_controls_route_streams_and_reject_invalid_values() {
    let f = Fixture::new();
    f.ok(&["volume", "output", "72"]);
    f.ok(&["volume", "input", "22"]);
    f.ok(&["mute", "input", "on"]);
    for (args, expected) in [
        (
            vec!["select", "output", "speakers"],
            vec!["pactl", "move-sink-input", "42", "speakers"],
        ),
        (
            vec!["select", "input", "mic"],
            vec!["pactl", "move-source-output", "42", "mic"],
        ),
    ] {
        f.ok(&args);
        assert!(
            f.calls().iter().any(|call| call == &expected),
            "missing {expected:?}"
        );
    }
    for expected in [
        vec!["pactl", "set-default-sink", "speakers"],
        vec!["pactl", "set-default-source", "mic"],
    ] {
        assert!(f.calls().iter().any(|call| call == &expected));
    }
    f.ok(&["stream-volume", "42", "100", "37"]);
    f.ok(&["stream-volume", "43", "101", "70"]);
    let requests = || {
        fs::read_to_string(f.base.join("requests"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>()
    };
    let accepted = requests();
    assert_eq!(
        accepted,
        json!([
            {"op":"volume","kind":"output","percent":72},
            {"op":"volume","kind":"input","percent":22},
            {"op":"mute","kind":"input","enabled":true},
            {"op":"stream-volume","id":42,"serial":"100","percent":37},
            {"op":"stream-volume","id":43,"serial":"101","percent":70}
        ])
        .as_array()
        .unwrap()
        .clone()
    );
    assert!(
        !f.call(&["stream-volume", "42", "101", "37"], None)
            .status
            .success()
    );
    let before = f.calls();
    for args in [
        vec!["volume", "output", "101"],
        vec!["volume", "output", "-1"],
        vec!["volume", "output", "nan"],
        vec!["mute", "input", "toggle"],
    ] {
        assert!(!f.call(&args, None).status.success());
    }
    assert_eq!(requests(), accepted);
    assert_eq!(f.calls(), before);
    let before = f.calls().len();
    assert!(
        !f.call(&["select", "output", "--bogus"], None)
            .status
            .success()
    );
    assert!(!f.calls()[before..].iter().any(|v| {
        v.get(1)
            .is_some_and(|s| s == "set-default-sink" || s == "move-sink-input")
    }));
}
#[test]
fn network_actions_validate_identifiers_and_use_separate_arguments() {
    let f = Fixture::new();
    for args in [
        vec!["connection", "up", "12345678-abcd-1234-abcd-123456789abc"],
        vec!["wifi", "off"],
        vec!["networking", "off"],
        vec!["device", "disconnect", "enp4s0"],
    ] {
        f.ok(&args);
    }
    assert!(f.calls().iter().any(|v| v
        == &[
            "nmcli",
            "--wait",
            "10",
            "connection",
            "up",
            "uuid",
            "12345678-abcd-1234-abcd-123456789abc"
        ]));
    let before = f.calls();
    for args in [
        vec!["connection", "up", "--bogus"],
        vec!["device", "connect", "--bogus"],
        vec!["device", "connect", "eth0;reboot"],
        vec!["networking", "invalid"],
    ] {
        assert!(!f.call(&args, None).status.success());
    }
    assert_eq!(f.calls(), before);
}
#[test]
fn toggle_dispatches_once_without_style_or_preference_discovery() {
    let f = Fixture::new();
    let output = f.call(&["toggle"], None);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let calls = f.calls();
    assert!(calls.iter().all(|call| call[0] == "quickshell"));
    let last = calls.last().unwrap();
    assert_eq!(last.last().unwrap(), "toggleControlCenterFast");
    assert_eq!(calls.len(), 1);
}

#[test]
fn retired_update_check_cannot_launch_legacy_package_tools() {
    let f = Fixture::new();
    assert!(!f.call(&["check-updates"], None).status.success());
    assert!(f.calls().is_empty());
}

#[test]
fn sidebar_entry_is_presented_before_discovery_and_can_be_cancelled() {
    if !desktop_foundationctl::apps::executable("quickshell") {
        eprintln!("Quickshell unavailable; cannot exercise private QML sidebar");
        return;
    }
    let output =
        Command::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/test-control-center"))
            .env("DF_CONTROL_OPENING_TEST", "1")
            .output()
            .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn control_center_keyboard_navigation_preserves_focus_and_reveals_controls() {
    if !desktop_foundationctl::apps::executable("quickshell") {
        eprintln!("Quickshell unavailable; cannot exercise private QML keyboard input");
        return;
    }
    let output =
        Command::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/test-control-center"))
            .env("DF_CONTROL_KEYBOARD_TEST", "1")
            .output()
            .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

// The real native watch protocol against inert event-producing services.
const WATCH_FAKE: &str = r#"#!/usr/bin/python3
import json, os, pathlib, sys, time
base = pathlib.Path(os.environ['DF_CONTROL_WATCH'])
name = pathlib.Path(sys.argv[0]).name
args = sys.argv[1:]
with open(base / 'calls', 'a') as log:
    log.write(name + '\t' + '\t'.join(args) + '\n')
if args == ['monitor']:
    (base / (name + '.pid')).write_text(str(os.getpid()))
    with os.fdopen(os.open(base / (name + '.events'), os.O_RDWR)) as events:
        for event in events:
            if event.strip() == 'EXIT': sys.exit(0)
            print(event, end='', flush=True)
    sys.exit(0)
state = json.loads((base / 'live.json').read_text())
if args[-1] == 'general': print(('enabled' if state['network'] else 'disabled') + ':enabled:connected:full')
elif args[-1] == 'status': print('enp4s0:ethernet:connected:Office')
elif args[-1] == 'show': print('')
"#;

#[test]
fn live_state_updates_while_views_are_closed_without_idle_polling_and_recovers() {
    use std::{
        io::{BufRead, BufReader, Write},
        sync::mpsc,
        time::{Duration, Instant},
    };
    struct Watch(std::process::Child);
    impl Drop for Watch {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    fn wait_for(mut predicate: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(4);
        while !predicate() {
            assert!(Instant::now() < deadline, "event source timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let f = Fixture::new();
    {
        let name = "nmcli";
        fs::write(f.bin.join(name), WATCH_FAKE).unwrap();
        let path = std::ffi::CString::new(
            f.base
                .join(format!("{name}.events"))
                .as_os_str()
                .as_encoded_bytes(),
        )
        .unwrap();
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    }
    let state = |volume: u64, network: bool| {
        let pending = f.base.join("live.pending");
        fs::write(
            &pending,
            serde_json::json!({"volume":volume,"network":network}).to_string(),
        )
        .unwrap();
        fs::rename(pending, f.base.join("live.json")).unwrap();
    };
    state(27, false);
    let listener = UnixListener::bind(f.runtime.join("desktop-foundation-audio.sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    let subscribe = || {
        let mut connection = None;
        wait_for(|| {
            connection = listener.accept().ok();
            connection.is_some()
        });
        let stream = connection.unwrap().0;
        assert_eq!(request(&stream), json!({"op":"subscribe"}));
        stream
    };
    let mut child = Watch(
        f.command(&["watch"], None)
            .env("DF_CONTROL_WATCH", &f.base)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut input = child.0.stdin.take().unwrap();
    let stdout = child.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if tx
                .send(serde_json::from_str::<Value>(&line.unwrap()).unwrap())
                .is_err()
            {
                break;
            }
        }
    });
    let receive = || {
        rx.recv_timeout(Duration::from_secs(4))
            .expect("missing state event")
    };
    let mut stream = subscribe();
    writeln!(stream, "{}", audio_snapshot(27)).unwrap();
    let first = receive();
    let second = receive();
    let audio = if first.get("audio").is_some() {
        &first
    } else {
        &second
    };
    let network = if first.get("network").is_some() {
        &first
    } else {
        &second
    };
    assert_eq!(audio["audio"]["outputs"][0]["volume"], 27);
    assert_eq!(network["network"]["enabled"], false);
    wait_for(|| f.base.join("nmcli.pid").exists());
    let event = |name: &str, text: &str| {
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(f.base.join(format!("{name}.events")))
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    };
    std::thread::sleep(Duration::from_millis(80));
    let calls = f.calls();
    std::thread::sleep(Duration::from_millis(180));
    assert_eq!(f.calls(), calls, "idle watch must not query devices");
    state(63, true);
    let volume =
        json!({"audioVolume":{"kind":"output","id":1,"level":63,"muted":false,"show":true}});
    writeln!(stream, "{volume}").unwrap();
    assert_eq!(receive()["audioVolume"], volume["audioVolume"]);
    assert_eq!(f.calls(), calls);
    event("nmcli", "enp4s0: connected\n");
    assert_eq!(receive()["network"]["enabled"], true);
    input.write_all(b"{\"audio_epoch\":1}\n").unwrap();
    drop(stream);
    assert_eq!(receive()["audio"]["available"], false);
    let mut replacement = subscribe();
    writeln!(replacement, "{}", audio_snapshot(81)).unwrap();
    let fresh = receive();
    assert_eq!(fresh["audio_epoch"], 1);
    assert_eq!(fresh["audio"]["outputs"][0]["volume"], 81);
    let pid: i32 = fs::read_to_string(f.base.join("nmcli.pid"))
        .unwrap()
        .parse()
        .unwrap();
    drop(input); // Shell teardown, no detached subscriptions left behind.
    wait_for(|| child.0.try_wait().unwrap().is_some());
    assert!(child.0.wait().unwrap().success());
    reader.join().unwrap();
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "monitor child leaked");
    replacement
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    assert_eq!(std::io::Read::read(&mut replacement, &mut [0]).unwrap(), 0);
}
