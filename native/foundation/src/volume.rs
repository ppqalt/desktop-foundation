//! Existing 3% steps and native OSD, with bounded native commands.
use crate::{Result, invalid, process, state};
use std::{
    env,
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{
            ffi::OsStrExt,
            fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
            net::UnixStream,
        },
    },
    path::Path,
    time::Duration,
};

// The audio lock serializes both revision changes and feedback ownership changes.
// A separate atomically replaced runtime file cannot leave a truncated revision.
fn revision(path: &Path) -> Result<u64> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error.into()),
    };
    if !file.metadata()?.is_file() || file.metadata()?.len() > 32 {
        return Err(invalid("Output volume revision is invalid"));
    }
    let mut value = String::new();
    file.take(32).read_to_string(&mut value)?;
    value
        .trim()
        .parse()
        .map_err(|_| invalid("Output volume revision is invalid"))
}

fn feedback_lock(runtime: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(runtime.join("desktop-foundation-volume-feedback.lock"))?;
    if !file.metadata()?.is_file() {
        return Err(invalid("Output volume feedback lock is invalid"));
    }
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    Ok(file)
}

pub fn parse(text: &str) -> Result<(u32, bool)> {
    let mut words = text.split_whitespace();
    if words.next() != Some("Volume:") {
        return Err(invalid("Unable to read output volume"));
    }
    let value: f64 = words
        .next()
        .ok_or_else(|| invalid("Output volume is missing"))?
        .parse()
        .map_err(|_| invalid("Output volume is invalid"))?;
    if !value.is_finite() || !(0.0..=10.0).contains(&value) {
        return Err(invalid("Output volume is outside the supported range"));
    }
    Ok((
        (value * 100.0).round_ties_even() as u32,
        text.contains("[MUTED]"),
    ))
}

pub fn adjust(root: &Path, direction: &str) -> Result<()> {
    let step = match direction {
        "up" => "3%+",
        "down" => "3%-",
        _ => return Err(invalid("Expected volume up or down")),
    };
    let runtime =
        env::var_os("XDG_RUNTIME_DIR").ok_or_else(|| invalid("XDG_RUNTIME_DIR is unavailable"))?;
    let runtime = Path::new(&runtime);
    if !runtime.is_absolute() || !runtime.is_dir() {
        return Err(invalid(
            "XDG_RUNTIME_DIR is not an absolute runtime directory",
        ));
    }
    let audio_path = runtime.join("desktop-foundation-volume.lock");
    let revision_path = runtime.join("desktop-foundation-volume-revision");
    let feedback = feedback_lock(runtime)?;
    let mut audio = state::lock(&audio_path, Duration::from_secs(5))?;
    // Validate the state before changing the sink, then publish only after the
    // adjustment succeeds. Atomic replacement retains valid state on failure.
    let next_revision = revision(&revision_path)?
        .checked_add(1)
        .ok_or_else(|| invalid("Output volume revision is exhausted"))?;
    process::checked(
        &[
            "wpctl",
            "set-volume",
            "-l",
            "1",
            "@DEFAULT_AUDIO_SINK@",
            step,
        ]
        .map(String::from),
        None,
        Duration::from_secs(3),
        true,
    )?;
    state::atomic(&revision_path, next_revision.to_string().as_bytes(), 0o600)?;
    // Every repeat still applies its own atomic 3% step. A slow OSD cannot hold
    // the audio lock: repeat callers let the current owner display their update.
    let owns_feedback = match feedback.try_lock() {
        Ok(()) => true,
        Err(std::fs::TryLockError::WouldBlock) => false,
        Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
    };
    if !owns_feedback {
        return Ok(());
    }

    loop {
        let displayed_revision = revision(&revision_path)?;
        let current = read_volume();
        drop(audio);
        let delivery = current.and_then(|(percent, muted)| show_volume(root, percent, muted));

        audio = state::lock(&audio_path, Duration::from_secs(5))?;
        if revision(&revision_path)? == displayed_revision {
            // Release ownership while writes are excluded. Otherwise a repeat
            // could arrive after the check, see this owner, and lose its update.
            drop(feedback);
            return delivery;
        }
        // Only another successful adjustment causes a further read/delivery.
        // The one-shot owner exits as soon as the last revision is displayed.
    }
}

fn read_volume() -> Result<(u32, bool)> {
    let status = process::checked(
        &["wpctl", "get-volume", "@DEFAULT_AUDIO_SINK@"].map(String::from),
        None,
        Duration::from_secs(3),
        true,
    )?;
    parse(std::str::from_utf8(&status.stdout).map_err(|_| invalid("Output volume is not UTF-8"))?)
}

pub(crate) fn feedback_connection(path: &Path) -> Result<UnixStream> {
    let metadata = std::fs::symlink_metadata(path)?;
    // SAFETY: geteuid has no arguments or retained pointers.
    let uid = unsafe { libc::geteuid() };
    if !metadata.file_type().is_socket() || metadata.uid() != uid {
        return Err(invalid("Volume feedback socket is not owned"));
    }
    // A full listener backlog must fall back rather than stall a volume key.
    let bytes = path.as_os_str().as_bytes();
    // SAFETY: all-zero sockaddr_un is a valid initialized address buffer.
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.len() >= address.sun_path.len() {
        return Err(invalid("Volume feedback socket path is too long"));
    }
    address.sun_family = libc::AF_UNIX as _;
    for (out, byte) in address.sun_path.iter_mut().zip(bytes) {
        *out = *byte as _;
    }
    // SAFETY: socket creates a fresh descriptor with no borrowed pointers.
    let fd = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            0,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: successful socket returned a new owned descriptor.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: address is initialized and has the supplied allocation length.
    if unsafe {
        libc::connect(
            fd.as_raw_fd(),
            (&address as *const libc::sockaddr_un).cast(),
            std::mem::size_of_val(&address) as _,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    let stream = UnixStream::from(fd);
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_millis(50)))?;
    stream.set_write_timeout(Some(Duration::from_millis(50)))?;
    let mut credentials = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut size = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: credentials is writable and size describes its exact allocation.
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut credentials as *mut libc::ucred).cast(),
            &mut size,
        )
    };
    if result != 0 || size as usize != std::mem::size_of::<libc::ucred>() || credentials.uid != uid
    {
        return Err(invalid("Volume feedback peer is not its owner"));
    }
    Ok(stream)
}

fn feedback(path: &Path, percent: u32, muted: bool) -> Result<()> {
    let mut stream = feedback_connection(path)?;
    serde_json::to_writer(
        &mut stream,
        &serde_json::json!({"version":1,"level":percent,"muted":muted}),
    )?;
    stream.write_all(b"\n")?;
    let mut response = Vec::new();
    Read::by_ref(&mut stream)
        .take(129)
        .read_to_end(&mut response)?;
    if response.len() > 128 || serde_json::from_slice::<serde_json::Value>(&response)?["ok"] != true
    {
        return Err(invalid("Volume feedback was not acknowledged"));
    }
    Ok(())
}

fn show_volume(root: &Path, percent: u32, muted: bool) -> Result<()> {
    if crate::widget_performance::suspended() {
        return Ok(());
    }
    if let Some(runtime) = env::var_os("XDG_RUNTIME_DIR")
        && feedback(
            &Path::new(&runtime).join("desktop-foundation-volume-feedback.sock"),
            percent,
            muted,
        )
        .is_ok()
    {
        return Ok(());
    }
    let delivered = process::checked(
        &[
            "quickshell".into(),
            "ipc".into(),
            "--path".into(),
            root.join("shell").to_string_lossy().into_owned(),
            "call".into(),
            "foundation".into(),
            "showVolume".into(),
            percent.to_string(),
            muted.to_string(),
        ],
        None,
        Duration::from_secs(2),
        true,
    )
    .is_ok();
    if !delivered {
        let summary = if muted {
            format!("Muted · {percent}%")
        } else {
            format!("Volume {percent}%")
        };
        process::checked(
            &[
                "notify-send".into(),
                "--app-name".into(),
                "desktop-foundation-volume".into(),
                "--hint".into(),
                "string:x-canonical-private-synchronous:desktop-foundation-volume".into(),
                "--expire-time".into(),
                "1500".into(),
                summary,
            ],
            None,
            Duration::from_secs(3),
            true,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_feedback_backlog_does_not_block_a_volume_key() {
        use std::os::unix::net::UnixListener;
        let path = env::temp_dir().join(format!(
            "foundation-volume-backlog-{}.sock",
            std::process::id()
        ));
        let listener = UnixListener::bind(&path).unwrap();
        // SAFETY: this test owns the live listener descriptor.
        assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 1) }, 0);
        let _first = UnixStream::connect(&path).unwrap();
        let _second = UnixStream::connect(&path).unwrap();
        let started = std::time::Instant::now();
        assert!(feedback(&path, 52, false).is_err());
        assert!(started.elapsed() < Duration::from_millis(100));
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn feedback_checks_acknowledgement_and_refuses_symlinks() {
        use std::{
            io::BufRead,
            os::unix::{fs::symlink, net::UnixListener},
        };
        let directory =
            env::temp_dir().join(format!("foundation-volume-feedback-{}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        for (index, reply, accepted) in [
            (0, "{\"ok\":true}\n".to_owned(), true),
            (1, "{\"ok\":false}\n".to_owned(), false),
            (2, "x".repeat(256), false),
        ] {
            let path = directory.join(format!("{index}.sock"));
            let listener = UnixListener::bind(&path).unwrap();
            let worker = std::thread::spawn(move || {
                let (mut client, _) = listener.accept().unwrap();
                let mut packet = String::new();
                std::io::BufReader::new(&client)
                    .read_line(&mut packet)
                    .unwrap();
                assert_eq!(
                    serde_json::from_str::<serde_json::Value>(&packet).unwrap(),
                    serde_json::json!({"version":1,"level":52,"muted":true})
                );
                client.write_all(reply.as_bytes()).unwrap();
            });
            assert_eq!(feedback(&path, 52, true).is_ok(), accepted);
            worker.join().unwrap();
            let alias = directory.join(format!("{index}.link"));
            symlink(&path, &alias).unwrap();
            assert!(feedback(&alias, 52, true).is_err());
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn status_and_rounding_match_previous_osd() {
        assert_eq!(parse("Volume: 0.325 [MUTED]\n").unwrap(), (32, true));
        assert_eq!(parse("Volume: 1.00\n").unwrap(), (100, false));
        for text in [
            "Volume: NaN",
            "Volume: -1",
            "Volume: inf",
            "unexpected",
            "Volume: 11",
        ] {
            assert!(parse(text).is_err());
        }
    }
}
