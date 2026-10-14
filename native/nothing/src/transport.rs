// SPDX-License-Identifier: AGPL-3.0-only
//! Bounded RFCOMM acquisition and local ownership, without disconnecting other clients.
use bluer::rfcomm::{Profile, ProfileHandle, Role, Stream};
use futures::StreamExt;
use std::{
    error::Error,
    fmt,
    fs::{self, File, OpenOptions},
    future::Future,
    io,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
    pin::Pin,
};
use tokio::time::{Duration, Instant, sleep, timeout_at};

pub const UUID: &str = "aeac4a03-dff5-498f-843a-34487cf133eb";
pub type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;
pub type Closed = Pin<Box<dyn Future<Output = ()> + Send>>;

#[derive(Debug)]
pub struct Failure {
    pub code: &'static str,
    pub message: String,
    pub retryable: bool,
    pub attempts: usize,
}
impl Failure {
    pub fn new(code: &'static str, message: impl Into<String>, retryable: bool) -> Self {
        Self {
            code,
            message: message.into(),
            retryable,
            attempts: 0,
        }
    }
    pub fn from_bluez(error: bluer::Error) -> Self {
        let (code, retryable) = match error.kind {
            bluer::ErrorKind::AlreadyConnected => ("already_connected", true),
            bluer::ErrorKind::InProgress => ("connection_in_progress", true),
            bluer::ErrorKind::ConnectionAttemptFailed => ("connection_attempt_failed", true),
            bluer::ErrorKind::NotReady => ("adapter_not_ready", true),
            bluer::ErrorKind::Failed => ("connection_failed", true),
            bluer::ErrorKind::Internal(_) => ("bluez_unavailable", true),
            bluer::ErrorKind::NotAvailable => ("channel_unavailable", false),
            bluer::ErrorKind::NotAuthorized
            | bluer::ErrorKind::NotPermitted
            | bluer::ErrorKind::AuthenticationFailed
            | bluer::ErrorKind::AuthenticationRejected => ("authentication_rejected", false),
            bluer::ErrorKind::DoesNotExist | bluer::ErrorKind::NotFound => {
                ("device_removed", false)
            }
            _ => ("bluez_error", false),
        };
        Self::new(code, error.to_string(), retryable)
    }
}
impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for Failure {}

/// The OS releases this advisory lock even after SIGKILL. No stale PID files,
/// polling, or global DisconnectProfile calls are necessary.
pub struct Ownership(File);
impl Ownership {
    pub async fn acquire_bounded(address: &bluer::Address) -> Result<Self> {
        // A battery probe and popup can overlap briefly. Give the first owner a
        // finite opportunity to finish; a live UI/other client is never evicted.
        for delay in [0, 150, 350] {
            if delay != 0 {
                sleep(Duration::from_millis(delay)).await;
            }
            match Self::acquire(address) {
                Ok(owner) => return Ok(owner),
                Err(error)
                    if error
                        .downcast_ref::<Failure>()
                        .is_some_and(|f| f.code == "local_channel_busy") =>
                {
                    if delay == 350 {
                        return Err(error);
                    }
                }
                Err(error) => return Err(error),
            }
        }
        Err("Control channel ownership wait exhausted".into())
    }
    pub fn acquire(address: &bluer::Address) -> Result<Self> {
        let uid = unsafe { libc::geteuid() };
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join(format!("desktop-foundation-{uid}")));
        if !base.is_absolute() {
            return Err("Bluetooth runtime directory must be absolute".into());
        }
        let directory = base.join("desktop-foundation-nothing");
        if !base.exists() {
            let mut builder = fs::DirBuilder::new();
            builder.mode(0o700);
            builder.create(&base)?;
        }
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        match builder.create(&directory) {
            Ok(()) => (),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error.into()),
        }
        Self::acquire_in(&directory, &address.to_string().replace(':', ""), uid)
    }
    fn acquire_in(directory: &Path, name: &str, uid: u32) -> Result<Self> {
        let metadata = fs::symlink_metadata(directory)?;
        if !metadata.is_dir() || metadata.uid() != uid || metadata.permissions().mode() & 0o077 != 0
        {
            return Err(
                "Bluetooth runtime directory must be private and owned by the current user".into(),
            );
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(directory.join(format!("{name}.lock")))?;
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || metadata.uid() != uid
            || metadata.nlink() != 1
            || metadata.mode() & 0o077 != 0
        {
            return Err(
                "Bluetooth ownership file must be private and owned by the current user".into(),
            );
        }
        match file.try_lock() {
            Ok(()) => Ok(Self(file)),
            Err(std::fs::TryLockError::WouldBlock) => Err(Failure::new("local_channel_busy", "Another Desktop Foundation operation owns this device's controls; it will not be interrupted", false).into()),
            Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
        }
    }
}
impl Drop for Ownership {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub struct Channel {
    pub stream: Stream,
    pub closed: Closed,
    pub attempts: usize,
    // Retain registration until the socket and closure future are released.
    pub _profile: ProfileHandle,
}

/// Accepting NewConnection is definitive success. ConnectProfile's reply may
/// arrive later or report AlreadyConnected, and must never discard an accepted FD.
async fn acquire<C, F, A, T>(mut connect: C, accept: A, deadline: Instant) -> Result<(T, usize)>
where
    C: FnMut() -> F,
    F: Future<Output = std::result::Result<(), Failure>>,
    A: Future<Output = Result<T>>,
{
    tokio::pin!(accept);
    let mut attempts = 0;
    let mut last_failure: Option<Failure> = None;
    let result = async {
        for delay in [0, 150, 400, 900] {
            if delay != 0 {
                tokio::select! {
                    biased;
                    result = &mut accept => return result,
                    _ = sleep(Duration::from_millis(delay)) => (),
                }
            }
            attempts += 1;
            let result = tokio::select! {
                biased;
                result = &mut accept => return result,
                result = connect() => result,
            };
            match result {
                Ok(()) => return accept.await,
                Err(error) if error.retryable => last_failure = Some(error),
                Err(error) => return Err(Box::new(error) as Box<dyn Error + Send + Sync>),
            }
        }
        // A callback can legitimately lag the last AlreadyConnected/InProgress
        // reply. Wait within the original deadline instead of dropping it.
        accept.await
    };
    let result = timeout_at(deadline, result).await;
    match result {
        Ok(Ok(channel)) => Ok((channel, attempts)),
        Ok(Err(error)) => Err(error),
        Err(_) => {
            let last = last_failure
                .map(|e| e.to_string())
                .unwrap_or_else(|| "BlueZ did not deliver a control socket".into());
            let mut error = Failure::new(
                "connection_timeout",
                format!(
                    "{last}; automatic recovery exhausted its deadline without disturbing playback or other control clients"
                ),
                true,
            );
            error.attempts = attempts;
            Err(error.into())
        }
    }
}

pub async fn connect(
    session: &bluer::Session,
    device: &bluer::Device,
    address: bluer::Address,
) -> Result<Channel> {
    let uuid = uuid::Uuid::parse_str(UUID)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut profile = timeout_at(
        deadline,
        session.register_profile(Profile {
            uuid,
            name: Some("Desktop Foundation earbud controls".into()),
            role: Some(Role::Client),
            require_authentication: Some(true),
            auto_connect: Some(false),
            ..Default::default()
        }),
    )
    .await
    .map_err(|_| {
        Failure::new(
            "profile_registration_timeout",
            "BlueZ did not register the control profile within ten seconds",
            true,
        )
    })?
    .map_err(Failure::from_bluez)?;
    let accept = async {
        while let Some(request) = profile.next().await {
            if request.device() == address {
                let closed: Closed = Box::pin(request.closed());
                let socket = request.accept()?;
                return Ok((socket, closed));
            }
            request.reject(bluer::rfcomm::ReqError::Rejected);
        }
        Err(Failure::new(
            "profile_closed",
            "BlueZ closed the registered control profile",
            true,
        )
        .into())
    };
    let ((stream, closed), attempts) = acquire(
        || async {
            device
                .connect_profile(&uuid)
                .await
                .map_err(Failure::from_bluez)
        },
        accept,
        deadline,
    )
    .await?;
    Ok(Channel {
        stream,
        closed,
        attempts,
        _profile: profile,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn accepted_socket_wins_even_when_connect_reply_fails() {
        let result = acquire(
            || async { Err(Failure::new("denied", "late reply", false)) },
            async { Ok(42) },
            Instant::now() + Duration::from_millis(50),
        )
        .await
        .unwrap();
        assert_eq!(result.0, 42);
    }
    #[tokio::test]
    async fn accepted_fd_race_old_join_loses_100_channels_and_acquire_preserves_all() {
        let mut old_failures = 0;
        let mut recovered = 0;
        for _ in 0..100 {
            // Same scheduled callback/reply order in both implementations. The
            // old try_join waited for a late failing reply after accepting FD.
            let old = tokio::try_join!(
                async {
                    tokio::task::yield_now().await;
                    Err::<(), _>(Failure::new("already_connected", "late BlueZ reply", true))
                },
                async { Ok::<_, Failure>(42) },
            );
            old_failures += usize::from(old.is_err());
            let new = acquire(
                || async {
                    tokio::task::yield_now().await;
                    Err(Failure::new("already_connected", "late BlueZ reply", true))
                },
                async { Ok(42) },
                Instant::now() + Duration::from_millis(50),
            )
            .await;
            recovered += usize::from(new.is_ok_and(|(socket, _)| socket == 42));
        }
        assert_eq!(old_failures, 100);
        assert_eq!(recovered, 100);
        println!(
            "synthetic accepted-FD/reply race: old failures={old_failures}/100, candidate preserved={recovered}/100; no hardware latency claim"
        );
    }
    #[tokio::test]
    async fn delayed_socket_survives_already_connected_reply() {
        let result = acquire(
            || async { Err(Failure::new("already_connected", "callback pending", true)) },
            async {
                sleep(Duration::from_millis(20)).await;
                Ok(42)
            },
            Instant::now() + Duration::from_millis(100),
        )
        .await
        .unwrap();
        assert_eq!(result, (42, 1));
    }
    #[tokio::test]
    async fn transient_failure_retries_and_contention_never_retries() {
        let mut count = 0;
        let result: Result<((), usize)> = acquire(
            || {
                count += 1;
                async { Err(Failure::new("busy", "other client", false)) }
            },
            std::future::pending(),
            Instant::now() + Duration::from_millis(20),
        )
        .await;
        assert!(result.is_err());
        assert_eq!(count, 1);
        let mut count = 0;
        let result: Result<((), usize)> = acquire(
            || {
                count += 1;
                async { Err(Failure::new("busy", "local stale setup", true)) }
            },
            std::future::pending(),
            Instant::now() + Duration::from_millis(180),
        )
        .await;
        assert!(result.is_err());
        assert_eq!(count, 2);
        let error = result.unwrap_err();
        let error = error.downcast_ref::<Failure>().unwrap();
        assert_eq!(error.attempts, 2);
    }
    #[test]
    fn ownership_is_exclusive_and_released_without_removing_files() {
        let directory =
            std::env::temp_dir().join(format!("foundation-nothing-lock-{}", std::process::id()));
        let _ = fs::remove_dir(&directory);
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        builder.create(&directory).unwrap();
        let uid = unsafe { libc::geteuid() };
        for _ in 0..100 {
            let owner = Ownership::acquire_in(&directory, "test", uid).unwrap();
            assert!(Ownership::acquire_in(&directory, "test", uid).is_err());
            drop(owner);
        }
        fs::remove_file(directory.join("test.lock")).unwrap();
        fs::remove_dir(directory).unwrap();
    }
    #[test]
    fn ownership_rejects_symlinks_and_public_directories() {
        let directory =
            std::env::temp_dir().join(format!("foundation-nothing-unsafe-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
        let uid = unsafe { libc::geteuid() };
        assert!(Ownership::acquire_in(&directory, "test", uid).is_err());
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink("/dev/null", directory.join("test.lock")).unwrap();
        assert!(Ownership::acquire_in(&directory, "test", uid).is_err());
        fs::remove_file(directory.join("test.lock")).unwrap();
        fs::remove_dir(directory).unwrap();
    }
}
