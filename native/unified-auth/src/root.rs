//! Support only a directly mapped LUKS2 root. No guessing through LVM or
//! other stacked devices. A match is required in addition to the boot ticket.
use super::{Binding, Failure, Result};
use std::{
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::Path,
};

fn source(mounts: &str) -> Result<&str> {
    let mut roots = mounts
        .lines()
        .filter(|l| l.split_ascii_whitespace().nth(4) == Some("/"));
    let (_, tail) = roots
        .next()
        .and_then(|l| l.split_once(" - "))
        .ok_or(Failure::Invalid)?;
    let source = tail
        .split_ascii_whitespace()
        .nth(1)
        .ok_or(Failure::Invalid)?;
    if roots.next().is_some()
        || !source.starts_with("/dev/")
        || source.contains(['\\', '\0'])
        || source
            .split('/')
            .skip(1)
            .any(|s| matches!(s, "." | ".." | ""))
    {
        return Err(Failure::Invalid);
    }
    Ok(source)
}
fn mapped_uuid(value: &str) -> Result<[u8; 16]> {
    let id = value
        .strip_prefix("CRYPT-LUKS2-")
        .and_then(|v| v.split_once('-'))
        .filter(|(_, name)| !name.is_empty())
        .ok_or(Failure::Invalid)?
        .0;
    if id.len() != 32 || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(Failure::Invalid);
    }
    let n = u128::from_str_radix(id, 16).map_err(|_| Failure::Invalid)?;
    if n == 0 {
        return Err(Failure::Invalid);
    }
    Ok(n.to_be_bytes())
}
impl Binding {
    pub fn matches_running_root(&self) -> Result<bool> {
        let mounts = fs::read_to_string("/proc/self/mountinfo").map_err(|_| Failure::Invalid)?;
        let device = fs::metadata(source(&mounts)?).map_err(|_| Failure::Invalid)?;
        if !device.file_type().is_block_device() {
            return Err(Failure::Invalid);
        }
        let dev = device.rdev();
        let sys =
            Path::new("/sys/dev/block").join(format!("{}:{}", libc::major(dev), libc::minor(dev)));
        let uuid = fs::read_to_string(sys.join("dm/uuid")).map_err(|_| Failure::Invalid)?;
        let boot =
            fs::read_to_string("/proc/sys/kernel/random/boot_id").map_err(|_| Failure::Invalid)?;
        Ok(self.boot == super::uuid(&boot)? && self.volume == mapped_uuid(uuid.trim())?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encrypted_root_only() {
        let line = "1 2 0:37 /@ / rw - btrfs /dev/mapper/root rw";
        assert_eq!(source(line).unwrap(), "/dev/mapper/root");
        assert!(source(&format!("{line}\n{line}")).is_err());
        assert!(source(&line.replace("/dev/mapper/root", "/dev/../etc")).is_err());
        assert!(source(&line.replace(" / rw", " /home rw")).is_err());
        assert_eq!(
            mapped_uuid("CRYPT-LUKS2-01010101010101010101010101010101-df").unwrap(),
            [1; 16]
        );
        for invalid in [
            "CRYPT-LUKS1-01010101010101010101010101010101-df",
            "CRYPT-LUKS2-00000000000000000000000000000000-root",
            "LVM-test",
            "CRYPT-LUKS2-01-root",
        ] {
            assert!(mapped_uuid(invalid).is_err());
        }
    }
}
