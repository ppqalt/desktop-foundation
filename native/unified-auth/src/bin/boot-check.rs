//! Read-only evidence collection. Never writes boot assets or grants authorization.
use std::{
    fs, io,
    path::{Component, Path},
    process::Command,
};

fn valid_asset(base: &Path, reference: &str) -> bool {
    let Some((path, digest)) = reference
        .strip_prefix("boot():/")
        .and_then(|s| s.split_once('#'))
    else {
        return false;
    };
    if path.is_empty()
        || !Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        || !digest.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return false;
    }
    let mut full = base.to_owned();
    for component in Path::new(path).components() {
        full.push(component);
        if !fs::symlink_metadata(&full).is_ok_and(|m| !m.is_symlink()) {
            return false;
        }
    }
    if !full.metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
        return false;
    }
    let mut cmd = match digest.len() {
        128 => Command::new("/usr/bin/b2sum"),
        64 | 256 => {
            let Ok(mut file) = fs::File::open(full) else {
                return false;
            };
            let mut hasher = blake3::Hasher::new();
            if io::copy(&mut file, &mut hasher).is_err() {
                return false;
            }
            let mut hash = vec![0; digest.len() / 2];
            hasher.finalize_xof().fill(&mut hash);
            return hash
                .iter()
                .zip(digest.as_bytes().as_chunks::<2>().0)
                .all(|(byte, pair)| format!("{byte:02x}").as_bytes().eq_ignore_ascii_case(pair));
        }
        _ => return false,
    };
    cmd.env_clear()
        .arg("--")
        .arg(full)
        .output()
        .is_ok_and(|out| {
            out.status.success()
                && String::from_utf8_lossy(&out.stdout)
                    .split_whitespace()
                    .next()
                    .is_some_and(|s| s.eq_ignore_ascii_case(digest))
        })
}

fn candidates(base: &Path, config: &str) -> usize {
    let mut files = std::collections::BTreeMap::new();
    let mut sets = std::collections::BTreeSet::new();
    for entry in config.split("\n/") {
        let mut kernel = Vec::new();
        let mut modules = Vec::new();
        let mut linux = false;
        for line in entry.lines() {
            let Some((name, value)) = line.trim().split_once(':') else {
                continue;
            };
            let value = value.trim();
            match name.to_ascii_lowercase().as_str() {
                "protocol" => linux = value.eq_ignore_ascii_case("linux"),
                "kernel_path" | "path" => kernel.push(value),
                "module_path" => modules.push(value),
                _ => (),
            }
        }
        if linux
            && kernel.len() == 1
            && !modules.is_empty()
            && kernel
                .iter()
                .chain(&modules)
                .all(|s| *files.entry(*s).or_insert_with(|| valid_asset(base, s)))
        {
            sets.insert((kernel[0], modules));
        }
    }
    sets.len()
}

fn run() -> io::Result<()> {
    let base = Path::new("/boot");
    let config = fs::read_to_string(base.join("limine.conf"))?;
    let count = candidates(base, &config);
    println!("Distinct Linux kernel/module sets matching Limine hashes: {count}");
    println!("File integrity alone cannot establish bootability or a working recovery password.");
    if count < 2 {
        return Err(io::Error::other(
            "No second distinct verified set found. Check entry formats, hash tools and files.",
        ));
    }
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        eprintln!("Boot evidence incomplete: {e}");
        std::process::exit(1)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_tampering_duplicates_and_path_escape() {
        let dir = std::env::temp_dir().join(format!("df-boot-check-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let hash = "ba80a53f981c4d0d6a2797b69f12f6e94c212f14685ac4b74b12bb6fdbffa2d17d87c5392aab792dc252d5de4533cc9518d38aa8dbf1925ab92386edd4009923";
        for f in ["vmlinuz", "initramfs"] {
            fs::write(dir.join(f), b"abc").unwrap();
        }
        let entry = format!(
            "/Linux\n protocol: linux\n path: boot():/vmlinuz#{hash}\n module_path: boot():/initramfs#{hash}\n"
        );
        assert_eq!(candidates(&dir, &entry.repeat(2)), 1);
        assert!(valid_asset(
            &dir,
            &format!("boot():/vmlinuz#{}", blake3::hash(b"abc").to_hex())
        ));
        assert!(!valid_asset(&dir, &format!("boot():/../vmlinuz#{hash}")));
        fs::write(dir.join("initramfs"), b"abd").unwrap();
        assert_eq!(candidates(&dir, &entry), 0);
        fs::remove_dir_all(dir).unwrap();
    }
}
