//! Strict trial policy shared by the initrd producer and root-side consumer.
use super::{Binding, Failure, Result, Ticket};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::Path,
};
const POLICY: &str = "/etc/desktop-foundation/unified-boot";
const DIR: &str = "/run/df-unified-boot";
const DENY: Failure = Failure::Authentication;

pub struct Trial {
    pub binding: Binding,
    pub volume: String,
    pub user: String,
}
impl Trial {
    pub fn parse(text: &str) -> Result<Self> {
        let fields: Vec<_> = text.split_ascii_whitespace().collect();
        let ["DF1", user, uid, slot, volume] = fields.as_slice() else {
            return Err(DENY);
        };
        if user.is_empty()
            || user.len() > 32
            || !user
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        {
            return Err(DENY);
        }
        let uid = uid.parse::<u32>().map_err(|_| DENY)?;
        let slot = slot.parse::<u8>().map_err(|_| DENY)?;
        if uid == 0 || uid == u32::MAX || slot >= 32 {
            return Err(DENY);
        }
        Ok(Self {
            binding: Binding::current(uid, slot, volume)?,
            volume: volume.to_string(),
            user: user.to_string(),
        })
    }
    pub fn load() -> Result<Self> {
        // SAFETY: UID getters take no arguments.
        if unsafe { libc::getuid() != 0 || libc::geteuid() != 0 } {
            return Err(DENY);
        }
        let cmd = fs::read_to_string("/proc/cmdline").map_err(|_| DENY)?;
        if !enabled(&cmd) {
            return Err(DENY);
        }
        let path = Path::new(POLICY);
        for parent in path.ancestors().skip(1) {
            trusted(parent, false)?;
        }
        let bytes = read_private(path)?;
        Self::parse(std::str::from_utf8(&bytes).map_err(|_| DENY)?)
    }
    pub fn publish(&self, ticket: Ticket) -> Result<()> {
        if ticket.binding != self.binding || !Path::new("/etc/initrd-release").is_file() {
            return Err(DENY);
        }
        trusted(Path::new("/run"), false)?;
        let dir = Path::new(DIR);
        fs::DirBuilder::new()
            .mode(0o700)
            .create(dir)
            .map_err(|_| DENY)?;
        let blob = ticket.seal_for_boot()?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(dir.join("pending"))
            .map_err(|_| DENY)?;
        file.write_all(&blob).map_err(|_| DENY)?;
        fs::rename(dir.join("pending"), dir.join("ticket")).map_err(|_| DENY)?;
        // Public hint only. The greeter can initiate PAM but cannot read the ticket.
        let mut hint = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open("/run/df-unified-account")
            .map_err(|_| DENY)?;
        hint.write_all(self.user.as_bytes()).map_err(|_| DENY)?;
        use std::os::unix::fs::PermissionsExt;
        hint.set_permissions(fs::Permissions::from_mode(0o644))
            .map_err(|_| DENY)
    }
    pub(crate) fn claim(&self) -> Result<Ticket> {
        let dir = Path::new(DIR);
        trusted(Path::new("/run"), false)?;
        trusted(dir, true)?;
        let path = dir.join("ticket");
        let bytes = read_private(&path)?;
        let _ = fs::remove_file("/run/df-unified-account");
        fs::remove_file(path).map_err(|_| DENY)?;
        Ticket::consume_boot(self.binding, &bytes)
    }
}
pub fn compatible(cmd: &str, volume: &str) -> bool {
    super::activate::allowed(cmd, volume) && enabled(&format!("{cmd} df.unified=trial"))
}
fn enabled(cmd: &str) -> bool {
    let mut modes = cmd
        .split_ascii_whitespace()
        .filter(|v| v.starts_with("df.unified="));
    modes.next() == Some("df.unified=trial")
        && modes.next().is_none()
        && !cmd.split_ascii_whitespace().any(|v| {
            v.starts_with("resume=")
                || v.starts_with("resume_offset=")
                || v.starts_with("systemd.unit=")
                || v.starts_with("rd.systemd.unit=")
                || matches!(v, "single" | "emergency" | "rescue")
        })
}
fn trusted(path: &Path, private: bool) -> Result<()> {
    let m = fs::symlink_metadata(path).map_err(|_| DENY)?;
    if !m.is_dir() || m.uid() != 0 || m.mode() & (if private { 0o077 } else { 0o022 }) != 0 {
        return Err(DENY);
    }
    Ok(())
}
fn read_private(path: &Path) -> Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| DENY)?;
    let m = file.metadata().map_err(|_| DENY)?;
    if !m.is_file() || m.uid() != 0 || m.nlink() != 1 || m.mode() & 0o077 != 0 || m.len() > 8192 {
        return Err(DENY);
    }
    let mut blob = vec![];
    file.take(8193).read_to_end(&mut blob).map_err(|_| DENY)?;
    if blob.len() > 8192 {
        return Err(DENY);
    }
    Ok(blob)
}
pub(super) fn enrollment_dir(uid: u32) -> Result<fs::File> {
    let path = Path::new("/var/lib/desktop-foundation/unified").join(uid.to_string());
    for parent in path.ancestors() {
        trusted(parent, parent == path)?;
    }
    fs::File::open(path).map_err(|_| DENY)
}
pub(super) fn publish_credential(uid: u32, blob: &[u8]) -> Result<()> {
    trusted(Path::new("/run"), false)?;
    let dir = Path::new("/run/df-unified-boot");
    trusted(dir, true)?;
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(dir.join("encrypted"))
        .map_err(|_| DENY)?;
    file.write_all(blob).map_err(|_| DENY)?;
    use std::os::unix::fs::chown;
    chown(dir.join("encrypted"), Some(uid), None).map_err(|_| DENY)?;
    fs::hard_link(dir.join("encrypted"), format!("/run/df-oo7-{uid}.cred")).map_err(|_| DENY)?;
    fs::remove_file(dir.join("encrypted")).map_err(|_| DENY)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_normal_trial_only() {
        assert!(enabled("quiet df.unified=trial rw"));
        for mode in [
            "",
            "df.unified=1",
            "df.unified=trial resume=/dev/mapper/foo",
            "df.unified=trial single",
            "df.unified=trial df.unified=trial",
            "df.unified=trial systemd.unit=rescue.target",
        ] {
            assert!(!enabled(mode))
        }
        let valid = "DF1 example 1000 0 01010101-0101-0101-0101-010101010101";
        assert!(Trial::parse(valid).is_ok());
        for wrong in [
            valid.replace("1000", "0"),
            valid.replace(" 0 ", " 32 "),
            valid.replace("example", "../root"),
            format!("{valid} extra"),
        ] {
            assert!(Trial::parse(&wrong).is_err())
        }
    }
}
