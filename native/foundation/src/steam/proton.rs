use super::*;
use sha2::{Digest, Sha256};
use std::{io::Read, os::unix::fs::symlink};
const BASE: &str = "https://github.com/CachyOS/proton-cachyos/releases/download";
const API: &str = "https://api.github.com/repos/CachyOS/proton-cachyos/releases?per_page=100";
const MANIFEST: &str = r#""compatibilitytools" {
 "compat_tools" {
  "proton-cachyos-latest" {
   "install_path" "."
   "display_name" "Proton-CachyOS Nightly (DF)"
   "from_oslist" "windows"
   "to_oslist" "linux"
  }
 }
}
"#;
fn arch() -> Result<&'static str> {
    #[cfg(target_arch = "x86_64")]
    {
        // glibc's ISA level accounts for both CPU flags and OS-enabled vector state.
        let out = Command::new("/lib64/ld-linux-x86-64.so.2")
            .arg("--help")
            .env_remove("LD_PRELOAD")
            .env("LC_ALL", "C")
            .output()?;
        if out.status.success()
            && String::from_utf8_lossy(&out.stdout)
                .lines()
                .any(|l| l.trim().starts_with("x86-64-v3 (supported,"))
        {
            return Ok("x86_64_v3");
        }
        Ok("x86_64")
    }
    #[cfg(target_arch = "aarch64")]
    {
        Ok("arm64")
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        Err(invalid("Unsupported Proton architecture"))
    }
}
fn safe(s: &str) -> bool {
    !s.is_empty()
        && s.len() < 160
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        && !s.starts_with('.')
}
fn curl(url: &str) -> Command {
    let mut c = Command::new("/usr/bin/curl");
    c.args([
        "-q",
        "--fail",
        "--silent",
        "--show-error",
        "--location",
        "--proto",
        "=https",
        "--connect-timeout",
        "15",
        "--max-time",
        "900",
        "--retry",
        "2",
        url,
    ]);
    c
}
fn latest(list: &Value, arch: &str) -> Result<(String, Value)> {
    for r in list
        .as_array()
        .ok_or_else(|| invalid("Invalid Proton release index"))?
    {
        let tag = r["tag_name"].as_str().unwrap_or_default();
        if r["draft"] == true
            || !safe(tag)
            || !tag.starts_with("cachyos-")
            || !tag.ends_with("-nightly")
        {
            continue;
        }
        if let Some(asset) = r["assets"].as_array().and_then(|a| {
            a.iter().find(|x| {
                x["name"].as_str().is_some_and(|s| {
                    s.starts_with("proton-cachyos-") && s.ends_with(&format!("-{arch}.tar.xz"))
                })
            })
        }) {
            return Ok((tag.into(), asset.clone()));
        }
    }
    Err(invalid("No compatible official nightly"))
}
pub(super) fn verify(dir: &Path) -> Result<()> {
    if dir.is_symlink()
        || !dir.join("proton").is_file()
        || !dir.join("toolmanifest.vdf").is_file()
        || fs::read_to_string(dir.join("compatibilitytool.vdf"))? != MANIFEST
    {
        return Err(invalid("Incomplete managed Proton tool"));
    }
    Ok(())
}
fn install(dir: &Path, tag: &str, asset: &Value) -> Result<()> {
    let name = asset["name"].as_str().unwrap_or_default();
    let hash = asset["digest"]
        .as_str()
        .and_then(|s| s.strip_prefix("sha256:"))
        .ok_or_else(|| invalid("Missing upstream SHA-256"))?;
    if !safe(name) || !safe(tag) || hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(invalid("Invalid Proton release metadata"));
    }
    let cache = dir.parent().unwrap().join(format!("{hash}.tar.xz"));
    if !cache.exists()
        && !curl(&format!("{BASE}/{tag}/{name}"))
            .arg("-o")
            .arg(&cache)
            .status()?
            .success()
    {
        let _ = fs::remove_file(&cache);
        return Err(invalid("Proton download failed"));
    }
    let mut file = fs::File::open(&cache)?;
    let mut digest = Sha256::new();
    let mut buf = [0; 65536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        digest.update(&buf[..n]);
    }
    if format!("{:x}", digest.finalize()) != hash {
        fs::remove_file(cache)?;
        return Err(invalid("Proton SHA-256 mismatch"));
    }
    let tmp = dir.with_extension(format!("stage-{}", std::process::id()));
    fs::create_dir(&tmp)?;
    let result = (|| -> Result<()> {
        if !Command::new("/usr/bin/bsdtar")
            .args([
                "--no-same-owner",
                "--no-same-permissions",
                "--strip-components",
                "1",
                "-xf",
            ])
            .arg(&cache)
            .arg("-C")
            .arg(&tmp)
            .status()?
            .success()
        {
            return Err(invalid("Proton extraction failed"));
        }
        let manifest = tmp.join("compatibilitytool.vdf");
        let source = fs::read_to_string(&manifest)?;
        let id = name
            .strip_suffix(".tar.xz")
            .ok_or_else(|| invalid("Unexpected archive"))?;
        let path = format!("compatibilitytools/compat_tools/{id}/from_oslist");
        if vdf::get(&source, &path)? != Some("windows") {
            return Err(invalid("Unexpected upstream compatibility tool"));
        }
        state::atomic(&manifest, MANIFEST.as_bytes(), 0o600)?;
        verify(&tmp)?;
        fs::rename(&tmp, dir)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&tmp);
    }
    let _ = fs::remove_file(cache);
    result
}
pub(super) fn manage(root: &Path, steam: &Path, state_dir: &Path, op: &str) -> Result<()> {
    manage_with_guard(root, steam, state_dir, op, closed)
}

fn manage_with_guard(
    root: &Path,
    steam: &Path,
    state_dir: &Path,
    op: &str,
    ensure_closed: impl Fn() -> Result<()>,
) -> Result<()> {
    let arch = arch()?;
    let tools = steam.join("compatibilitytools.d");
    let link = tools.join(ID);
    let builds = state_dir.join("builds");
    state::private_directory(&builds)?;
    let current = match fs::read_link(&link) {
        Ok(p) if p.parent() == Some(builds.as_path()) => {
            p.file_name().unwrap().to_string_lossy().to_string()
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        _ => return Err(invalid("Refusing to replace unmanaged Proton tool")),
    };
    let log = state_dir.join("history.json");
    let mut history: Vec<Value> = if log.exists() {
        serde_json::from_slice(&fs::read(&log)?)?
    } else {
        vec![]
    };
    if !current.is_empty() && !safe(&current) {
        return Err(invalid("Invalid Proton link"));
    }
    let suffix = format!("-{arch}");
    let updating = matches!(op, "update" | "scheduled");
    let target = if op == "rollback" {
        history
            .iter()
            .rev()
            .filter_map(|h| h["from"].as_str())
            .find(|v| v.ends_with(&suffix) && *v != current && safe(v))
            .ok_or_else(|| invalid("No previous compatible Proton build"))?
            .to_owned()
    } else if current.ends_with(&suffix) && !updating {
        current.clone()
    } else {
        let (tag, asset) = if updating && !current.is_empty() {
            let out = curl(API).arg("--max-filesize").arg("16777216").output()?;
            if !out.status.success() {
                return Err(invalid("Cannot query Proton nightly releases"));
            }
            latest(&serde_json::from_slice(&out.stdout)?, arch)?
        } else {
            let baseline: Value =
                serde_json::from_slice(&fs::read(root.join("config/proton-baseline.json"))?)?;
            (
                baseline["tag"]
                    .as_str()
                    .ok_or_else(|| invalid("Missing Proton baseline"))?
                    .to_string(),
                baseline["assets"][arch].clone(),
            )
        };
        let name = asset["name"]
            .as_str()
            .and_then(|n| n.strip_suffix(".tar.xz"))
            .ok_or_else(|| invalid("Missing architecture asset"))?;
        if !safe(name) || !name.ends_with(&suffix) {
            return Err(invalid("Incompatible Proton build"));
        }
        // An automatic check must not immediately undo a manual rollback.
        if op == "scheduled"
            && history
                .last()
                .is_some_and(|h| h["operation"] == "rollback" && h["from"] == name)
        {
            return Ok(());
        }
        let dir = builds.join(name);
        if !dir.exists() {
            install(&dir, &tag, &asset)?
        }
        name.to_owned()
    };
    let dir = builds.join(&target);
    verify(&dir)?;
    if current != target {
        ensure_closed()?;
        fs::create_dir_all(&tools)?;
        let tmp = tools.join(format!(".df-proton-{}", std::process::id()));
        symlink(&dir, &tmp)?;
        if let Err(e) = ensure_closed() {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        if let Err(e) = fs::rename(&tmp, &link) {
            let _ = fs::remove_file(tmp);
            return Err(e.into());
        }
        history.push(json!({"time":stamp(),"operation":op,"from":current,"to":target}));
        state::atomic(&log, &serde_json::to_vec_pretty(&history)?, 0o600)?;
    }
    println!("Proton {target}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn choose_only_matching_nightly() {
        let index = json!([
 {"tag_name":"cachyos-11-slr","assets":[{"name":"proton-cachyos-a-x86_64.tar.xz"}]},
 {"tag_name":"cachyos-12-nightly","assets":[{"name":"proton-cachyos-b-x86_64_v3-llvm.tar.xz"},{"name":"proton-cachyos-b-x86_64_v3.tar.xz"},{"name":"proton-cachyos-b-x86_64.tar.xz"}]}]);
        for a in ["x86_64", "x86_64_v3"] {
            assert_eq!(
                latest(&index, a).unwrap().1["name"],
                format!("proton-cachyos-b-{a}.tar.xz")
            )
        }
        assert!(latest(&index, "arm64").is_err());
        assert_eq!(
            vdf::get(
                MANIFEST,
                &format!("compatibilitytools/compat_tools/{ID}/from_oslist")
            )
            .unwrap(),
            Some("windows")
        )
    }
    #[test]
    fn corrupt_download_is_never_extracted() {
        let root = super::super::tests::scratch("checksum");
        let hash = "0".repeat(64);
        fs::write(root.join(format!("{hash}.tar.xz")), b"invalid").unwrap();
        let target = root.join("invalid");
        assert!(
            install(
                &target,
                "test",
                &json!({"name":"test.tar.xz","digest":format!("sha256:{hash}")})
            )
            .is_err()
        );
        assert!(!target.exists());
        fs::remove_dir_all(root).unwrap()
    }
    #[test]
    fn rollback_chooses_previous_compatible_build() {
        let root = super::super::tests::scratch("rollback");
        let arch = arch().unwrap();
        let old = format!("old-{arch}");
        let new = format!("new-{arch}");
        let builds = root.join("builds");
        let tools = root.join("compatibilitytools.d");
        fs::create_dir(&tools).unwrap();
        for name in [&old, &new] {
            let dir = builds.join(name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("compatibilitytool.vdf"), MANIFEST).unwrap();
            for f in ["proton", "toolmanifest.vdf"] {
                fs::write(dir.join(f), "fixture").unwrap()
            }
        }
        symlink(builds.join(&new), tools.join(ID)).unwrap();
        let log = root.join("history.json");
        fs::write(&log, json!([{"from":old,"to":new}]).to_string()).unwrap();
        // Use the fixture process directory, independent of the desktop's Steam session.
        let proc = root.join("proc");
        fs::create_dir_all(proc.join("42")).unwrap();
        fs::write(proc.join("42/comm"), "steam\n").unwrap();
        let rollback =
            || manage_with_guard(&root, &root, &root, "rollback", || check_processes(&proc));
        assert!(
            rollback()
                .unwrap_err()
                .to_string()
                .contains("Steam is running")
        );
        assert_eq!(fs::read_link(tools.join(ID)).unwrap(), builds.join(&new));
        fs::remove_file(proc.join("42/comm")).unwrap();
        rollback().unwrap();
        assert_eq!(fs::read_link(tools.join(ID)).unwrap(), builds.join(&old));
        let history: Value = serde_json::from_slice(&fs::read(log).unwrap()).unwrap();
        assert_eq!(history[1]["operation"], "rollback");
        assert!(builds.join(new).exists());
        fs::remove_dir_all(root).unwrap()
    }
}
