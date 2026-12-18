//! One-shot encrypted transition record. Only opaque ciphertext leaves the issuer.
//! Root boot services own the transport. No cached systemd passwords are consulted.
use super::{Binding, Failure, Result, Secret, Ticket, boottime, expiry::Pending};
use std::{ffi::CString, time::Duration};

const USER_RING: i32 = -4;
const THREAD_RING: i32 = -1;
const PREFIX: usize = 4 + 1 + 16 + 16 + 8 + 8;
const NONCE: usize = 24;
const TAG: usize = 16;
const DENY: Failure = Failure::Authentication;

#[link(name = "keyutils")]
unsafe extern "C" {
    fn add_key(
        kind: *const libc::c_char,
        name: *const libc::c_char,
        data: *const u8,
        len: usize,
        ring: i32,
    ) -> i32;
    fn keyctl_setperm(id: i32, perm: u32) -> libc::c_long;
    fn keyctl_set_timeout(id: i32, secs: u32) -> libc::c_long;
    fn keyctl_link(id: i32, ring: i32) -> libc::c_long;
    fn keyctl_unlink(id: i32, ring: i32) -> libc::c_long;
    fn keyctl_revoke(id: i32) -> libc::c_long;
    fn keyctl_search(
        ring: i32,
        kind: *const libc::c_char,
        name: *const libc::c_char,
        dest: i32,
    ) -> libc::c_long;
    fn keyctl_read(id: i32, data: *mut u8, len: usize) -> libc::c_long;
}

// The random, per-record name prevents a stale record from consuming a new key.
fn name(nonce: &[u8]) -> CString {
    CString::new(format!("df-unified-{}", blake3::hash(nonce).to_hex())).unwrap()
}
fn publish(ring: i32, nonce: &[u8], key: &Secret, seconds: u32) -> Result<()> {
    if seconds == 0 || seconds > 90 {
        return Err(DENY);
    }
    // SAFETY: all buffers and C strings remain valid through each synchronous call.
    unsafe {
        let id = add_key(
            c"user".as_ptr(),
            name(nonce).as_ptr(),
            key.ptr.as_ptr(),
            key.len,
            THREAD_RING,
        );
        if id < 0 {
            return Err(DENY);
        }
        // Owner only. Give no rights to processes merely possessing a link.
        if keyctl_setperm(id, 0x003f0000) < 0
            || keyctl_set_timeout(id, seconds) < 0
            || keyctl_link(id, ring) < 0
            || keyctl_unlink(id, THREAD_RING) < 0
        {
            keyctl_revoke(id);
            return Err(DENY);
        }
    }
    Ok(())
}

fn claim(ring: i32, nonce: &[u8]) -> Result<Secret> {
    let key = Secret::allocate(32)?;
    // SAFETY: search arguments are NUL terminated, destination is 32 locked bytes.
    unsafe {
        let id = keyctl_search(ring, c"user".as_ptr(), name(nonce).as_ptr(), 0) as i32;
        if id <= 0 || keyctl_read(id, key.ptr.as_ptr(), 32) != 32 {
            return Err(DENY);
        }
        // Only the unlink winner can use the copy, even with concurrent readers.
        if keyctl_unlink(id, ring) != 0 {
            return Err(DENY);
        }
        keyctl_revoke(id);
    }
    Ok(key)
}

fn context(b: Binding, deadline: u64, suspends: u64) -> [u8; PREFIX] {
    let mut data = [0; PREFIX];
    data[..4].copy_from_slice(&b.uid.to_le_bytes());
    data[4] = b.slot;
    data[5..21].copy_from_slice(&b.boot);
    data[21..37].copy_from_slice(&b.volume);
    data[37..45].copy_from_slice(&deadline.to_le_bytes());
    data[45..].copy_from_slice(&suspends.to_le_bytes());
    data
}

impl Ticket {
    pub fn seal_for_boot(self) -> Result<Vec<u8>> {
        require_root()?;
        self.seal(USER_RING)
    }
    fn seal(self, ring: i32) -> Result<Vec<u8>> {
        let (until, suspends) = self.account.stamp()?;
        let key = Secret::allocate(32)?;
        let blob = self.account.use_secret(|pw| {
            let msg = Secret::allocate(PREFIX + pw.len)?;
            let mut blob = vec![0; NONCE + TAG + msg.len];
            // SAFETY: distinct buffers, exact sizes for secretbox and nonce.
            unsafe {
                super::randombytes_buf(key.ptr.as_ptr(), 32);
                super::randombytes_buf(blob.as_mut_ptr(), NONCE);
                std::ptr::copy_nonoverlapping(
                    context(self.binding, until, suspends).as_ptr(),
                    msg.ptr.as_ptr(),
                    PREFIX,
                );
                std::ptr::copy_nonoverlapping(
                    pw.ptr.as_ptr(),
                    msg.ptr.as_ptr().add(PREFIX),
                    pw.len,
                );
                if super::crypto_secretbox_easy(
                    blob.as_mut_ptr().add(NONCE),
                    msg.ptr.as_ptr(),
                    msg.len as u64,
                    blob.as_ptr(),
                    key.ptr.as_ptr(),
                ) != 0
                {
                    return Err(DENY);
                }
            }
            Ok(blob)
        })?;
        publish(
            ring,
            &blob[..NONCE],
            &key,
            self.account.remaining()?.as_secs() as u32,
        )?;
        Ok(blob)
    }
    pub fn consume_boot(expected: Binding, blob: &[u8]) -> Result<Self> {
        require_root()?;
        let ticket = Self::consume(USER_RING, expected, blob)?;
        if !expected.matches_running_root()? {
            return Err(DENY);
        }
        Ok(ticket)
    }
    fn consume(ring: i32, expected: Binding, blob: &[u8]) -> Result<Self> {
        if !(NONCE + TAG + PREFIX + 1..=NONCE + TAG + 4096).contains(&blob.len()) {
            return Err(DENY);
        }
        let key = claim(ring, &blob[..NONCE])?;
        let msg = Secret::allocate(blob.len() - NONCE - TAG)?;
        // SAFETY: exact destination size, validated nonce and tag lengths.
        if unsafe {
            super::crypto_secretbox_open_easy(
                msg.ptr.as_ptr(),
                blob[NONCE..].as_ptr(),
                (msg.len + TAG) as u64,
                blob.as_ptr(),
                key.ptr.as_ptr(),
            )
        } != 0
        {
            return Err(DENY);
        }
        let bytes = msg.bytes();
        let deadline = u64::from_le_bytes(bytes[37..45].try_into().unwrap());
        let suspends = u64::from_le_bytes(bytes[45..PREFIX].try_into().unwrap());
        if bytes[..PREFIX] != context(expected, deadline, suspends) {
            return Err(DENY);
        }
        let until = Duration::from_nanos(deadline);
        if until <= boottime()? {
            return Err(DENY);
        }
        let pw = Secret::allocate(msg.len - PREFIX)?;
        // SAFETY: the entire suffix fits the new mapping.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes[PREFIX..].as_ptr(), pw.ptr.as_ptr(), pw.len);
        }
        Ok(Self {
            binding: expected,
            account: Pending::restore(pw, until, suspends)?,
        })
    }
}
fn require_root() -> Result<()> {
    // SAFETY: UID getters take no parameters.
    if unsafe { libc::getuid() != 0 || libc::geteuid() != 0 } {
        return Err(DENY);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const PROCESS: i32 = -2;
    const B: Binding = Binding {
        uid: 1000,
        slot: 0,
        volume: [1; 16],
        boot: [2; 16],
    };
    fn issue() -> Vec<u8> {
        Ticket::interactive(B, Secret::take(&mut [42; 24]).unwrap(), |_, _| true)
            .unwrap()
            .seal(PROCESS)
            .unwrap()
    }
    #[test]
    fn one_use_and_binding() {
        let blob = issue();
        assert!(!blob.windows(24).any(|v| v == [42; 24]));
        Ticket::consume(PROCESS, B, &blob)
            .unwrap()
            .authenticate(B, |s| s == [42; 24])
            .unwrap();
        assert!(Ticket::consume(PROCESS, B, &blob).is_err());
        for b in [
            Binding { uid: 1001, ..B },
            Binding { slot: 1, ..B },
            Binding { boot: [3; 16], ..B },
            Binding {
                volume: [4; 16],
                ..B
            },
        ] {
            let blob = issue();
            assert!(Ticket::consume(PROCESS, b, &blob).is_err());
            assert!(Ticket::consume(PROCESS, B, &blob).is_err());
        }
        let mut blob = issue();
        *blob.last_mut().unwrap() ^= 1;
        assert!(Ticket::consume(PROCESS, B, &blob).is_err());
    }
}

#[cfg(test)]
mod transition {
    use super::*;
    use std::{
        process::Command,
        sync::{Arc, Barrier},
    };
    const B: Binding = Binding {
        uid: 1000,
        slot: 0,
        volume: [1; 16],
        boot: [2; 16],
    };
    fn issue(ring: i32) -> Vec<u8> {
        Ticket::interactive(B, Secret::take(&mut [89; 20]).unwrap(), |_, _| true)
            .unwrap()
            .seal(ring)
            .unwrap()
    }
    #[test]
    fn only_one_concurrent_claim() {
        let blob = issue(-2);
        let gate = Arc::new(Barrier::new(8));
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let gate = gate.clone();
                let blob = blob.clone();
                std::thread::spawn(move || {
                    gate.wait();
                    Ticket::consume(-2, B, &blob).is_ok()
                })
            })
            .collect();
        assert_eq!(
            workers
                .into_iter()
                .map(|w| w.join().unwrap() as usize)
                .sum::<usize>(),
            1
        );
    }
    #[test]
    fn expired_or_resumed_ticket_is_not_restored() {
        assert!(Pending::restore(Secret::take(&mut [9]).unwrap(), Duration::ZERO, 0).is_err());
        assert!(
            Pending::restore(
                Secret::take(&mut [9]).unwrap(),
                boottime().unwrap() + Duration::from_secs(30),
                u64::MAX
            )
            .is_err()
        );
    }
    #[test]
    fn cross_exec() {
        // Run both sides in a disposable session keyring, with no UID keyring writes.
        if std::env::var_os("DF_TEST_CONSUMER").is_some() {
            use std::io::Read;
            let mut blob = vec![];
            std::io::stdin().take(5000).read_to_end(&mut blob).unwrap();
            Ticket::consume(-3, B, &blob)
                .unwrap()
                .authenticate(B, |s| s == [89; 20])
                .unwrap();
            return;
        }
        let status = std::thread::spawn(|| {
            use std::io::Write;
            use std::process::Stdio;
            // SAFETY: create an anonymous session keyring for this test thread only.
            assert!(
                unsafe {
                    libc::syscall(
                        libc::SYS_keyctl,
                        libc::KEYCTL_JOIN_SESSION_KEYRING,
                        std::ptr::null::<u8>(),
                    )
                } > 0
            );
            let blob = issue(-3);
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "handoff::transition::cross_exec"])
                .env("DF_TEST_CONSUMER", "1")
                .stdin(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(&blob).unwrap();
            let status = child.wait().unwrap();
            assert!(Ticket::consume(-3, B, &blob).is_err());
            status
        })
        .join()
        .unwrap();
        assert!(status.success());
    }
}
