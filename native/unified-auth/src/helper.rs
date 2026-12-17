use super::{Binding, Failure, Result, Ticket, VerifiedLogin, expiry::Pending};
use std::{
    io::Write,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

impl Ticket {
    /// Only for a trusted, fixed helper which validates both PAM authentication
    /// and account policy. Never derive the executable or arguments from IPC.
    pub fn authenticate_helper(self, expected: Binding, command: Command) -> Result<VerifiedLogin> {
        self.run_helper(expected, command, Duration::from_secs(10))
    }

    fn run_helper(
        self,
        expected: Binding,
        mut command: Command,
        limit: Duration,
    ) -> Result<VerifiedLogin> {
        if self.binding != expected || !std::path::Path::new(command.get_program()).is_absolute() {
            return Err(Failure::Authentication);
        }
        let start = Instant::now();
        self.account.remaining()?;
        let mut child = command
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| Failure::Authentication)?;
        let result = verify(&self.account, &mut child, start, limit);
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        result?;
        Ok(VerifiedLogin {
            uid: expected.uid,
            account: self.account,
        })
    }
}

fn verify(
    account: &Pending,
    child: &mut std::process::Child,
    start: Instant,
    limit: Duration,
) -> Result<()> {
    let mut pipe = child.stdin.take().ok_or(Failure::Authentication)?;
    // A single write of at most 4096 bytes into a fresh Linux pipe.
    // Release the credential lock before waiting for the helper.
    account.use_secret(|s| {
        if start.elapsed() >= limit {
            return Err(Failure::Authentication);
        }
        pipe.write_all(s.bytes())
            .map_err(|_| Failure::Authentication)
    })?;
    drop(pipe);
    loop {
        let left = account
            .remaining()?
            .min(limit.saturating_sub(start.elapsed()));
        if left.is_zero() {
            return Err(Failure::Authentication);
        }
        if let Some(status) = child.try_wait().map_err(|_| Failure::Authentication)? {
            account.remaining()?;
            return if status.success() && start.elapsed() < limit {
                Ok(())
            } else {
                Err(Failure::Authentication)
            };
        }
        std::thread::sleep(left.min(Duration::from_millis(10)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Secret;
    #[test]
    fn stalled_or_failed_helper_consumes_attempt() {
        let b = Binding {
            uid: 1000,
            slot: 0,
            volume: [1; 16],
            boot: [2; 16],
        };
        let ticket =
            || Ticket::interactive(b, Secret::take(&mut [42]).unwrap(), |_, _| true).unwrap();
        let mut slow = Command::new("/usr/bin/sleep");
        slow.arg("5");
        let start = Instant::now();
        assert!(
            ticket()
                .run_helper(b, slow, Duration::from_millis(50))
                .is_err()
        );
        assert!(start.elapsed() < Duration::from_secs(2));
        for cmd in ["/usr/bin/false", "true", "/nonexistent/df-helper"] {
            assert!(ticket().authenticate_helper(b, Command::new(cmd)).is_err());
        }
        assert!(
            ticket()
                .authenticate_helper(Binding { slot: 1, ..b }, Command::new("/usr/bin/true"))
                .is_err()
        );
    }
}
