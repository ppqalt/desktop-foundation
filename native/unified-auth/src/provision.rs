//! Interactive, non-mutating checks before creating the trial-only envelope.
use crate::{Binding, Secret, enrollment};
use std::{
    ffi::{CString, c_int, c_void},
    fs::File,
    io::{self, Read, Write},
    process::{Command, Stdio},
};

fn fail(msg: &str) -> io::Error {
    io::Error::other(msg)
}
fn receive(command: &mut Command) -> io::Result<Secret> {
    let mut buffer = Secret::allocate(4096).map_err(|_| fail("Cannot lock credential buffer"))?;
    let mut child = command.env_clear().stdout(Stdio::piped()).spawn()?;
    // SAFETY: exclusively borrowed locked page. No buffering of secret bytes on the heap.
    let bytes = unsafe { std::slice::from_raw_parts_mut(buffer.ptr.as_ptr(), 4096) };
    let mut pipe = child.stdout.take().unwrap();
    let mut used = 0;
    let read = loop {
        if used == bytes.len() {
            break Err(fail("Credential too long"));
        }
        match pipe.read(&mut bytes[used..]) {
            Ok(0) => break Ok(()),
            Ok(n) => used += n,
            Err(e) => break Err(e),
        }
    };
    drop(pipe);
    let status = child.wait()?;
    read?;
    if !status.success() || used == 0 || bytes[..used].contains(&0) {
        return Err(fail("Missing or invalid credential"));
    }
    buffer.len = used;
    Ok(buffer)
}

#[repr(C)]
struct Message {
    style: c_int,
    text: *const i8,
}
#[repr(C)]
struct Response {
    text: *mut i8,
    code: c_int,
}
#[repr(C)]
struct Conversation {
    respond: unsafe extern "C" fn(
        c_int,
        *const *const Message,
        *mut *mut Response,
        *mut c_void,
    ) -> c_int,
    data: *mut c_void,
}
struct Attempt<'a> {
    secret: &'a Secret,
    used: bool,
}
#[link(name = "pam")]
unsafe extern "C" {
    fn pam_start(
        service: *const i8,
        user: *const i8,
        conv: *const Conversation,
        p: *mut *mut c_void,
    ) -> c_int;
    fn pam_authenticate(p: *mut c_void, flags: c_int) -> c_int;
    fn pam_acct_mgmt(p: *mut c_void, flags: c_int) -> c_int;
    fn pam_end(p: *mut c_void, status: c_int) -> c_int;
}
unsafe extern "C" fn respond(
    n: c_int,
    msg: *const *const Message,
    out: *mut *mut Response,
    data: *mut c_void,
) -> c_int {
    // SAFETY: libpam calls synchronously with a borrowed conversation and owns
    // both calloc allocations after a successful response.
    unsafe {
        if n != 1
            || msg.is_null()
            || (*msg).is_null()
            || out.is_null()
            || data.is_null()
            || (**msg).style != 1
        {
            return 19;
        }
        let attempt = &mut *data.cast::<Attempt>();
        if attempt.used {
            return 19;
        }
        attempt.used = true;
        let reply = libc::calloc(1, std::mem::size_of::<Response>()).cast::<Response>();
        if reply.is_null() {
            return 5;
        }
        let s = attempt.secret;
        (*reply).text = libc::calloc(1, s.len + 1).cast();
        if (*reply).text.is_null() {
            libc::free(reply.cast());
            return 5;
        }
        std::ptr::copy_nonoverlapping(s.ptr.as_ptr(), (*reply).text.cast(), s.len);
        *out = reply;
        0
    }
}
fn account(user: &str, secret: &Secret) -> io::Result<()> {
    let user = CString::new(user)?;
    let mut attempt = Attempt {
        secret,
        used: false,
    };
    let conv = Conversation {
        respond,
        data: std::ptr::from_mut(&mut attempt).cast(),
    };
    let mut p = std::ptr::null_mut();
    // SAFETY: all conversation state stays alive until pam_end. Never open a session.
    unsafe {
        if pam_start(c"greetd".as_ptr(), user.as_ptr(), &conv, &mut p) != 0 {
            return Err(fail("PAM unavailable"));
        }
        let mut rc = pam_authenticate(p, 1);
        if rc == 0 {
            rc = pam_acct_mgmt(p, 0);
        }
        if pam_end(p, rc) != 0 || rc != 0 || !attempt.used {
            return Err(fail("Existing greetd PAM login/account check failed"));
        }
    }
    Ok(())
}
// Discard typeahead from the build before displaying each hidden prompt.
// Never filter or normalize bytes entered in response to the prompt.
fn clear_input(tty: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: the borrowed descriptor stays open throughout the call.
    if unsafe { libc::tcflush(tty.as_raw_fd(), libc::TCIFLUSH) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn verified_password(
    mut ask: impl FnMut() -> io::Result<Secret>,
    mut check: impl FnMut(&Secret) -> io::Result<bool>,
) -> io::Result<Secret> {
    for attempt in 1..=3 {
        let password = ask()?;
        if check(&password)? {
            return Ok(password);
        }
        if attempt < 3 {
            eprintln!(
                "Disk passphrase rejected. Retrying without rebuilding ({attempt}/3 attempts used)."
            );
        }
    }
    Err(fail(
        "Selected LUKS2 slot did not unlock after three attempts",
    ))
}

fn test_slot(password: &Secret, slot: u8, volume: &str) -> io::Result<bool> {
    let mut check = Command::new("/usr/bin/cryptsetup")
        .env_clear()
        .args([
            "open",
            "--type",
            "luks2",
            "--test-passphrase",
            "--key-slot",
            &slot.to_string(),
            "--key-file",
            "-",
            &format!("/dev/disk/by-uuid/{volume}"),
        ])
        .stdin(Stdio::piped())
        .spawn()?;
    let sent = check.stdin.take().unwrap().write_all(password.bytes());
    let status = check.wait()?;
    sent?;
    match status.code() {
        Some(0) => Ok(true),
        Some(2) => Ok(false),
        _ => Err(fail("cryptsetup could not test the selected LUKS2 slot")),
    }
}

pub fn provision(user: &str, uid: u32, volume: &str, slot: u8, dir: &File) -> io::Result<()> {
    // SAFETY: process-local UID and dump policy.
    if unsafe {
        libc::getuid() != 0 || libc::geteuid() != 0 || libc::prctl(libc::PR_SET_DUMPABLE, 0) != 0
    } || uid == 0
        || slot >= 32
    {
        return Err(fail("Invalid enrollment context"));
    }
    let binding = Binding::current(uid, slot, volume).map_err(|_| fail("Invalid root binding"))?;
    if binding.matches_running_root() != Ok(true) {
        return Err(fail("Running LUKS2 root mismatch"));
    }
    let login = receive(Command::new("/usr/bin/systemd-creds").args([
        "decrypt",
        &format!("--uid={uid}"),
        "--name=oo7.keyring-encryption-password",
        "-",
        "-",
    ]))?;
    let password = verified_password(
        || {
            let tty = File::open("/dev/tty")?;
            clear_input(&tty)?;
            receive(
                Command::new("/usr/bin/systemd-ask-password")
                    .args(["-n", "--echo=no", "Shared LUKS2 and account password:"])
                    .stdin(tty),
            )
        },
        |password| test_slot(password, slot, volume),
    )?;
    account(user, &password)?;
    enrollment::create(dir, uid, &password, &login).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("LUKS2 slot and PAM verified. Keyring enrollment failed. {e}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::DirBuilderExt};

    #[test]
    fn discards_queued_arrow_before_prompt() {
        use std::os::fd::FromRawFd;
        let (mut master, mut slave) = (-1, -1);
        // SAFETY: openpty initializes both descriptors. Each is owned once.
        let (mut writer, mut reader) = unsafe {
            assert_eq!(
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    std::ptr::null()
                ),
                0
            );
            (File::from_raw_fd(master), File::from_raw_fd(slave))
        };
        writer.write_all(b"\x1b[C").unwrap();
        clear_input(&reader).unwrap();
        writer.write_all(b"ok\n").unwrap();
        let mut bytes = [0; 8];
        let n = reader.read(&mut bytes).unwrap();
        assert_eq!(&bytes[..n], b"ok\n");
    }

    #[test]
    fn retry_only_rejected_disk_input() {
        let mut calls = 0;
        let mut ask = || {
            calls += 1;
            Ok(Secret::take(&mut b"fixture".to_vec()).unwrap())
        };
        let mut checks = 0;
        assert!(
            verified_password(&mut ask, |_| {
                checks += 1;
                Ok(checks == 2)
            })
            .is_ok()
        );
        assert!(verified_password(&mut ask, |_| Ok(false)).is_err());
        assert!(verified_password(&mut ask, |_| Err(fail("device error"))).is_err());
        assert_eq!(calls, 6);
    }

    #[test]
    fn bounded_secret_input() {
        let mut good = Command::new("/usr/bin/printf");
        assert_eq!(receive(good.arg("fixture")).unwrap().bytes(), b"fixture");
        for bad in ["", "a\\0b", "%4096s"] {
            assert!(receive(Command::new("/usr/bin/printf").arg(bad)).is_err());
        }
        assert!(receive(&mut Command::new("/usr/bin/false")).is_err());
    }

    #[test]
    fn isolated_account_check() {
        const SERVICE: &str = "/etc/pam.d/greetd";
        const POLICY: &str = "auth required pam_unix.so nodelay\naccount required pam_unix.so\n";
        if std::env::current_exe().unwrap() == std::path::Path::new("/test") {
            // Guard against accidental execution on the live authentication stack.
            let policy = fs::read_to_string(SERVICE).unwrap();
            assert!(
                policy == POLICY || policy == format!("{POLICY}account required pam_deny.so\n")
            );
            assert_eq!(
                fs::read_to_string("/etc/passwd").unwrap(),
                "df-test:x:1000:1000::/:/bin/sh\n"
            );
            let secret = |s: &str| Secret::take(&mut s.as_bytes().to_vec()).unwrap();
            assert!(account("df-test", &secret("wrong")).is_err());
            assert_eq!(
                account("df-test", &secret("fixture")).is_ok(),
                policy == POLICY
            );
            return;
        }
        let base = std::env::temp_dir().join(format!("df-provision-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&base).unwrap();
        fs::create_dir(base.join("pam.d")).unwrap();
        fs::write(base.join("passwd"), "df-test:x:1000:1000::/:/bin/sh\n").unwrap();
        let hash = Command::new("/usr/bin/openssl")
            .args(["passwd", "-6", "fixture"])
            .output()
            .unwrap();
        assert!(hash.status.success());
        fs::write(
            base.join("shadow"),
            format!(
                "df-test:{}:19000:0:99999:7:::\n",
                String::from_utf8(hash.stdout).unwrap().trim()
            ),
        )
        .unwrap();
        for suffix in ["", "account required pam_deny.so\n"] {
            fs::write(base.join("pam.d/greetd"), format!("{POLICY}{suffix}")).unwrap();
            assert!(
                Command::new("/usr/bin/bwrap")
                    .args([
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
                        "--ro-bind"
                    ])
                    .arg(&base)
                    .args(["/etc", "--ro-bind"])
                    .arg(std::env::current_exe().unwrap())
                    .args([
                        "/test",
                        "--clearenv",
                        "/test",
                        "--exact",
                        "provision::tests::isolated_account_check"
                    ])
                    .status()
                    .unwrap()
                    .success()
            );
        }
        fs::remove_dir_all(base).unwrap();
    }
}
