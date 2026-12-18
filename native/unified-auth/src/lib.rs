//! Unified authentication primitives. No system configuration or login bypass.
//! Only a trusted login process should create a ticket, after an interactive
//! root-volume unlock. Never deserialize tickets from user-controlled data.
use std::io::{self, Write};
use std::time::Duration;
mod activate;
mod expiry;
mod handoff;
mod helper;
mod root;
use expiry::Pending;

// Count suspended time as well. A suspend must not extend credential validity.
fn boottime() -> Result<Duration> {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the kernel initializes a writable timespec.
    if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut ts) } != 0 {
        return Err(Failure::Authentication);
    }
    Ok(Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32))
}

#[link(name = "sodium")]
unsafe extern "C" {
    fn sodium_init() -> i32;
    fn sodium_mlock(p: *mut u8, len: usize) -> i32;
    fn sodium_munlock(p: *mut u8, len: usize) -> i32;
    fn sodium_memzero(p: *mut u8, len: usize);
    fn sodium_memcmp(a: *const u8, b: *const u8, len: usize) -> i32;
    fn randombytes_buf(p: *mut u8, len: usize);
    fn crypto_pwhash_alg_argon2id13() -> i32;
    fn crypto_pwhash(
        out: *mut u8,
        len: u64,
        pw: *const u8,
        pwlen: u64,
        salt: *const u8,
        ops: u64,
        mem: usize,
        alg: i32,
    ) -> i32;
    fn crypto_secretbox_easy(
        out: *mut u8,
        msg: *const u8,
        len: u64,
        nonce: *const u8,
        key: *const u8,
    ) -> i32;
    fn crypto_secretbox_open_easy(
        out: *mut u8,
        msg: *const u8,
        len: u64,
        nonce: *const u8,
        key: *const u8,
    ) -> i32;
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    SharedKeyringPassword,
    Invalid,
    LockedMemory,
    Derivation,
    Authentication,
    Keyring,
}
type Result<T> = std::result::Result<T, Failure>;

// Dedicated pages avoid two small allocations sharing a page that munlock
// would inadvertently unlock for both. Never derive Debug or Clone.
pub struct Secret {
    ptr: std::ptr::NonNull<u8>,
    len: usize,
}
impl Secret {
    fn allocate(len: usize) -> Result<Self> {
        if !(1..=4096).contains(&len) {
            return Err(Failure::Invalid);
        }
        // SAFETY: private anonymous page, no aliases before ownership transfer.
        unsafe {
            if sodium_init() < 0 {
                return Err(Failure::LockedMemory);
            }
            let p = libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                -1,
                0,
            );
            if p == libc::MAP_FAILED {
                return Err(Failure::LockedMemory);
            }
            if sodium_mlock(p.cast(), len) != 0
                || libc::madvise(p, len, libc::MADV_DONTDUMP) != 0
                || libc::madvise(p, len, libc::MADV_WIPEONFORK) != 0
            {
                libc::munmap(p, len);
                return Err(Failure::LockedMemory);
            }
            Ok(Self {
                ptr: std::ptr::NonNull::new(p.cast()).unwrap(),
                len,
            })
        }
    }
    pub fn take(input: &mut [u8]) -> Result<Self> {
        let result = Self::allocate(input.len());
        // SAFETY: input and the fresh mapping are disjoint, equally sized.
        unsafe {
            if let Ok(secret) = &result {
                std::ptr::copy_nonoverlapping(input.as_ptr(), secret.ptr.as_ptr(), input.len());
            }
            sodium_memzero(input.as_mut_ptr(), input.len());
        }
        result
    }
    fn bytes(&self) -> &[u8] {
        // SAFETY: self owns the initialized mapping for this borrow.
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }
    fn key(&self, salt: &[u8; 16]) -> Result<Self> {
        let out = Self::allocate(32)?;
        // SAFETY: sizes match libsodium Argon2id and secretbox constants.
        let rc = unsafe {
            crypto_pwhash(
                out.ptr.as_ptr(),
                32,
                self.ptr.as_ptr(),
                self.len as u64,
                salt.as_ptr(),
                3,
                128 * 1024 * 1024,
                crypto_pwhash_alg_argon2id13(),
            )
        };
        if rc != 0 {
            return Err(Failure::Derivation);
        }
        Ok(out)
    }
}
impl Drop for Secret {
    fn drop(&mut self) {
        // SAFETY: exclusive final access. sodium_munlock wipes before unlocking.
        unsafe {
            sodium_munlock(self.ptr.as_ptr(), self.len);
            libc::munmap(self.ptr.as_ptr().cast(), self.len);
        }
    }
}

const MAGIC: &[u8; 4] = b"DFK1";
const HEADER: usize = 4 + 4 + 16 + 24;
const MAC: usize = 16;
// Bind the account to the ciphertext with authenticated additional data
// encoded as the first four bytes of the encrypted message.
pub fn wrap(uid: u32, account: &Secret, login: &Secret) -> Result<Vec<u8>> {
    if uid == 0 || login.len > 4092 {
        return Err(Failure::Invalid);
    }
    // SAFETY: compare only equal-sized initialized mappings.
    if account.len == login.len
        && unsafe { sodium_memcmp(account.ptr.as_ptr(), login.ptr.as_ptr(), login.len) } == 0
    {
        return Err(Failure::SharedKeyringPassword);
    }
    let mut blob = vec![0; HEADER + MAC + 4 + login.len];
    blob[..4].copy_from_slice(MAGIC);
    blob[4..8].copy_from_slice(&uid.to_le_bytes());
    // SAFETY: 16-byte salt followed by independent 24-byte nonce.
    unsafe { randombytes_buf(blob[8..].as_mut_ptr(), 40) }
    let key = account.key(blob[8..24].try_into().unwrap())?;
    let msg = Secret::allocate(login.len + 4)?;
    // SAFETY: destination includes the uid prefix and full password.
    unsafe {
        std::ptr::copy_nonoverlapping(blob[4..].as_ptr(), msg.ptr.as_ptr(), 4);
        std::ptr::copy_nonoverlapping(login.ptr.as_ptr(), msg.ptr.as_ptr().add(4), login.len);
        if crypto_secretbox_easy(
            blob[HEADER..].as_mut_ptr(),
            msg.ptr.as_ptr(),
            msg.len as u64,
            blob[24..].as_ptr(),
            key.ptr.as_ptr(),
        ) != 0
        {
            return Err(Failure::Keyring);
        }
    }
    Ok(blob)
}

pub struct KeyringSecret(Secret);
impl KeyringSecret {
    /// Deliver only to a pipe created for a trusted oo7 child, never a socket
    /// chosen by the desktop session.
    pub fn deliver(self, mut pipe: std::process::ChildStdin) -> io::Result<()> {
        pipe.write_all(&self.0.bytes()[4..])
    }
}
pub struct VerifiedLogin {
    uid: u32,
    account: Pending,
}
impl VerifiedLogin {
    pub fn keyring(self, blob: &[u8]) -> Result<KeyringSecret> {
        if !(HEADER + MAC + 5..=HEADER + MAC + 4096).contains(&blob.len())
            || &blob[..4] != MAGIC
            || blob[4..8] != self.uid.to_le_bytes()
        {
            return Err(Failure::Invalid);
        }
        let key = self
            .account
            .use_secret(|secret| secret.key(blob[8..24].try_into().unwrap()))?;
        let msg = Secret::allocate(blob.len() - HEADER - MAC)?;
        // SAFETY: checked header and ciphertext bounds; output excludes MAC.
        let rc = unsafe {
            crypto_secretbox_open_easy(
                msg.ptr.as_ptr(),
                blob[HEADER..].as_ptr(),
                (blob.len() - HEADER) as u64,
                blob[24..].as_ptr(),
                key.ptr.as_ptr(),
            )
        };
        if rc != 0 || msg.bytes()[..4] != self.uid.to_le_bytes() {
            return Err(Failure::Keyring);
        }
        Ok(KeyringSecret(msg))
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub uid: u32,
    pub boot: [u8; 16],
    pub volume: [u8; 16],
    pub slot: u8,
}
pub struct Ticket {
    binding: Binding,
    account: Pending,
}
impl Ticket {
    /// Caller must establish interactive origin. No ticket for recovery,
    /// token unlock, resume, secondary volumes or cached passwords.
    pub fn interactive(
        binding: Binding,
        account: Secret,
        verify_disk: impl FnOnce(&[u8], u8) -> bool,
    ) -> Result<Self> {
        if binding.uid == 0
            || binding.slot >= 32
            || binding.boot == [0; 16]
            || binding.volume == [0; 16]
            || account.bytes().contains(&0)
            || !verify_disk(account.bytes(), binding.slot)
        {
            return Err(Failure::Invalid);
        }
        Ok(Self {
            binding,
            account: Pending::new(account)?,
        })
    }
    // Consume on all outcomes, including a failed or cancelled PAM attempt.
    pub fn authenticate(
        self,
        expected: Binding,
        pam: impl FnOnce(&[u8]) -> bool,
    ) -> Result<VerifiedLogin> {
        if self.binding != expected || !self.account.use_secret(|secret| Ok(pam(secret.bytes())))? {
            return Err(Failure::Authentication);
        }
        Ok(VerifiedLogin {
            uid: expected.uid,
            account: self.account,
        })
    }
}

fn uuid(value: &str) -> Result<[u8; 16]> {
    let value = value.trim_end_matches('\n');
    if value.len() != 36
        || !value.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
    {
        return Err(Failure::Invalid);
    }
    let n = u128::from_str_radix(&value.replace('-', ""), 16).map_err(|_| Failure::Invalid)?;
    if n == 0 {
        return Err(Failure::Invalid);
    }
    Ok(n.to_be_bytes())
}

impl Binding {
    /// Bind an already identified volume to the running kernel boot. The
    /// caller still has to establish the origin of the interactive unlock.
    pub fn current(uid: u32, slot: u8, volume_uuid: &str) -> Result<Self> {
        let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .map_err(|_| Failure::Authentication)?;
        Ok(Self {
            uid,
            slot,
            boot: uuid(&boot)?,
            volume: uuid(volume_uuid)?,
        })
    }
}
#[test]
fn rejects_ambiguous_volume_identifiers() {
    assert!(uuid("00000000-0000-0000-0000-000000000000").is_err());
    assert!(uuid("abcd").is_err());
    assert!(uuid("10000000-0000-0000-0000-000000000000\nextra").is_err());
    assert_eq!(uuid("01010101-0101-0101-0101-010101010101\n"), Ok([1; 16]));
}
pub mod enrollment;
mod pam;
pub mod provision;
pub mod trial;
