//! Optional PAM token provider. Always return PAM_IGNORE. Only the existing
//! distribution auth/account/session modules can grant access.
use super::{Secret, trial::Trial};
use std::ffi::{CStr, c_int, c_void};
const IGNORE: c_int = 25;
#[link(name = "pam")]
unsafe extern "C" {
    fn pam_get_item(p: *mut c_void, item: c_int, value: *mut *const c_void) -> c_int;
    fn pam_set_item(p: *mut c_void, item: c_int, value: *const c_void) -> c_int;
}
fn offer(p: *mut c_void) -> Option<()> {
    let item = |n| {
        let mut v = std::ptr::null();
        // SAFETY: pamh comes from libpam for this authentication call.
        if unsafe { pam_get_item(p, n, &mut v) } != 0 {
            return None;
        }
        Some(v)
    };
    let matches = |n, s: &[u8]| {
        let Some(v) = item(n) else { return false };
        // SAFETY: PAM_SERVICE, PAM_USER, PAM_TTY return borrowed C strings.
        !v.is_null() && unsafe { CStr::from_ptr(v.cast()) }.to_bytes() == s
    };
    if !matches(1, b"greetd")
        || !(matches(3, b"tty1") || matches(3, b"/dev/tty1"))
        || !item(6)?.is_null()
    {
        return None;
    }
    let trial = Trial::load().ok()?;
    if !matches(2, trial.user.as_bytes()) {
        return None;
    }
    let account = std::ffi::CString::new(trial.user.as_str()).ok()?;
    let mut entry = std::mem::MaybeUninit::uninit();
    let mut buf = [0i8; 16384];
    let mut found = std::ptr::null_mut();
    // SAFETY: pointers remain valid through getpwnam_r and the UID comparison.
    if unsafe {
        libc::getpwnam_r(
            account.as_ptr(),
            entry.as_mut_ptr(),
            buf.as_mut_ptr(),
            buf.len(),
            &mut found,
        ) != 0
            || found.is_null()
            || (*found).pw_uid != trial.binding.uid
    } {
        return None;
    }
    let ticket = trial.claim().ok()?;
    let result = ticket.account.use_secret(|pw| {
        let token = Secret::allocate(pw.len + 1)?;
        // SAFETY: fresh mapping is zero-filled, pam_set_item copies the token.
        unsafe {
            std::ptr::copy_nonoverlapping(pw.ptr.as_ptr(), token.ptr.as_ptr(), pw.len);
            if pam_set_item(p, 6, token.ptr.as_ptr().cast()) != 0 {
                return Err(super::Failure::Authentication);
            }
        }
        Ok(())
    });
    if result.is_ok() {
        remember(p, ticket);
    }
    if result.is_err() {
        // SAFETY: clear on expiry during token copy.
        unsafe {
            pam_set_item(p, 6, std::ptr::null());
        }
    }
    Some(())
}
#[unsafe(no_mangle)]
extern "C" fn pam_sm_authenticate(
    p: *mut c_void,
    _flags: c_int,
    _argc: c_int,
    _argv: *const *const i8,
) -> c_int {
    if !p.is_null() {
        let _ = std::panic::catch_unwind(|| offer(p));
    }
    IGNORE
}
#[unsafe(no_mangle)]
extern "C" fn pam_sm_setcred(_: *mut c_void, _: c_int, _: c_int, _: *const *const i8) -> c_int {
    IGNORE
}

// Keep only sealed bytes in PAM data. The session hook runs after auth and
// account checks. The kernel key expires even if the PAM client stops responding.
struct Delivery {
    user: String,
    uid: u32,
    until: u64,
    suspends: u64,
    encrypted: Vec<u8>,
}
const DATA: &CStr = c"df.unified.oo7.v1";
unsafe extern "C" {
    fn pam_set_data(
        p: *mut c_void,
        name: *const i8,
        value: *mut c_void,
        cleanup: extern "C" fn(*mut c_void, *mut c_void, c_int),
    ) -> c_int;
    fn pam_get_data(p: *mut c_void, name: *const i8, value: *mut *const c_void) -> c_int;
}
extern "C" fn release(_: *mut c_void, data: *mut c_void, _: c_int) {
    // SAFETY: libpam calls cleanup once for each successful pam_set_data.
    unsafe {
        drop(Box::from_raw(data.cast::<Delivery>()));
    }
}
fn remember(p: *mut c_void, ticket: super::Ticket) -> Option<()> {
    let trial = Trial::load().ok()?;
    if ticket.binding != trial.binding {
        return None;
    }
    let uid = ticket.binding.uid;
    // No second copy of the account token when the independent envelope is absent.
    super::trial::enrollment_dir(uid).ok()?;
    let (until, suspends) = ticket.account.stamp().ok()?;
    let encrypted = ticket.seal_for_boot().ok()?;
    let data = Box::into_raw(Box::new(Delivery {
        user: trial.user,
        uid,
        until,
        suspends,
        encrypted,
    }))
    .cast();
    // SAFETY: the handle owns data only on success.
    if unsafe { pam_set_data(p, DATA.as_ptr(), data, release) } != 0 {
        release(p, data, 0);
    }
    Some(())
}
fn deliver(p: *mut c_void) -> Option<()> {
    let mut raw = std::ptr::null();
    let mut user = std::ptr::null();
    // SAFETY: libpam retains the data and PAM_USER until the handle is ended.
    let d = unsafe {
        if pam_get_data(p, DATA.as_ptr(), &mut raw) != 0
            || raw.is_null()
            || pam_get_item(p, 2, &mut user) != 0
            || user.is_null()
        {
            return None;
        }
        let d = &*raw.cast::<Delivery>();
        if CStr::from_ptr(user.cast()).to_bytes() != d.user.as_bytes() {
            return None;
        }
        d
    };
    let trial = Trial::load().ok()?;
    if trial.binding.uid != d.uid
        || trial.user != d.user
        || super::boottime().ok()?.as_nanos() >= u128::from(d.until)
        || super::expiry::suspend_count().ok()? != d.suspends
    {
        return None;
    }
    let ticket = super::Ticket::consume_boot(trial.binding, &d.encrypted).ok()?;
    let dir = super::trial::enrollment_dir(d.uid).ok()?;
    let key = super::enrollment::unlock(
        &dir,
        super::VerifiedLogin {
            uid: d.uid,
            account: ticket.account,
        },
    )
    .ok()?;
    let encrypted = key.encrypt_for(d.uid).ok()?;
    super::trial::publish_credential(d.uid, &encrypted).ok()
}
#[unsafe(no_mangle)]
extern "C" fn pam_sm_open_session(
    p: *mut c_void,
    _: c_int,
    _: c_int,
    _: *const *const i8,
) -> c_int {
    if !p.is_null() {
        let _ = std::panic::catch_unwind(|| deliver(p));
    }
    IGNORE
}
#[unsafe(no_mangle)]
extern "C" fn pam_sm_close_session(
    _: *mut c_void,
    _: c_int,
    _: c_int,
    _: *const *const i8,
) -> c_int {
    IGNORE
}
