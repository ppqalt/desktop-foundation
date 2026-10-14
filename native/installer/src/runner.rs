use crate::{CommandSpec, Output, Runner};
use std::{
    io::Read,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// Probe output is bounded and drained even when the producer exceeds the limit.
/// Package transactions inherit the terminal and have no artificial timeout.
pub struct SystemRunner {
    pub timeout: Duration,
    pub output_limit: usize,
}
impl Default for SystemRunner {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(15),
            output_limit: 1024 * 1024,
        }
    }
}
fn capture(mut stream: impl Read, limit: usize) -> std::io::Result<(Vec<u8>, bool)> {
    let mut result = Vec::new();
    let mut buf = [0; 8192];
    let mut overflow = false;
    loop {
        let count = stream.read(&mut buf)?;
        if count == 0 {
            break;
        }
        let keep = count.min(limit.saturating_sub(result.len()));
        result.extend_from_slice(&buf[..keep]);
        overflow |= keep < count;
    }
    Ok((result, overflow))
}
impl Runner for SystemRunner {
    fn run(&mut self, spec: &CommandSpec) -> Result<Output, String> {
        if spec.program.contains('\0') || spec.args.iter().any(|a| a.contains('\0')) {
            return Err("NUL in command arguments".into());
        }
        let mut cmd = Command::new(&spec.program);
        // Stable English metadata without Qt's ASCII-locale warning in JSON stdout.
        cmd.args(&spec.args).env("LC_ALL", "C.UTF-8");
        if let Some(path) = &spec.cwd {
            cmd.current_dir(path);
        }
        if spec.interactive {
            let status = cmd
                .status()
                .map_err(|e| format!("Cannot start {}: {e}", spec.program))?;
            return Ok(Output {
                success: status.success(),
                code: status.code(),
                ..Output::default()
            });
        }
        // A process group lets timeout cleanup include descendants holding output pipes.
        use std::os::unix::process::CommandExt;
        cmd.process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Cannot start {}: {e}", spec.program))?;
        let stdout = child.stdout.take().ok_or("Missing stdout pipe")?;
        let stderr = child.stderr.take().ok_or("Missing stderr pipe")?;
        let limit = self.output_limit;
        let a = thread::spawn(move || capture(stdout, limit));
        let b = thread::spawn(move || capture(stderr, limit));
        let start = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                break Some(status);
            }
            if start.elapsed() >= self.timeout {
                // SAFETY: negative pid addresses the new child process group, not our own.
                unsafe {
                    libc::kill(-(child.id() as i32), libc::SIGKILL);
                }
                let _ = child.wait();
                break None;
            }
            thread::sleep(Duration::from_millis(20));
        };
        // Also release inherited pipes if a completed probe detached a descendant.
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
        let (stdout, overflow_a) = a
            .join()
            .map_err(|_| "stdout reader failed")?
            .map_err(|e| e.to_string())?;
        let (stderr, overflow_b) = b
            .join()
            .map_err(|_| "stderr reader failed")?
            .map_err(|e| e.to_string())?;
        let status =
            status.ok_or_else(|| format!("{} timed out after {:?}", spec.program, self.timeout))?;
        if overflow_a || overflow_b {
            return Err(format!("{} output exceeded {} bytes", spec.program, limit));
        }
        Ok(Output {
            success: status.success(),
            code: status.code(),
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_arguments() {
        let out = SystemRunner::default()
            .run(&CommandSpec::new("printf", ["%s", "space $() ; literal"]))
            .unwrap();
        assert_eq!(out.stdout, "space $() ; literal");
    }
    #[test]
    fn probes_use_utf8_locale() {
        let result = SystemRunner::default()
            .run(&CommandSpec::new("locale", ["charmap"]))
            .unwrap();
        assert!(result.success);
        assert_eq!(result.stdout.trim(), "UTF-8");
    }
    #[test]
    fn bounded_output_and_timeout() {
        let mut r = SystemRunner {
            timeout: Duration::from_millis(70),
            output_limit: 4,
        };
        assert!(
            r.run(&CommandSpec::new("printf", ["12345"]))
                .unwrap_err()
                .contains("exceeded")
        );
        assert!(
            r.run(&CommandSpec::new("sleep", ["10"]))
                .unwrap_err()
                .contains("timed out")
        );
    }
}
