//! Caller supplies a trusted private directory on encrypted storage.
use super::{Failure, HEADER, KeyringSecret, MAC, Secret, VerifiedLogin, wrap};
use std::{
    ffi::CString,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
};

fn check(file: &File, directory: bool) -> io::Result<()> {
    let m = file.metadata()?;
    // SAFETY: geteuid has no preconditions.
    if m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o077 != 0
        || !(if directory {
            m.is_dir()
        } else {
            m.is_file() && m.nlink() == 1
        })
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}
fn path(dir: &File) -> String {
    format!("/proc/self/fd/{}", dir.as_raw_fd())
}

/// Caller must verify credentials before enrollment. Never overwrite an existing record.
pub fn create(dir: &File, uid: u32, account: &Secret, login: &Secret) -> io::Result<()> {
    check(dir, true)?;
    let blob = wrap(uid, account, login).map_err(|failure| match failure {
        Failure::SharedKeyringPassword => io::Error::new(io::ErrorKind::InvalidInput,
            "The verified oo7 Login password matches the LUKS2/account password. DF requires a separate keyring password so desktop applications cannot recover the disk password. The original keyring is unchanged."),
        Failure::LockedMemory => io::Error::other("Could not lock keyring enrollment memory"),
        Failure::Derivation => io::Error::other("Argon2id key derivation failed during keyring enrollment"),
        Failure::Invalid => io::Error::new(io::ErrorKind::InvalidInput, "Invalid enrollment UID or keyring secret exceeds 4092 bytes"),
        Failure::Keyring => io::Error::other("Could not encrypt the keyring enrollment record"),
        Failure::Authentication => io::Error::other("Enrollment authentication failed"),
    })?;
    let mut tmp = OpenOptions::new()
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_TMPFILE)
        .open(path(dir))?;
    tmp.write_all(&blob)?;
    tmp.sync_all()?;
    let source = CString::new(path(&tmp)).unwrap();
    // SAFETY: descriptors remain open and strings live throughout linkat.
    if unsafe {
        libc::linkat(
            libc::AT_FDCWD,
            source.as_ptr(),
            dir.as_raw_fd(),
            c"keyring.df".as_ptr(),
            libc::AT_SYMLINK_FOLLOW,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    dir.sync_all()
}

pub fn unlock(dir: &File, login: VerifiedLogin) -> io::Result<KeyringSecret> {
    check(dir, true)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(format!("{}/keyring.df", path(dir)))?;
    check(&file, false)?;
    let mut blob = Vec::new();
    file.take((HEADER + MAC + 4097) as u64)
        .read_to_end(&mut blob)?;
    login
        .keyring(&blob)
        .map_err(|_| io::ErrorKind::InvalidData.into())
}

impl KeyringSecret {
    /// Encrypt for the authenticated user's systemd manager. The caller must
    /// already run as that user. The expiry bounds import, not service lifetime.
    pub fn systemd_credential(self) -> io::Result<Vec<u8>> {
        let uid = u32::from_le_bytes(self.0.bytes()[..4].try_into().unwrap());
        // SAFETY: the UID getters take no arguments.
        if uid == 0 || unsafe { libc::geteuid() != uid || libc::getuid() != uid } {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.encrypt_for(uid)
    }
    pub(crate) fn encrypt_for(self, uid: u32) -> io::Result<Vec<u8>> {
        use std::process::{Command, Stdio};
        if uid == 0 || self.0.bytes()[..4] != uid.to_le_bytes() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut child = Command::new("/usr/bin/timeout")
            .env_clear()
            .args([
                "--kill-after=1s",
                "8s",
                "/usr/bin/systemd-creds",
                "encrypt",
                &format!("--uid={uid}"),
                "--name=oo7.keyring-encryption-password",
                "--not-after=+60s",
                "-",
                "-",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let sent = self.deliver(child.stdin.take().unwrap());
        let output = child.wait_with_output()?;
        sent?;
        if !output.status.success() || output.stdout.is_empty() {
            return Err(io::Error::other("oo7 credential encryption failed"));
        }
        Ok(output.stdout)
    }
}
