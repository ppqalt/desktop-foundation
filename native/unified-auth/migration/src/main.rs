//! User-only offline staging. Never open the live collection for writing.
use oo7::{Secret, file::UnlockedKeyring as Ring};
use std::{
    env, fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
use zeroize::Zeroizing;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const NAME: &str = "oo7.keyring-encryption-password";
const ATTR: &[(&str, &str)] = &[("df", "login-recovery")];

fn read(mut command: Command) -> Result<Secret> {
    let out = command.stdin(Stdio::inherit()).output()?;
    let bytes = Zeroizing::new(out.stdout);
    if !out.status.success() || bytes.is_empty() || bytes.len() > 4092 || bytes.contains(&0) {
        return Err("Missing or invalid secret".into());
    }
    Ok(Secret::blob(&bytes[..]))
}
fn ask() -> Result<Secret> {
    let mut c = Command::new("/usr/bin/systemd-ask-password");
    c.args([
        "--echo=no",
        "-n",
        "Original oo7 Login password (before DF migration):",
    ]);
    read(c)
}
fn decrypt(path: &Path) -> Result<Secret> {
    let mut c = Command::new("/usr/bin/systemd-creds");
    c.args(["decrypt", "--user"]).arg(path).arg("-");
    read(c)
}
fn encrypt(key: &Secret, path: &Path, trial: bool) -> Result<()> {
    let mut cmd = Command::new("/usr/bin/systemd-creds");
    cmd.args(["encrypt", "--user"]);
    if trial {
        cmd.arg("--not-after=+5min");
    }
    let mut child = cmd.arg("-").arg(path).stdin(Stdio::piped()).spawn()?;
    let sent = child.stdin.take().unwrap().write_all(key.as_bytes());
    if !child.wait()?.success() || sent.is_err() || decrypt(path)?.as_bytes() != key.as_bytes() {
        return Err("Credential round trip failed".into());
    }
    Ok(())
}
async fn recover(dir: &Path, old: Secret) -> Result<Secret> {
    let ring = Ring::load(dir.join("keyrings/v1/recovery.keyring"), Some(old)).await?;
    Ok(ring
        .lookup_item(&ATTR)
        .await?
        .ok_or("Missing recovery record")?
        .secret())
}
async fn rotate(dir: &Path, old: Secret) -> Result<Secret> {
    let path = dir.join("candidate");
    let ring = Ring::load(&path, Some(old.clone())).await?;
    let before = ring.items().await?;
    if before.len() != ring.n_items().await || before.is_empty() {
        return Err("Cannot verify an empty or damaged Login collection".into());
    }
    // Text-safe encoding for oo7, systemd and the boot credential protocol.
    let random = Secret::random()?;
    let mut encoded = Zeroizing::new([0u8; 64]);
    for (pair, b) in encoded
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(random.as_bytes())
    {
        const HEX: &[u8] = b"0123456789abcdef";
        pair[0] = HEX[(b >> 4) as usize];
        pair[1] = HEX[(b & 15) as usize];
    }
    let key = Secret::blob(&encoded[..]);
    let recovery = Ring::open_at(dir, "recovery", Some(old.clone())).await?;
    recovery
        .create_item("DF Login recovery", &ATTR, key.clone(), false)
        .await?;
    if recover(dir, old).await?.as_bytes() != key.as_bytes() {
        return Err("Recovery check failed".into());
    }
    ring.change_secret(key.clone()).await?;
    let reopened = Ring::load(path, Some(key.clone())).await?;
    let after = reopened.items().await?;
    if before.len() != after.len()
        || after.len() != reopened.n_items().await
        || before.iter().zip(after).any(|(a, b)| {
            a.label() != b.label()
                || a.attributes() != b.attributes()
                || a.secret().as_bytes() != b.secret().as_bytes()
        })
    {
        return Err("Re-encryption changed collection contents".into());
    }
    Ok(key)
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    // SAFETY: process-local restrictions before reading any credential.
    unsafe {
        libc::umask(0o077);
        if libc::geteuid() == 0 || libc::prctl(libc::PR_SET_DUMPABLE, 0) != 0 {
            return Err("Run as desktop user".into());
        }
    }
    let args: Vec<_> = env::args_os().collect();
    if args.len() != 4 {
        return Err("Expected operation, private directory and credential path".into());
    }
    let dir = Path::new(&args[2]);
    let cred = Path::new(&args[3]);
    let key = match args[1].to_str() {
        Some("rotate") => rotate(dir, ask()?).await?,
        Some("reuse") => decrypt(cred)?,
        Some("recover") => recover(dir, ask()?).await?,
        _ => return Err("Unknown migration operation".into()),
    };
    Ring::load(dir.join("candidate"), Some(key.clone())).await?;
    if args[1] != "reuse" {
        encrypt(&key, cred, false)?;
    }
    if args[1] != "recover" {
        let trial = tempfile::tempdir_in(dir)?;
        let file = trial.path().join(NAME);
        encrypt(&key, &file, true)?;
        use std::io::IsTerminal;
        if std::io::stdout().is_terminal() {
            return Err("Expected private deployment pipe".into());
        }
        std::io::stdout().write_all(&fs::read(file)?)?;
    }
    Ok(())
}
