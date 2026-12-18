//! Boot evidence, explicit enrollment and candidate generation. Never edits the menu.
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

#[derive(Default)]
struct Report {
    images: std::collections::BTreeMap<String, [usize; 2]>,
    named: std::collections::BTreeMap<String, Vec<String>>,
    linux: usize,
    verified: usize,
    skipped: std::collections::BTreeMap<&'static str, usize>,
}

fn local(reference: &str, part: &str) -> Result<String, &'static str> {
    if reference.contains("${") {
        return Err("unresolved path macro");
    }
    let (scheme, rest) = reference
        .split_once(":/")
        .ok_or("unsupported path syntax")?;
    if scheme != "boot()" {
        let id = scheme
            .strip_prefix("uuid(")
            .or_else(|| scheme.strip_prefix("guid("))
            .and_then(|v| v.strip_suffix(')'))
            .ok_or("unsupported drive")?;
        if part.is_empty() || !part.eq_ignore_ascii_case(id) {
            return Err("partition differs or is unknown");
        }
    }
    let (path, hash) = rest.split_once('#').ok_or("missing hash")?;
    if !matches!(hash.len(), 64 | 128 | 256) || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("unsupported hash format");
    }
    if path.is_empty() || path.split('/').any(|p| matches!(p, "" | "." | "..")) {
        return Err("invalid relative path");
    }
    Ok(format!("boot():/{path}#{}", hash.to_ascii_lowercase()))
}

fn inspect(base: &Path, config: &str, part: &str) -> Report {
    let mut report = Report::default();
    let mut files = std::collections::BTreeMap::new();
    let mut sets = std::collections::BTreeSet::new();
    // Limine permits whitespace before nested menu headers.
    let lines: Vec<_> = config.lines().map(str::trim).collect();
    let mut menu = lines.as_slice();
    let mut snapshot_depth = None;
    while let Some(start) = menu.iter().position(|line| line.starts_with('/')) {
        let title = menu[start]
            .trim_start_matches('/')
            .trim_start_matches('+')
            .trim();
        let depth = menu[start].bytes().take_while(|b| *b == b'/').count();
        if snapshot_depth.is_some_and(|parent| depth <= parent) {
            snapshot_depth = None;
        }
        if title.eq_ignore_ascii_case("snapshots") {
            snapshot_depth.get_or_insert(depth);
        }
        menu = &menu[start + 1..];
        let end = menu
            .iter()
            .position(|line| line.starts_with('/'))
            .unwrap_or(menu.len());
        let entry = &menu[..end];
        menu = &menu[end..];
        let mut kernel = Vec::new();
        let mut modules = Vec::new();
        let mut linux = false;
        for line in entry {
            let Some((name, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim();
            match name.trim().to_ascii_lowercase().as_str() {
                "protocol" => linux = value.eq_ignore_ascii_case("linux"),
                "kernel_path" | "path" => kernel.push(value),
                "module_path" => modules.push(value),
                _ => (),
            }
        }
        if !linux {
            continue;
        }
        report.linux += 1;
        let result = (|| {
            if kernel.len() != 1 {
                return Err("missing or ambiguous kernel");
            }
            if modules.is_empty() {
                return Err("no modules");
            }
            let mut paths = Vec::new();
            for reference in kernel.into_iter().chain(modules) {
                let normal = local(reference, part)?;
                let valid = files.entry(normal.clone()).or_insert_with(|| {
                    if !valid_asset(base, &normal) {
                        Err("missing or unsafe file, hash mismatch or read failure")
                    } else {
                        Ok(())
                    }
                });
                (*valid)?;
                paths.push(normal.to_ascii_lowercase());
            }
            let (_, digest) = paths[0].split_once('#').expect("validated local asset");
            let snapshot = snapshot_depth.is_some();
            report.images.entry(digest.to_owned()).or_default()[usize::from(snapshot)] += 1;
            if !snapshot {
                report
                    .named
                    .entry(title.to_owned())
                    .or_default()
                    .push(digest.to_owned());
            }
            sets.insert(paths);
            Ok(())
        })();
        if let Err(reason) = result {
            *report.skipped.entry(reason).or_default() += 1;
        }
    }
    report.verified = sets.len();
    report
}

fn image_matches(report: &Report, dir: &Path) -> [usize; 2] {
    let mut counts = [0, 0];
    for (digest, entries) in &report.images {
        if valid_asset(dir, &format!("boot():/vmlinuz#{digest}")) {
            counts[0] += entries[0];
            counts[1] += entries[1];
        }
    }
    counts
}

fn status(report: &Report, dir: &Path, package: &str) -> &'static str {
    let Some(entries) = report.named.get(package) else {
        return "no verified package title outside Snapshots";
    };
    if entries.len() != 1 {
        return "duplicate verified package titles outside Snapshots";
    }
    if valid_asset(dir, &format!("boot():/vmlinuz#{}", entries[0])) {
        "verified entry matches installed kernel"
    } else {
        "installed image differs or could not be verified"
    }
}

fn installed_match(report: &Report, dir: &Path, package: &str) -> Option<blake3::Hash> {
    let [digest] = report.named.get(package)?.as_slice() else {
        return None;
    };
    if !valid_asset(dir, &format!("boot():/vmlinuz#{digest}")) {
        return None;
    }
    // Normalize across Limine digest formats and duplicate package names.
    let mut image = fs::File::open(dir.join("vmlinuz")).ok()?;
    let mut hash = blake3::Hasher::new();
    io::copy(&mut image, &mut hash).ok()?;
    Some(hash.finalize())
}
fn run() -> io::Result<()> {
    let base = Path::new("/boot");
    let config = fs::read_to_string(base.join("limine.conf"))?;
    let mount = Command::new("/usr/bin/findmnt")
        .env_clear()
        .args(["-nro", "PARTUUID", "--mountpoint", "/boot"])
        .output()?;
    let id = String::from_utf8_lossy(&mount.stdout);
    let report = inspect(
        base,
        &config,
        if mount.status.success() {
            id.trim()
        } else {
            ""
        },
    );
    println!("Linux entries parsed: {}", report.linux);
    let running = fs::read_to_string("/proc/sys/kernel/osrelease")?;
    let mut matched_running = false;
    let mut installed = std::collections::HashSet::new();
    for item in fs::read_dir("/usr/lib/modules")? {
        let item = item?;
        if !item.file_type()?.is_dir() {
            continue;
        }
        let dir = item.path();
        let Ok(name) = fs::read_to_string(dir.join("pkgbase")) else {
            continue;
        };
        let package = name.trim();
        if package.is_empty()
            || !package
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._+".contains(&b))
        {
            continue;
        }
        if let Some(hash) = installed_match(&report, &dir, package) {
            installed.insert(hash);
            matched_running |= item.file_name() == running.trim();
        }
        let [regular, snapshots] = image_matches(&report, &dir);
        println!(
            "{package}: {}. Image matches outside Snapshots: {regular}, inside: {snapshots}",
            status(&report, &dir, package)
        );
    }
    for (reason, n) in report.skipped {
        println!("Skipped {n} entries: {reason}");
    }
    let count = report.verified;
    println!("Distinct Linux kernel/module sets matching Limine hashes: {count}");
    println!("File integrity alone cannot establish bootability or a working recovery password.");
    println!(
        "Distinct installed kernels with matching ordinary entries: {}",
        installed.len()
    );
    if !matched_running || installed.len() < 2 {
        return Err(io::Error::other(
            "Require the running kernel and a different installed kernel with matching ordinary entries. Snapshots alone are insufficient.",
        ));
    }
    if count < 2 {
        return Err(io::Error::other(
            "No second distinct verified set found. Check entry formats, hash tools and files.",
        ));
    }
    Ok(())
}
include!("boot_trial.inc");
fn main() {
    if let Err(e) = action() {
        let stage = match std::env::args().nth(1).as_deref() {
            Some("--enroll") => "Trial enrollment stopped",
            Some("--compose" | "--menu-mode") => "Limine menu check failed",
            _ => "Boot evidence incomplete",
        };
        eprintln!("{stage}: {e}");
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
        assert_eq!(inspect(&dir, &entry.repeat(2), "").verified, 1);
        assert!(valid_asset(
            &dir,
            &format!("boot():/vmlinuz#{}", blake3::hash(b"abc").to_hex())
        ));
        assert!(!valid_asset(&dir, &format!("boot():/../vmlinuz#{hash}")));
        let nested = entry
            .replace("/Linux", "    //Linux")
            .replace("boot():", "uuid(ABCD):");
        let config = format!("/CachyOS\n{entry}{nested}");
        let report = inspect(&dir, &config, "abcd");
        assert_eq!((report.linux, report.verified), (2, 1));
        assert_eq!(inspect(&dir, &nested, "different").verified, 0);
        let mut menu = String::from("/CachyOS\n");
        for n in 0..4 {
            let name = format!("vmlinuz-{n}");
            let bytes = name.as_bytes();
            fs::write(dir.join(&name), bytes).unwrap();
            menu.push_str(&nested.replace("uuid(", "guid(").replace(
                &format!("vmlinuz#{hash}"),
                &format!("{name}#{}", blake3::hash(bytes).to_hex()),
            ));
        }
        let report = inspect(&dir, &menu, "abcd");
        assert_eq!((report.linux, report.verified), (4, 4));
        assert_eq!(inspect(&dir, &menu, "").verified, 0);
        let tree = format!(
            "/CachyOS\n{nested}  //+Snapshots\n///77\n{}//Other\n",
            nested.replace("//Linux", "////Linux")
        );
        let tree_report = inspect(&dir, &tree, "abcd");
        assert_eq!(image_matches(&tree_report, &dir), [1, 1]);
        assert_eq!(
            status(&tree_report, &dir, "Linux"),
            "verified entry matches installed kernel"
        );
        assert_eq!(
            status(&report, &dir, "Linux"),
            "duplicate verified package titles outside Snapshots"
        );
        assert_eq!(
            status(&tree_report, &dir, "Other"),
            "no verified package title outside Snapshots"
        );
        let only = inspect(&dir, &format!("/Snapshots\n{nested}"), "abcd");
        assert_eq!(image_matches(&only, &dir), [0, 1]);
        assert!(only.named.is_empty());
        let installed = dir.join("installed");
        fs::create_dir(&installed).unwrap();
        fs::write(installed.join("vmlinuz"), b"different").unwrap();
        assert_eq!(
            status(&tree_report, &installed, "Linux"),
            "installed image differs or could not be verified"
        );
        assert_eq!(image_matches(&tree_report, &installed), [0, 0]);
        assert!(installed_match(&only, &installed, "Linux").is_none());
        assert!(installed_match(&tree_report, &installed, "Other").is_none());
        fs::write(installed.join("vmlinuz"), b"abc").unwrap();
        assert_eq!(
            installed_match(&tree_report, &installed, "Linux"),
            Some(blake3::hash(b"abc"))
        );
        assert!(installed_match(&report, &installed, "Linux").is_none());
        let unhashed = entry.replace(&format!("#{hash}"), "");
        assert_eq!(inspect(&dir, &unhashed, "").skipped["missing hash"], 1);
        fs::write(dir.join("initramfs"), b"abd").unwrap();
        assert_eq!(inspect(&dir, &entry, "").verified, 0);
        fs::remove_dir_all(dir).unwrap();
    }
}
