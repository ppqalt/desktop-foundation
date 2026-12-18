//! Boot-only bridge. The device and mapping name are derived from the private
//! trial policy, never from a UI request. The normal sd-encrypt job stays in place.
use crate::{Secret, Ticket, trial::Trial};
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    path::Path,
};
#[link(name = "cryptsetup")]
unsafe extern "C" {
    fn crypt_init(device: *mut *mut c_void, path: *const c_char) -> c_int;
    fn crypt_load(device: *mut c_void, kind: *const c_char, data: *mut c_void) -> c_int;
    fn crypt_get_uuid(device: *mut c_void) -> *const c_char;
    fn crypt_activate_by_passphrase(
        device: *mut c_void,
        name: *const c_char,
        slot: c_int,
        pass: *const u8,
        len: usize,
        flags: u32,
    ) -> c_int;
    fn crypt_free(device: *mut c_void);
}
struct Device(*mut c_void);
impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: constructed only after successful crypt_init.
        unsafe { crypt_free(self.0) }
    }
}
pub(crate) fn allowed(cmd: &str, volume: &str) -> bool {
    let ids: Vec<_> = cmd
        .split_ascii_whitespace()
        .filter_map(|s| s.strip_prefix("rd.luks.uuid="))
        .collect();
    if ids.len() != 1 || ids[0].strip_prefix("luks-").unwrap_or(ids[0]) != volume {
        return false;
    }
    let roots: Vec<_> = cmd
        .split_ascii_whitespace()
        .filter_map(|s| s.strip_prefix("root="))
        .collect();
    roots == [format!("/dev/mapper/luks-{volume}")]
        && !cmd.split_ascii_whitespace().any(|s| {
            s.starts_with("luks.") || s.starts_with("rd.luks.") && !s.starts_with("rd.luks.uuid=")
        })
}
fn policy() -> Option<Trial> {
    if !Path::new("/etc/initrd-release").is_file() {
        return None;
    }
    let trial = Trial::load().ok()?;
    if !allowed(
        &std::fs::read_to_string("/proc/cmdline").ok()?,
        &trial.volume,
    ) {
        return None;
    }
    Some(trial)
}
#[unsafe(no_mangle)]
extern "C" fn df_trial_ready() -> bool {
    policy().is_some()
}

fn activate(input: &mut [u8]) -> Option<i32> {
    let account = Secret::take(input).ok()?;
    let trial = policy()?;
    let path = CString::new(format!("/dev/disk/by-uuid/{}", trial.volume)).ok()?;
    let name = CString::new(format!("luks-{}", trial.volume)).ok()?;
    let mut raw = std::ptr::null_mut();
    // SAFETY: output pointer and all input buffers remain valid for the calls.
    let dev = unsafe {
        if crypt_init(&mut raw, path.as_ptr()) < 0 {
            return None;
        }
        let dev = Device(raw);
        if crypt_load(dev.0, c"LUKS2".as_ptr(), std::ptr::null_mut()) < 0 {
            return None;
        }
        let uuid = crypt_get_uuid(dev.0);
        if uuid.is_null() || CStr::from_ptr(uuid).to_bytes() != trial.volume.as_bytes() {
            return None;
        }
        dev
    };
    let mut rc = -libc::EINVAL;
    let ticket = Ticket::interactive(trial.binding, account, |pw, slot| {
        // SAFETY: handle owns the verified volume and pw is locked for the call.
        rc = unsafe {
            crypt_activate_by_passphrase(
                dev.0,
                name.as_ptr(),
                slot.into(),
                pw.as_ptr(),
                pw.len(),
                0,
            )
        };
        rc == i32::from(slot)
    });
    if rc == -libc::EPERM {
        return Some(1);
    }
    // A successful disk activation is never repeated if the ticket fails.
    if rc >= 0 {
        if let Ok(t) = ticket {
            let _ = trial.publish(t);
        }
        return Some(0);
    }
    None
}

#[unsafe(no_mangle)]
unsafe extern "C" fn df_trial_submit(p: *mut u8, len: usize) -> c_int {
    if p.is_null() || len == 0 || len > 4096 - 53 {
        return -1;
    }
    // SAFETY: Qt caller lends an exclusive, writable allocation until return.
    let input = unsafe { std::slice::from_raw_parts_mut(p, len) };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| activate(input)))
        .ok()
        .flatten()
        .unwrap_or(-1)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuse_ambiguous_or_overridden_root() {
        let cmd = "quiet root=/dev/mapper/luks-abc rd.luks.uuid=abc rw";
        assert!(allowed(cmd, "abc"));
        assert!(!allowed(cmd, "other"));
        for suffix in [
            "root=/dev/sda",
            "rd.luks.options=discard",
            "rd.luks.uuid=abc",
            "rd.luks.key=foo",
            "luks.name=foo",
        ] {
            assert!(!allowed(&format!("{cmd} {suffix}"), "abc"));
        }
    }
}
