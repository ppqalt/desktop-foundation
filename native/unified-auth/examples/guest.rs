//! Test only. PID 1 inside the diskless tests/boot guest.
use df_unified_auth::{Binding, Secret, Ticket};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};
fn mount(source: &str, target: &str, kind: &str, flags: libc::c_ulong) {
    let c = |s: &str| std::ffi::CString::new(s).unwrap();
    // SAFETY: strings live through the syscall. Only in the isolated guest.
    assert_eq!(
        unsafe {
            libc::mount(
                c(source).as_ptr(),
                c(target).as_ptr(),
                c(kind).as_ptr(),
                flags,
                std::ptr::null(),
            )
        },
        0,
        "mount {target}: {}",
        std::io::Error::last_os_error()
    );
}
fn binding() -> Binding {
    let output = Command::new("/bin/cryptsetup")
        .args(["luksUUID", "/dev/loop0"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Binding::current(1000, 0, std::str::from_utf8(&output.stdout).unwrap()).unwrap()
}
fn run(cmd: &str, args: &[&str]) {
    assert!(
        Command::new(cmd).args(args).status().unwrap().success(),
        "{cmd}"
    );
}
fn main() {
    assert_eq!(std::process::id(), 1);
    assert!(
        fs::read_to_string("/proc/cmdline")
            .unwrap()
            .split_whitespace()
            .any(|a| a == "df_fixture=1")
    );
    let b = binding();
    assert_eq!(
        fs::read_to_string("/sys/block/loop0/loop/backing_file")
            .unwrap()
            .trim(),
        "/disk"
    );
    let recovery = fs::read_to_string("/proc/cmdline")
        .unwrap()
        .split_whitespace()
        .any(|a| a == "df_recovery=1");
    let open = |pw: &[u8], slot: u8| {
        let mut child = Command::new("/bin/cryptsetup")
            .args([
                "open",
                "--type",
                "luks2",
                "--key-slot",
                &slot.to_string(),
                "--key-file",
                "-",
                "/dev/loop0",
                "df-test",
            ])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(pw).unwrap();
        child.wait().unwrap().success()
    };
    let ticket = if recovery {
        assert!(
            Ticket::interactive(
                b,
                Secret::take(&mut b"fixture-recovery".to_vec()).unwrap(),
                open
            )
            .is_err()
        );
        assert!(open(b"fixture-recovery", 1));
        None
    } else {
        Some(
            Ticket::interactive(
                b,
                Secret::take(&mut b"fixture-pass".to_vec()).unwrap(),
                open,
            )
            .unwrap(),
        )
    };
    println!("DF guest: encrypted volume opened");
    run("/bin/mkfs.ext4", &["-q", "-F", "/dev/mapper/df-test"]);
    mount("/dev/mapper/df-test", "/new", "ext4", 0);
    run(
        "/bin/busybox",
        &[
            "cp", "-a", "/bin", "/lib", "/lib64", "/etc", "/usr", "/new/",
        ],
    );
    for name in ["proc", "sys", "dev", "run"] {
        fs::create_dir(format!("/new/{name}")).unwrap();
        mount(
            &format!("/{name}"),
            &format!("/new/{name}"),
            "",
            if name == "sys" {
                libc::MS_BIND
            } else {
                libc::MS_MOVE
            },
        );
    }
    std::env::set_current_dir("/new").unwrap();
    mount(".", "/", "", libc::MS_MOVE);
    // SAFETY: use the new root already selected as cwd.
    assert_eq!(unsafe { libc::chroot(c".".as_ptr()) }, 0);
    std::env::set_current_dir("/").unwrap();
    assert!(!std::path::Path::new("/init").exists());
    if let Some(ticket) = ticket {
        ticket
            .authenticate_helper(binding(), Command::new("/bin/pam"))
            .unwrap();
        println!("DF guest: encrypted root transition and PAM passed");
    } else {
        let mut pam = Command::new("/bin/pam")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        pam.stdin
            .take()
            .unwrap()
            .write_all(b"fixture-pass")
            .unwrap();
        assert!(pam.wait().unwrap().success());
        println!("DF guest: recovery required independent PAM login");
    }
    // SAFETY: guest PID 1 only.
    unsafe {
        libc::sync();
        libc::reboot(libc::RB_POWER_OFF);
    }
}
