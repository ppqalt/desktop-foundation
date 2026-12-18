//! Secret-free greetd/PAM readiness gate for the packaged oo7 user service.
//!
//! The native PAM module still owns authentication-token capture and delivery.
//! This helper neither reads stdin nor connects to oo7's password socket.
use crate::{Result, invalid, process};
use std::{
    ffi::{CStr, CString, OsStr, OsString},
    fs,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt},
    },
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

const DEADLINE: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(25);
const FIRST_WAIT: Duration = Duration::from_secs(2);
const SYSTEMCTL_LIMIT: Duration = Duration::from_secs(3);
const SERVICE: &str = "oo7-daemon.service";

pub const GRAPHICAL_PROMPTER: &str =
    "/usr/share/dbus-1/services/org.gnome.keyring.SystemPrompter.service";

const PROMPT_PACKAGE: &str = "desktop-foundation-oo7-prompt-fix";
const PROMPT_VERSION: &str = "0.7.3-1";

fn package_version(args: &[&str], name: &str) -> Result<Option<String>> {
    let output = std::process::Command::new("pacman").args(args).output()?;
    if !output.status.success() {
        return Ok(None);
    }
    let text = std::str::from_utf8(&output.stdout)
        .map_err(|_| invalid("Invalid keyring package metadata"))?;
    let (actual, version) = text
        .trim()
        .split_once(' ')
        .ok_or_else(|| invalid("Missing keyring package metadata"))?;
    if actual != name || version.contains(char::is_whitespace) {
        return Err(invalid("Unexpected keyring package metadata"));
    }
    Ok(Some(version.into()))
}

pub fn ensure_prompt_fix(root: &Path) -> Result<()> {
    let recipe = root.join("patches/oo7");
    if !recipe.join("PKGBUILD").is_file() {
        return Ok(());
    }
    if !package_version(&["-Q", "oo7"], "oo7")?.is_some_and(|version| version.starts_with("0.7.3-"))
        || package_version(&["-Q", PROMPT_PACKAGE], PROMPT_PACKAGE)?.as_deref()
            == Some(PROMPT_VERSION)
    {
        return Ok(());
    }
    let build =
        crate::state::xdg("XDG_CACHE_HOME", ".cache")?.join("desktop-foundation/oo7-package");
    crate::state::private_directory(&build)?;
    let _guard = crate::state::lock(&build.join("lock"), Duration::from_secs(5))?;
    for asset in [
        "PKGBUILD",
        "prompt.patch",
        "daemon-dispatch",
        "40-desktop-foundation.conf",
    ] {
        crate::state::atomic(&build.join(asset), &fs::read(recipe.join(asset))?, 0o600)?;
    }
    let makepkg = || {
        let mut command = std::process::Command::new("makepkg");
        command
            .current_dir(&build)
            .env("PKGDEST", &build)
            .env("BUILDDIR", &build);
        command
    };
    let status = makepkg()
        .args(["--force", "--cleanbuild", "--clean"])
        .status()?;
    if !status.success() {
        return Err(invalid(format!(
            "Building the oo7 prompt backport failed ({status})"
        )));
    }
    let candidate = makepkg().arg("--packagelist").output()?;
    let archive = std::str::from_utf8(&candidate.stdout)
        .map_err(|_| invalid("Invalid oo7 package archive path"))?
        .trim();
    if !candidate.status.success()
        || Path::new(archive).parent() != Some(build.as_path())
        || package_version(&["-Qp", archive], PROMPT_PACKAGE)?.as_deref() != Some(PROMPT_VERSION)
    {
        return Err(invalid("Expected the DF oo7 prompt backport package"));
    }
    let status = std::process::Command::new("sudo")
        .args(["/usr/bin/pacman", "-U", "--", archive])
        .status()?;
    if !status.success() {
        return Err(invalid(format!(
            "Installing the oo7 prompt backport failed ({status})"
        )));
    }
    let _ = std::process::Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .status();
    println!("The oo7 unlock prompt fix will take effect the next time the service starts.");
    Ok(())
}

fn session_bus(args: &[&str]) -> Result<String> {
    let command = ["/usr/bin/busctl", "--user", "--timeout=5s"]
        .into_iter()
        .chain(args.iter().copied())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let output = process::checked(&command, None, Duration::from_secs(6), true)?;
    Ok(String::from_utf8_lossy(&output.stdout).trim().into())
}

pub fn default_collection_locked() -> Result<bool> {
    match session_bus(&[
        "get-property",
        "org.freedesktop.secrets",
        "/org/freedesktop/secrets/aliases/default",
        "org.freedesktop.Secret.Collection",
        "Locked",
    ])?
    .as_str()
    {
        "b true" => Ok(true),
        "b false" => Ok(false),
        _ => Err(invalid(
            "Secret Service returned an invalid default collection status",
        )),
    }
}

fn unlock_error(stderr: &str) -> &'static str {
    if stderr.lines().any(|line| {
        line.contains("org.freedesktop.DBus.Error.UnknownObject")
            && line.contains("/org/freedesktop/secrets/prompt/")
    }) {
        return "Secret Service returned an expired unlock prompt. With packaged oo7, close apps using the keyring, restart oo7-daemon.service in your user session, then retry. Your encrypted keyring stays in place.";
    }
    "Keyring unlock did not finish. Use the existing keyring password and check that the password dialog is available."
}

#[cfg(test)]
#[test]
fn expired_prompt_is_distinguished_from_a_dismissal_or_missing_collection() {
    let stale = "Error: service error org.freedesktop.DBus.Error.UnknownObject: Unknown object '/org/freedesktop/secrets/prompt/p0'";
    let missing =
        "org.freedesktop.DBus.Error.UnknownObject: /org/freedesktop/secrets/aliases/default";
    assert!(unlock_error(stale).contains("expired unlock prompt"));
    assert!(!unlock_error(missing).contains("expired unlock prompt"));
    assert!(!unlock_error("Error: Prompt was dismissed").contains("expired unlock prompt"));
}

fn preserve_login(directory: &Path) -> Result<PathBuf> {
    let owner = unsafe { libc::geteuid() };
    let private = |path: &Path, directory: bool| -> Result<()> {
        let metadata = fs::symlink_metadata(path)?;
        if metadata.uid() != owner
            || metadata.mode() & 0o077 != 0
            || if directory {
                !metadata.is_dir()
            } else {
                !metadata.is_file()
            }
        {
            return Err(invalid(format!(
                "Expected private, user-owned keyring path: {}",
                path.display()
            )));
        }
        Ok(())
    };
    private(directory, true)?;
    let v1 = directory.join("v1");
    private(&v1, true)?;
    if [
        directory.join("login.keyring"),
        directory.join("default.keyring"),
        v1.join("default.keyring"),
    ]
    .iter()
    .any(|path| fs::symlink_metadata(path).is_ok())
    {
        return Err(invalid(
            "A legacy login keyring also exists. Preserve it in place and use its original password.",
        ));
    }
    let login = v1.join("login.keyring");
    private(&login, false)?;
    let recovery = directory.join("recovery");
    match fs::DirBuilder::new().mode(0o700).create(&recovery) {
        Ok(()) => fs::File::open(directory)?.sync_all()?,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(error) => return Err(error.into()),
    }
    private(&recovery, true)?;
    // Secret Service searches all active collections. Keep the preserved file
    // out of oo7's discovery directories so clients can use the new Login.
    let archived = recovery.join("login.keyring");
    let from =
        CString::new(login.as_os_str().as_bytes()).map_err(|error| invalid(error.to_string()))?;
    let to = CString::new(archived.as_os_str().as_bytes())
        .map_err(|error| invalid(error.to_string()))?;
    // An atomic rename retains the original file and refuses to replace an archive.
    if unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    fs::File::open(v1)?.sync_all()?;
    fs::File::open(recovery)?.sync_all()?;
    Ok(archived)
}

#[path = "keyring_enrollment.rs"]
mod enrollment;

pub fn run(args: &[String]) -> Result<()> {
    match args {
        [action] if action == "enroll" => enrollment::enroll(),
        [action] if action == "trial-credential" => enrollment::prepare(true),
        [action] if action == "verify-enrollment" => enrollment::verify(),
        [action] if action == "status" => {
            println!(
                "{}",
                if default_collection_locked()? {
                    "Locked"
                } else {
                    "Unlocked"
                }
            );
            Ok(())
        }
        [action] if action == "unlock" => {
            if unsafe { libc::geteuid() } == 0 {
                return Err(invalid("Run keyring unlock as the desktop user"));
            }
            if !default_collection_locked()? {
                println!("The default keyring is already unlocked.");
                return Ok(());
            }
            let graphical = ["WAYLAND_DISPLAY", "DISPLAY"]
                .iter()
                .any(|key| std::env::var_os(key).is_some_and(|display| !display.is_empty()));
            if graphical {
                // In a graphical logind session oo7 selects GCR even for oo7-cli.
                // Activate it explicitly so a missing/broken prompter fails with a
                // diagnostic instead of leaving the Secret Service prompt pending.
                session_bus(&[
                    "call", "org.freedesktop.DBus", "/org/freedesktop/DBus",
                    "org.freedesktop.DBus", "StartServiceByName", "su",
                    "org.gnome.keyring.SystemPrompter", "0",
                ]).map_err(|error| invalid(format!(
                    "Cannot start the keyring password dialog. Check the gcr package and log into Niri: {error}"
                )))?;
            }
            let output = std::process::Command::new("/usr/bin/timeout")
                .args(["--foreground", "120s", "/usr/bin/oo7-cli", "unlock"])
                .stdin(std::process::Stdio::inherit())
                .stdout(std::process::Stdio::inherit())
                // A terminal prompter needs to write to the terminal directly.
                .stderr(if graphical {
                    std::process::Stdio::piped()
                } else {
                    std::process::Stdio::inherit()
                })
                .output()?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                eprint!("{stderr}");
                return Err(invalid(unlock_error(&stderr)));
            }
            if default_collection_locked()? {
                return Err(invalid("The default keyring is still locked."));
            }
            println!("The default keyring is unlocked.");
            Ok(())
        }
        [action] if action == "preserve-locked-login" => {
            if unsafe { libc::geteuid() } == 0 {
                return Err(invalid("Run keyring recovery as the desktop user"));
            }
            // Require a runtime mask so new requests cannot activate the package
            // while its on-disk files are being renamed. Never stop a provider here.
            let args = [
                "systemctl",
                "--user",
                "show",
                "--property=UnitFileState",
                "--property=ActiveState",
                "--value",
                SERVICE,
            ]
            .map(str::to_owned);
            let unit = process::checked(&args, None, SYSTEMCTL_LIMIT, true)?;
            let state = String::from_utf8_lossy(&unit.stdout);
            let states = state.split_whitespace().collect::<Vec<_>>();
            if states.len() != 2
                || !states.contains(&"masked-runtime")
                || !states.contains(&"inactive")
            {
                return Err(invalid(
                    "Stop oo7 and temporarily mask it before preserving the login collection",
                ));
            }
            if session_bus(&[
                "call",
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "NameHasOwner",
                "s",
                "org.freedesktop.secrets",
            ])? != "b false"
            {
                return Err(invalid("A Secret Service provider is still running"));
            }
            let directory = crate::state::xdg("XDG_DATA_HOME", ".local/share")?.join("keyrings");
            let path = preserve_login(&directory)?;
            println!(
                "Preserved the previous encrypted Login collection at {}",
                path.display()
            );
            Ok(())
        }
        _ => Err(invalid(
            "Usage: foundation keyring status|unlock|enroll|preserve-locked-login",
        )),
    }
}

struct User {
    name: CString,
    uid: libc::uid_t,
    gid: libc::gid_t,
    home: PathBuf,
}

fn user(name: &OsStr) -> Result<User> {
    let name = CString::new(name.as_bytes()).map_err(|_| invalid("Invalid PAM username"))?;
    let mut size = 16 * 1024;
    loop {
        let mut buffer = vec![0_u8; size];
        let mut record = std::mem::MaybeUninit::<libc::passwd>::uninit();
        let mut found = std::ptr::null_mut();
        // SAFETY: name is terminated, outputs point to writable storage, and
        // NSS strings are copied before the backing buffer is dropped.
        let status = unsafe {
            libc::getpwnam_r(
                name.as_ptr(),
                record.as_mut_ptr(),
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                &mut found,
            )
        };
        if status == libc::ERANGE && size < 1024 * 1024 {
            size *= 2;
            continue;
        }
        if status != 0 || found.is_null() {
            return Err(invalid("Cannot resolve the PAM account through NSS"));
        }
        // SAFETY: successful NSS lookup initializes record and its strings.
        let record = unsafe { record.assume_init() };
        if record.pw_name.is_null() || record.pw_dir.is_null() {
            return Err(invalid("The PAM account has incomplete NSS information"));
        }
        // SAFETY: these terminated strings remain inside the live NSS buffer.
        let (name, home) = unsafe {
            (
                CStr::from_ptr(record.pw_name).to_owned(),
                PathBuf::from(OsStr::from_bytes(CStr::from_ptr(record.pw_dir).to_bytes())),
            )
        };
        if name.to_bytes().is_empty() || !home.is_absolute() {
            return Err(invalid("The PAM account has invalid NSS information"));
        }
        return Ok(User {
            name,
            uid: record.pw_uid,
            gid: record.pw_gid,
            home,
        });
    }
}

fn drop_privileges(user: &User) -> Result<()> {
    // SAFETY: this executable is single-threaded at this point. Supplementary
    // groups and all real/effective/saved IDs are set before starting children
    // or touching user-controlled runtime paths.
    if unsafe {
        libc::initgroups(user.name.as_ptr(), user.gid) != 0
            || libc::prctl(libc::PR_SET_KEEPCAPS, 0, 0, 0, 0) != 0
            || libc::setresgid(user.gid, user.gid, user.gid) != 0
            || libc::setresuid(user.uid, user.uid, user.uid) != 0
    } {
        return Err(invalid(
            "Cannot permanently drop privileges to the PAM account",
        ));
    }
    // Explicitly discard capability sets even if the caller had unusual
    // securebits. Inheritable capabilities otherwise can survive setuid.
    #[repr(C)]
    struct CapHeader {
        version: u32,
        pid: libc::c_int,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CapData {
        effective: u32,
        permitted: u32,
        inheritable: u32,
    }
    let header = CapHeader {
        version: 0x2008_0522, // _LINUX_CAPABILITY_VERSION_3
        pid: 0,
    };
    let data = [CapData {
        effective: 0,
        permitted: 0,
        inheritable: 0,
    }; 2];
    // SAFETY: capset receives the two Linux v3 capability records for this
    // process. no_new_privs permanently prevents privilege regain via exec.
    if unsafe {
        libc::syscall(libc::SYS_capset, &header, data.as_ptr()) != 0
            || libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
            || libc::getuid() != user.uid
            || libc::geteuid() != user.uid
            || libc::getgid() != user.gid
            || libc::getegid() != user.gid
    } {
        return Err(invalid("Cannot discard privileged process credentials"));
    }
    Ok(())
}

fn clean_environment(user: &User, runtime: &Path) -> Result<()> {
    // SAFETY: the dedicated helper has not created threads or children. Drop
    // the complete inherited environment, including display-manager settings,
    // before installing only the user-service connection context.
    if unsafe { libc::clearenv() } != 0 {
        return Err(invalid("Cannot clear the display-manager environment"));
    }
    let name = OsStr::from_bytes(user.name.to_bytes());
    let bus = OsString::from(format!("unix:path={}/bus", runtime.display()));
    // SAFETY: same single-threaded context as clearenv above.
    unsafe {
        std::env::set_var("PATH", "/usr/bin");
        std::env::set_var("HOME", &user.home);
        std::env::set_var("USER", name);
        std::env::set_var("LOGNAME", name);
        std::env::set_var("XDG_RUNTIME_DIR", runtime);
        std::env::set_var("DBUS_SESSION_BUS_ADDRESS", bus);
    }
    Ok(())
}

fn runtime_is_safe(runtime: &Path, uid: libc::uid_t, deadline: Instant) -> Result<()> {
    let directory = fs::symlink_metadata(runtime)
        .map_err(|_| invalid("The PAM user runtime directory is unavailable"))?;
    if !directory.is_dir() || directory.uid() != uid || directory.mode() & 0o7777 != 0o700 {
        return Err(invalid(
            "The PAM user runtime directory is not private and owned",
        ));
    }
    let bus = loop {
        match fs::symlink_metadata(runtime.join("bus")) {
            Ok(bus) => break bus,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(invalid("The PAM user systemd bus did not become ready"));
                }
                thread::sleep(POLL.min(remaining));
            }
            Err(_) => return Err(invalid("Cannot inspect the PAM user systemd bus")),
        }
    };
    if bus.mode() & libc::S_IFMT != libc::S_IFSOCK || bus.uid() != uid {
        return Err(invalid("The PAM user bus is not an owned Unix socket"));
    }
    Ok(())
}

fn socket_ready(socket: &Path, uid: libc::uid_t) -> Result<bool> {
    let metadata = match fs::symlink_metadata(socket) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(invalid("Cannot inspect the oo7 PAM listener")),
    };
    if metadata.mode() & libc::S_IFMT != libc::S_IFSOCK
        || metadata.uid() != uid
        || metadata.mode() & 0o7777 != 0o600
    {
        return Err(invalid(
            "The oo7 PAM listener is not a private owned Unix socket",
        ));
    }
    Ok(true)
}

fn wait(socket: &Path, uid: libc::uid_t, deadline: Instant) -> Result<bool> {
    loop {
        if socket_ready(socket, uid)? {
            return Ok(true);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(false);
        }
        thread::sleep(POLL.min(remaining));
    }
}

fn systemctl(action: &str, deadline: Instant) -> Result<bool> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(invalid("oo7 service readiness timed out"));
    }
    let args = [
        "/usr/bin/systemctl",
        "--user",
        "--no-ask-password",
        "--no-pager",
        action,
        SERVICE,
    ]
    .map(str::to_owned);
    // No stdin, output capture or journal access: only lifecycle metadata is
    // needed. The shared process runner kills timed-out child process groups.
    let output = process::run(&args, None, remaining.min(SYSTEMCTL_LIMIT), false)
        .map_err(|_| invalid("Cannot contact the packaged oo7 user service within the deadline"))?;
    Ok(output.status.success())
}

/// Prepare oo7's native password listener for one authenticated greetd login.
/// Must only be called by the dedicated root-owned executable, never by the
/// ordinary multithreaded desktop backend: it changes process credentials.
pub fn ready() -> Result<()> {
    let deadline = Instant::now() + DEADLINE;
    if std::env::args_os().len() != 1 {
        return Err(invalid("The oo7 PAM readiness helper accepts no arguments"));
    }
    if std::env::var_os("PAM_TYPE").as_deref() != Some(OsStr::new("open_session"))
        || std::env::var_os("PAM_SERVICE").as_deref() != Some(OsStr::new("greetd"))
    {
        return Ok(()); // Not an applicable PAM login; never start a service.
    }
    // SAFETY: these simple accessors inspect only our process credentials.
    if unsafe { libc::getuid() != 0 || libc::geteuid() != 0 } {
        return Err(invalid(
            "The oo7 PAM readiness helper must be invoked by greetd PAM",
        ));
    }
    let name = std::env::var_os("PAM_USER").ok_or_else(|| invalid("PAM_USER is missing"))?;
    let user = user(&name)?;
    if user.uid < 1000 {
        return Ok(()); // Includes root and greetd's greeter/system accounts.
    }
    if user.gid == 0 {
        return Err(invalid(
            "A privileged primary group is not supported by the oo7 readiness helper",
        ));
    }
    drop_privileges(&user)?;
    let runtime = PathBuf::from(format!("/run/user/{}", user.uid));
    clean_environment(&user, &runtime)?;
    runtime_is_safe(
        &runtime,
        user.uid,
        (Instant::now() + FIRST_WAIT).min(deadline),
    )?;
    if !systemctl("start", deadline)? {
        return Err(invalid(
            "The packaged oo7 user service could not start; inspect its user-unit status",
        ));
    }
    let socket = runtime.join("oo7-pam.sock");
    if wait(
        &socket,
        user.uid,
        (Instant::now() + FIRST_WAIT).min(deadline),
    )? {
        return Ok(());
    }
    if !systemctl("is-active", deadline)? {
        return Err(invalid(
            "The packaged oo7 user service exited before its PAM listener was ready",
        ));
    }
    // oo7 0.6 removes the socket when a per-connection listener clone drops.
    // Only a live daemon with an absent listener gets this single recovery
    // restart; a healthy daemon is reused. No unsandboxed daemon is spawned.
    // https://github.com/linux-credentials/oo7/commit/2eac1187db54ae9c37d19a6f50a5f59adeac3a53
    if !socket_ready(&socket, user.uid)? && !systemctl("restart", deadline)? {
        return Err(invalid(
            "oo7's missing PAM listener could not be recovered through its user service",
        ));
    }
    if !wait(&socket, user.uid, deadline)? {
        return Err(invalid(
            "oo7's PAM listener did not become ready; automatic keyring unlock may need another login",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod recovery_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn locked_login_is_preserved_outside_discovery_and_never_overwritten() {
        let fixture =
            std::env::temp_dir().join(format!("df-keyring-recovery-{}", std::process::id()));
        let _ = fs::remove_dir_all(&fixture);
        crate::state::private_directory(&fixture.join("v1")).unwrap();
        let login = fixture.join("v1/login.keyring");
        let archive = fixture.join("recovery/login.keyring");
        fs::write(&login, b"encrypted legacy fixture").unwrap();
        fs::set_permissions(&login, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(preserve_login(&fixture).unwrap(), archive);
        assert_eq!(fs::read(&archive).unwrap(), b"encrypted legacy fixture");
        assert!(!login.exists());
        fs::write(&login, b"different fixture").unwrap();
        fs::set_permissions(&login, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(preserve_login(&fixture).is_err());
        assert_eq!(fs::read(&archive).unwrap(), b"encrypted legacy fixture");
        assert_eq!(fs::read(&login).unwrap(), b"different fixture");
        fs::remove_file(&archive).unwrap();
        let legacy = fixture.join("login.keyring");
        fs::write(&legacy, b"preserve legacy").unwrap();
        assert!(preserve_login(&fixture).is_err());
        assert_eq!(fs::read(&legacy).unwrap(), b"preserve legacy");
        assert!(login.is_file());
        assert!(!archive.exists());
        fs::remove_dir_all(fixture).unwrap();
    }
}
