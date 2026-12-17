use df_unified_auth::{Binding, Secret, Ticket, wrap};
use std::{
    io::Write,
    process::{Command, Stdio},
    time::Duration,
};
const B: Binding = Binding {
    uid: 1000,
    slot: 0,
    volume: [1; 16],
    boot: [2; 16],
};
fn secret(value: &[u8]) -> Secret {
    let mut input = value.to_vec();
    let result = Secret::take(&mut input).unwrap();
    assert!(input.iter().all(|b| *b == 0));
    result
}
#[test]
fn closed_on_wrong_account_boot_volume_or_policy() {
    for mismatch in [
        Binding { uid: 1001, ..B },
        Binding { slot: 1, ..B },
        Binding { boot: [3; 16], ..B },
        Binding {
            volume: [3; 16],
            ..B
        },
    ] {
        let t = Ticket::interactive(B, secret(b"fixture"), |_, _| true).unwrap();
        assert!(
            t.authenticate(mismatch, |_| panic!("unexpected PAM attempt"))
                .is_err()
        );
    }
    assert!(Ticket::interactive(B, secret(b"fixture"), |_, _| false).is_err());
    assert!(
        Ticket::interactive(B, secret(b"fixture"), |_, _| true)
            .unwrap()
            .authenticate(B, |_| false)
            .is_err()
    );
    assert!(wrap(B.uid, &secret(b"same"), &secret(b"same")).is_err());
}
#[test]
fn authenticated_binding_and_corruption() {
    let blob = wrap(B.uid, &secret(b"fixture"), &secret(b"independent")).unwrap();
    let validate = |pw: &[u8], b: Binding, data: &[u8]| {
        Ticket::interactive(b, secret(pw), |_, _| true)
            .unwrap()
            .authenticate(b, |_| true)
            .unwrap()
            .keyring(data)
    };
    assert!(validate(b"fixture", B, &blob).is_ok());
    assert!(validate(b"changed", B, &blob).is_err());
    let mut bad = blob.clone();
    *bad.last_mut().unwrap() ^= 1;
    assert!(validate(b"fixture", B, &bad).is_err());
    let uid = 1001u32;
    bad = blob.clone();
    bad[4..8].copy_from_slice(&uid.to_le_bytes());
    assert!(validate(b"fixture", Binding { uid, ..B }, &bad).is_err());
    assert!(validate(b"fixture", B, &blob[..20]).is_err());
}
fn send(cmd: &mut Command, bytes: &[u8]) -> bool {
    let mut child = cmd.stdin(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    child.wait().unwrap().success()
}
#[test]
#[ignore = "run via tests/isolated"]
fn isolated_chain() {
    let base = std::env::var("DF_FIXTURE").unwrap();
    let pam = |pw: &[u8]| {
        send(
            Command::new("bwrap").args([
                "--unshare-all",
                "--die-with-parent",
                "--uid",
                "0",
                "--gid",
                "0",
                "--ro-bind",
                "/usr",
                "/usr",
                "--symlink",
                "usr/lib",
                "/lib",
                "--symlink",
                "usr/lib",
                "/lib64",
                "--dev",
                "/dev",
                "--proc",
                "/proc",
                "--ro-bind",
                &format!("{base}/etc"),
                "/etc",
                "--ro-bind",
                &format!("{base}/pam"),
                "/pam",
                "/pam",
            ]),
            pw,
        )
    };
    let disk = |pw: &[u8], slot: u8| {
        send(
            Command::new("cryptsetup").args([
                "open",
                "--type",
                "luks2",
                "--test-passphrase",
                "--key-slot",
                &slot.to_string(),
                "--key-file",
                "-",
                &format!("{base}/disk"),
            ]),
            pw,
        )
    };
    let binding = || {
        let output = Command::new("cryptsetup")
            .args(["luksUUID", &format!("{base}/disk")])
            .output()
            .unwrap();
        assert!(output.status.success());
        Binding::current(1000, 0, std::str::from_utf8(&output.stdout).unwrap()).unwrap()
    };
    assert!(!pam(b"invalid-fixture"));
    assert!(!disk(b"invalid-fixture", 0));
    assert!(disk(b"recovery-fixture", 1));
    assert!(Ticket::interactive(binding(), secret(b"recovery-fixture"), disk).is_err());
    let wrapped = wrap(B.uid, &secret(b"fixture-pass"), &secret(b"fixture-keyring")).unwrap();
    let ticket = Ticket::interactive(binding(), secret(b"fixture-pass"), disk).unwrap();
    let login = ticket.authenticate(binding(), pam).unwrap();
    let key = login.keyring(&wrapped).unwrap();
    let mut daemon = Command::new("/usr/lib/oo7-daemon")
        .arg("--login")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    key.deliver(daemon.stdin.take().unwrap()).unwrap();
    for _ in 0..80 {
        if Command::new("busctl")
            .args(["--user", "status", "org.freedesktop.secrets"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let output = Command::new("timeout")
        .args(["5", "secret-tool", "lookup", "df", "unified"])
        .output()
        .unwrap();
    let _ = daemon.kill();
    let _ = daemon.wait();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"fixture-item");
}
