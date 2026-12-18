//! An idle handoff cannot retain the login password beyond its deadline.
use super::{Failure, Result, Secret, boottime};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub(super) fn suspend_count() -> Result<u64> {
    std::fs::read_to_string("/sys/power/suspend_stats/success")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .ok_or(Failure::Authentication)
}

#[derive(Clone, Copy)]
struct Deadline {
    until: Duration,
    suspends: u64,
    counter: fn() -> Result<u64>,
}
impl Deadline {
    fn remaining(self) -> Result<Duration> {
        if (self.counter)()? != self.suspends {
            return Err(Failure::Authentication);
        }
        self.until
            .checked_sub(boottime()?)
            .filter(|d| !d.is_zero())
            .ok_or(Failure::Authentication)
    }
}

// SAFETY: Secret exclusively owns an anonymous mapping. It has no thread-local
// resources. Access by the timer and the consuming thread is serialized below.
unsafe impl Send for Secret {}

pub(super) struct Pending {
    value: Arc<Mutex<Option<Secret>>>,
    deadline: Deadline,
    cancel: mpsc::Sender<()>,
    worker: Option<JoinHandle<()>>,
}
impl Pending {
    pub(super) fn new(secret: Secret) -> Result<Self> {
        Self::start(secret, Duration::from_secs(90), suspend_count)
    }
    fn start(secret: Secret, ttl: Duration, counter: fn() -> Result<u64>) -> Result<Self> {
        let deadline = Deadline {
            until: boottime()? + ttl,
            suspends: counter()?,
            counter,
        };
        Self::spawn(secret, deadline)
    }
    pub(super) fn stamp(&self) -> Result<(u64, u64)> {
        self.remaining()?;
        Ok((
            self.deadline
                .until
                .as_nanos()
                .try_into()
                .map_err(|_| Failure::Authentication)?,
            self.deadline.suspends,
        ))
    }
    pub(super) fn restore(secret: Secret, until: Duration, suspends: u64) -> Result<Self> {
        Self::spawn(
            secret,
            Deadline {
                until,
                suspends,
                counter: suspend_count,
            },
        )
    }
    fn spawn(secret: Secret, deadline: Deadline) -> Result<Self> {
        deadline.remaining()?;
        let value = Arc::new(Mutex::new(Some(secret)));
        let copy = Arc::clone(&value);
        let (cancel, rx) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("df-expiry".into())
            .spawn(move || {
                while let Ok(left) = deadline.remaining() {
                    if !matches!(
                        rx.recv_timeout(left.min(Duration::from_millis(250))),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        break;
                    }
                }
                // Even a panicking consumer must not prevent erasure.
                copy.lock().unwrap_or_else(|e| e.into_inner()).take();
            })
            .map_err(|_| Failure::Authentication)?;
        Ok(Self {
            value,
            deadline,
            cancel,
            worker: Some(worker),
        })
    }
    pub(super) fn remaining(&self) -> Result<Duration> {
        self.deadline.remaining()
    }
    pub(super) fn use_secret<T>(&self, f: impl FnOnce(&Secret) -> Result<T>) -> Result<T> {
        let guard = self.value.lock().map_err(|_| Failure::Authentication)?;
        self.deadline.remaining()?;
        let outcome = f(guard.as_ref().ok_or(Failure::Authentication)?)?;
        self.deadline.remaining()?;
        Ok(outcome)
    }
}
impl Drop for Pending {
    fn drop(&mut self) {
        let _ = self.cancel.send(());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    fn fixture() -> Secret {
        Secret::take(&mut [42]).unwrap()
    }
    #[test]
    fn idle_expiry_erases_without_a_consumer() {
        let pending = Pending::start(fixture(), Duration::from_millis(30), || Ok(0)).unwrap();
        for _ in 0..100 {
            if pending.value.lock().unwrap().is_none() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(pending.value.lock().unwrap().is_none());
        assert!(
            pending
                .use_secret::<()>(|_| panic!("expired credential reached PAM"))
                .is_err()
        );
    }
    #[test]
    fn cancellation_erases_synchronously() {
        let pending = Pending::start(fixture(), Duration::from_secs(90), || Ok(0)).unwrap();
        let retained = Arc::clone(&pending.value);
        drop(pending);
        assert!(retained.lock().unwrap().is_none());
    }
    #[test]
    fn resume_during_callback_discards_result() {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let pending = Pending::start(fixture(), Duration::from_secs(90), || {
            Ok(COUNT.load(Ordering::SeqCst))
        })
        .unwrap();
        assert!(
            pending
                .use_secret(|_| {
                    COUNT.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                })
                .is_err()
        );
        assert!(
            pending
                .use_secret::<()>(|_| panic!("credential reused after suspend"))
                .is_err()
        );
    }
}
