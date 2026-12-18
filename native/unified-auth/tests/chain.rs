use df_unified_auth::{Binding, Secret, Ticket, enrollment, wrap};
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
    let uid = unsafe { libc::getuid() };
    let base = std::env::var("DF_FIXTURE").unwrap();
    let pam = |policy: &str| {
        let mut cmd = Command::new("/usr/bin/bwrap");
        cmd.args([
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
            &format!("{base}/{policy}"),
            "/etc",
            "--ro-bind",
            &format!("{base}/pam_df_trial.so"),
            "/pam_df_trial.so",
            "--ro-bind",
            &format!("{base}/pam"),
            "/pam",
            "/pam",
        ]);
        cmd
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
        Binding::current(uid, 0, std::str::from_utf8(&output.stdout).unwrap()).unwrap()
    };
    assert!(!send(&mut pam("etc"), b"invalid-fixture"));
    assert!(!send(&mut pam("etc"), b"fixture-pass\nextra"));
    for policy in ["account", "session"] {
        assert!(!send(&mut pam(policy), b"fixture-pass"));
    }
    assert!(send(&mut pam("etc"), b"fixture-pass"));
    assert!(!disk(b"invalid-fixture", 0));
    assert!(disk(b"recovery-fixture", 1));
    assert!(Ticket::interactive(binding(), secret(b"recovery-fixture"), disk).is_err());
    enrollment::create(
        &std::fs::File::open(&base).unwrap(),
        uid,
        &secret(b"fixture-pass"),
        &secret(b"fixture-keyring"),
    )
    .unwrap();
    // Take the edited fixture input from the same scene as the lock and greeter.
    // No display, session bus, user files or block devices enter this namespace.
    let mut scene = Command::new("/usr/bin/bwrap")
        .args([
            "--unshare-all",
            "--die-with-parent",
            "--ro-bind",
            &format!("{base}/scene-root"),
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--tmpfs",
            "/tmp",
            "--clearenv",
            "--setenv",
            "HOME",
            "/tmp",
            "--setenv",
            "DF_TEST_CHAIN",
            "1",
            "--setenv",
            "QT_QPA_PLATFORM",
            "offscreen",
            "--setenv",
            "QT_QUICK_BACKEND",
            "software",
            "--setenv",
            "QSG_RENDER_LOOP",
            "basic",
            "/scene/probe",
        ])
        .output()
        .unwrap();
    assert!(scene.status.success(), "Shared authentication scene failed");
    let input = Secret::take(&mut scene.stdout).unwrap();
    let ticket = Ticket::interactive(binding(), input, disk).unwrap();
    let login = ticket.authenticate_helper(binding(), pam("etc")).unwrap();
    let key = enrollment::unlock(&std::fs::File::open(&base).unwrap(), login).unwrap();
    if std::env::var_os("DF_TEST_SYSTEMD").is_some() {
        let encrypted = key.systemd_credential().unwrap();
        std::fs::File::create_new(format!("{base}/credential.enc"))
            .unwrap()
            .write_all(&encrypted)
            .unwrap();
        return;
    }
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

#[test]
fn private_enrollment_survives_reopen_and_rejects_replacement() {
    use std::{
        fs::{self, DirBuilder, File, Permissions},
        os::unix::fs::{DirBuilderExt, PermissionsExt, symlink},
    };
    let base = std::env::temp_dir().join(format!("df-enroll-{}", std::process::id()));
    DirBuilder::new().mode(0o700).create(&base).unwrap();
    let dir = File::open(&base).unwrap();
    let create = || enrollment::create(&dir, B.uid, &secret(b"fixture"), &secret(b"independent"));
    let unlock = || {
        enrollment::unlock(
            &File::open(&base).unwrap(),
            Ticket::interactive(B, secret(b"fixture"), |_, _| true)
                .unwrap()
                .authenticate(B, |_| true)
                .unwrap(),
        )
    };
    let record = base.join("keyring.df");
    let denied =
        enrollment::create(&dir, B.uid, &secret(b"fixture"), &secret(b"fixture")).unwrap_err();
    assert!(
        denied
            .to_string()
            .contains("matches the LUKS2/account password")
    );
    assert!(!denied.to_string().contains("fixture"));
    let invalid =
        enrollment::create(&dir, 0, &secret(b"fixture"), &secret(b"independent")).unwrap_err();
    assert!(invalid.to_string().contains("Invalid enrollment UID"));
    assert!(!record.exists());
    create().unwrap();
    let original = fs::read(&record).unwrap();
    assert_eq!(
        create().unwrap_err().kind(),
        std::io::ErrorKind::AlreadyExists
    );
    assert_eq!(original, fs::read(&record).unwrap());
    assert!(unlock().is_ok());
    fs::set_permissions(&record, Permissions::from_mode(0o644)).unwrap();
    assert!(unlock().is_err());
    fs::set_permissions(&record, Permissions::from_mode(0o600)).unwrap();
    fs::rename(&record, base.join("other")).unwrap();
    symlink("other", &record).unwrap();
    assert!(unlock().is_err());
    fs::set_permissions(&base, Permissions::from_mode(0o755)).unwrap();
    assert!(create().is_err());
    fs::remove_dir_all(base).unwrap();
}
