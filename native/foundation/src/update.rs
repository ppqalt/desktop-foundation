//! Update only Desktop Foundation, using the installation's build/deploy helpers.
mod picker;
use crate::{Result, invalid, process, state};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File},
    io::{IsTerminal, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{OpenOptionsExt, PermissionsExt, symlink},
    },
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const OFFICIAL: &str = "https://github.com/ppqalt/desktop-foundation.git";
const SHORT: Duration = Duration::from_secs(30);
const BUILD: Duration = Duration::from_secs(1800);
const BINARIES: [&str; 7] = [
    "native/foundation/target/release/desktop-foundationctl",
    "native/foundation/target/release/foundation-oo7-ready",
    "native/foundation/target/release/foundation-browser-policy",
    "native/foundation/target/release/foundation-auth",
    "native/foundation/target/release/foundation-auth-ui",
    "native/foundation/target/release/foundation-maintenance",
    "native/nothing/target/release/foundation-nothing",
];

fn text(args: &[String]) -> Result<String> {
    let output = process::checked(args, None, SHORT, true)?;
    String::from_utf8(output.stdout)
        .map(|s| s.trim().to_owned())
        .map_err(|_| invalid("Update metadata is not UTF-8"))
}
fn git(root: &Path, args: &[&str]) -> Vec<String> {
    let mut command = vec![
        "git".into(),
        "-c".into(),
        "core.hooksPath=/dev/null".into(),
        "-C".into(),
        root.to_string_lossy().into_owned(),
    ];
    command.extend(args.iter().map(|s| (*s).into()));
    command
}
fn read(path: &Path) -> Result<Value> {
    let file = File::open(path)?;
    if !file.metadata()?.is_file() || file.metadata()?.len() > 1024 * 1024 {
        return Err(invalid("Invalid installation metadata"));
    }
    let mut bytes = Vec::new();
    file.take(1024 * 1024 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > 1024 * 1024 {
        return Err(invalid("Installation metadata is too large"));
    }
    Ok(serde_json::from_slice(&bytes)?)
}
struct Installation {
    profile: String,
    compositor: String,
}
fn installation(root: &Path, home: &Path) -> Result<Installation> {
    let manifest = read(&home.join("manifest.json")).map_err(|e| {
        invalid(format!(
            "Cannot update an unrecognized installation: {e}. Run the installer first."
        ))
    })?;
    if manifest["root"].as_str() != root.to_str() {
        return Err(invalid("This checkout does not own the installation"));
    }
    let entries = manifest["entries"]
        .as_array()
        .ok_or_else(|| invalid("Invalid deployment entries"))?;
    for entry in entries {
        let path = entry["path"]
            .as_str()
            .ok_or_else(|| invalid("Invalid deployment path"))?;
        let source = fs::read_link(path).map_err(|_| {
            invalid(format!(
                "Deployed path changed outside Desktop Foundation: {path}"
            ))
        })?;
        if source.to_str() != entry["source"].as_str()
            && source.to_str() != entry["pending_source"].as_str()
        {
            return Err(invalid(format!(
                "Deployed path changed outside Desktop Foundation: {path}"
            )));
        }
    }
    let profile = if let Some(profile) = manifest["profile"].as_str() {
        profile.to_owned()
    } else {
        read(&home.join("theme/profile.json"))?["profile"]
            .as_str()
            .ok_or_else(|| invalid("Cannot identify the installed hardware profile"))?
            .to_owned()
    };
    if profile.is_empty()
        || !profile
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(invalid("Invalid installed hardware profile"));
    }
    let config = state::xdg("XDG_CONFIG_HOME", ".config")?;
    let has = |path: &Path| {
        entries
            .iter()
            .any(|entry| entry["path"].as_str() == path.to_str())
    };
    let niri = has(&config.join("niri/config.kdl"));
    let compositor = match manifest["compositor"].as_str() {
        Some("niri") => "niri",
        None if niri => "niri",
        _ => {
            return Err(invalid(
                "This installation is not configured for Niri and needs manual migration",
            ));
        }
    };
    Ok(Installation {
        profile,
        compositor: compositor.into(),
    })
}
fn checkout_revision(root: &Path) -> Result<String> {
    if text(&git(root, &["rev-parse", "--show-toplevel"]))? != root.to_string_lossy() {
        return Err(invalid("df-update requires the owning Git checkout"));
    }
    current_branch(root)?;
    for name in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
    ] {
        let path = PathBuf::from(text(&git(root, &["rev-parse", "--git-path", name]))?);
        if (if path.is_absolute() {
            path
        } else {
            root.join(path)
        })
        .exists()
        {
            return Err(invalid(
                "Finish the in-progress Git operation before updating",
            ));
        }
    }
    text(&git(root, &["rev-parse", "HEAD"]))
}
fn current_branch(root: &Path) -> Result<String> {
    text(&git(root, &["symbolic-ref", "--quiet", "--short", "HEAD"]))
        .map_err(|_| invalid("The installation checkout has detached HEAD. Create a local branch before updating; no files were changed."))
}
fn upstream_source(root: &Path) -> Result<String> {
    let result = process::run(
        &git(root, &["config", "--get", "remote.origin.url"]),
        None,
        SHORT,
        true,
    )?;
    if result.status.code() == Some(1) {
        return Ok(OFFICIAL.into());
    }
    if !result.status.success() {
        return Err(invalid("Cannot read the checkout's origin configuration"));
    }
    let remote = std::str::from_utf8(&result.stdout)
        .map_err(|_| invalid("Invalid origin URL"))?
        .trim();
    if ![
        "https://github.com/ppqalt/desktop-foundation",
        OFFICIAL,
        "git@github.com:ppqalt/desktop-foundation.git",
        "ssh://git@github.com/ppqalt/desktop-foundation.git",
    ]
    .contains(&remote)
    {
        return Err(invalid(
            "origin points to a different repository; no remote was changed. Desktop Foundation updates must use ppqalt/desktop-foundation on GitHub.",
        ));
    }
    Ok("origin".into())
}
fn check_remote(root: &Path, source: &str, options: &Options, before: &str) -> Result<()> {
    let candidates = options
        .version
        .as_deref()
        .map(release_candidates)
        .unwrap_or_else(|| {
            vec![format!(
                "refs/heads/{}",
                options.branch.as_deref().unwrap_or("main")
            )]
        });
    let mut args = vec!["ls-remote", "--refs", source];
    args.extend(candidates.iter().map(String::as_str));
    let output = process::checked_capture(&git(root, &args), Duration::from_secs(120), 16384)?;
    let rows = std::str::from_utf8(&output.stdout)
        .map_err(|_| invalid("GitHub returned invalid revision metadata"))?;
    let (target, reference) = selected_release(rows, &candidates)
        .ok_or_else(|| invalid("The requested branch or release was not found on GitHub"))?;
    if ![40, 64].contains(&target.len()) || !target.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid("GitHub returned an invalid revision"));
    }
    println!("GitHub {reference}: {}", &target[..12]);
    println!("Installed {} on {}.", &before[..12], current_branch(root)?);
    if options.version.is_none() {
        let known = process::run(
            &git(root, &["cat-file", "-e", &format!("{target}^{{commit}}")]),
            None,
            SHORT,
            true,
        )?
        .status
        .success();
        if known && ancestor(root, target, before)? {
            let count = text(&git(
                root,
                &["rev-list", "--count", &format!("{target}..{before}")],
            ))?;
            println!(
                "GitHub {} is already included; {count} local commit(s) will be retained.",
                options.branch.as_deref().unwrap_or("main")
            );
        } else {
            println!(
                "Run df-update to fetch, combine and validate this GitHub revision with local work."
            );
        }
    }
    Ok(())
}
// Diffs include staged and unstaged edits separately; their bytes never go to
// the terminal. Build helpers cannot silently race an edit in the live checkout.
fn diff(root: &Path, cached: bool) -> Result<Vec<u8>> {
    let mut args = vec![
        "--no-pager",
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--binary",
    ];
    if cached {
        args.push("--cached");
    }
    args.push("HEAD");
    Ok(process::checked_capture(&git(root, &args), SHORT, 16 * 1024 * 1024)?.stdout)
}
fn fingerprint(path: &Path) -> Result<(Vec<u8>, u32)> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Ok((fs::read_link(path)?.as_os_str().as_bytes().to_vec(), 0));
    }
    if !meta.is_file() {
        return Err(invalid(
            "Unsupported untracked directory/device; keep nested repositories outside this checkout or ignore them",
        ));
    }
    let mut hash = Sha256::new();
    let mut file = File::open(path)?;
    let mut buffer = [0_u8; 32768];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok((hash.finalize().to_vec(), meta.permissions().mode() & 0o777))
}
type LocalFiles = Vec<(PathBuf, (Vec<u8>, u32))>;
fn untracked(root: &Path) -> Result<LocalFiles> {
    let output = process::checked_capture(
        &git(root, &["ls-files", "--others", "--exclude-standard", "-z"]),
        SHORT,
        16 * 1024 * 1024,
    )?;
    output
        .stdout
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|bytes| {
            let path = PathBuf::from(std::ffi::OsStr::from_bytes(bytes));
            if !path
                .components()
                .all(|p| matches!(p, std::path::Component::Normal(_)))
            {
                return Err(invalid("Invalid untracked project path"));
            }
            let signature = fingerprint(&root.join(&path))?;
            Ok((path, signature))
        })
        .collect()
}
fn overlay_files(root: &Path, target: &Path, files: &LocalFiles) -> Result<()> {
    for (relative, signature) in files {
        let source = root.join(relative);
        let destination = target.join(relative);
        if fs::symlink_metadata(&destination).is_ok() {
            return Err(invalid(format!(
                "Upstream conflicts with the untracked file {}; original unchanged",
                relative.display()
            )));
        }
        let mut parent = target.to_path_buf();
        for part in relative.parent().unwrap().components() {
            parent.push(part);
            match fs::symlink_metadata(&parent) {
                Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => (),
                Ok(_) => {
                    return Err(invalid(format!(
                        "Upstream changed a parent directory of {}",
                        relative.display()
                    )));
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => fs::create_dir(&parent)?,
                Err(e) => return Err(e.into()),
            }
        }
        if signature.1 == 0 && fs::symlink_metadata(&source)?.file_type().is_symlink() {
            symlink(fs::read_link(source)?, &destination)?;
        } else {
            fs::copy(source, &destination)?;
            fs::set_permissions(&destination, fs::Permissions::from_mode(signature.1))?;
        }
        if fingerprint(&destination)? != *signature {
            return Err(invalid(
                "A local file changed while preparing the build; retry",
            ));
        }
    }
    Ok(())
}

fn ancestor(root: &Path, first: &str, second: &str) -> Result<bool> {
    let output = process::run(
        &git(root, &["merge-base", "--is-ancestor", first, second]),
        None,
        SHORT,
        true,
    )?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(invalid("Cannot compare Git revisions")),
    }
}
struct Staging {
    root: PathBuf,
    path: PathBuf,
}
impl Drop for Staging {
    fn drop(&mut self) {
        if let Err(error) = process::checked(
            &git(
                &self.root,
                &[
                    "worktree",
                    "remove",
                    "--force",
                    &self.path.to_string_lossy(),
                ],
            ),
            None,
            SHORT,
            true,
        ) {
            eprintln!(
                "Temporary build checkout retained at {}: {error}",
                self.path.display()
            );
        }
    }
}
fn reconcile_limine(root: &Path) -> Result<()> {
    let helper = root.join("scripts/boot-optimize");
    if !helper.is_file() || !Path::new("/usr/bin/limine-entry-tool").is_file() {
        return Ok(());
    }
    let status = std::process::Command::new(helper)
        .arg("limine-update")
        .status()?;
    if !status.success() {
        return Err(invalid(format!("Limine setup exited with {status}")));
    }
    Ok(())
}

fn reconcile_dns(root: &Path) -> Result<()> {
    let status = std::process::Command::new(root.join(BINARIES[0]))
        .arg("--root")
        .arg(root)
        .args(["dns", "reconcile"])
        .status()?;
    if !status.success() {
        return Err(invalid(format!("DNS reconciliation exited with {status}")));
    }
    Ok(())
}

fn step(log: &File, label: &str, command: &[String], timeout: Duration) -> Result<()> {
    writeln!(&*log, "\n{label}")?;
    process::checked_logged(command, timeout, log)
        .map_err(|error| invalid(format!("{label}: {error}")))
}
fn copy_binary(source: &Path, target: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(source)?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return Err(invalid("Build did not produce an executable backend"));
    }
    let parent = target.parent().unwrap();
    fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(
        ".df-update-{}-{}",
        std::process::id(),
        target.file_name().unwrap().to_string_lossy()
    ));
    // Only remove a temporary file that this invocation created.
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let result = (|| {
        std::io::copy(&mut File::open(source)?, &mut output)?;
        output.set_permissions(fs::Permissions::from_mode(0o755))?;
        output.sync_all()?;
        fs::rename(&temporary, target)?;
        File::open(parent)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}
fn compositor_config_digest(home: &Path) -> Option<Vec<u8>> {
    let file = File::open(home.join("theme/current/niri.kdl")).ok()?;
    if !file.metadata().ok()?.is_file() || file.metadata().ok()?.len() > 4 * 1024 * 1024 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(Sha256::digest(bytes).to_vec())
}
fn active(unit: &str) -> bool {
    process::run(
        &[
            "systemctl".into(),
            "--user".into(),
            "is-active".into(),
            "--quiet".into(),
            unit.into(),
        ],
        None,
        SHORT,
        true,
    )
    .is_ok_and(|output| output.status.success())
}

#[derive(Debug, PartialEq, Eq)]
struct Options {
    dry: bool,
    check: bool,
    version: Option<String>,
    branch: Option<String>,
    select: bool,
    local: bool,
    force: bool,
}
impl Options {
    fn parse(args: &[String]) -> Result<Self> {
        let mut options = Self {
            dry: false,
            check: false,
            version: None,
            branch: None,
            select: false,
            local: false,
            force: false,
        };
        let mut iter = args.iter();
        while let Some(arg) = iter.next() {
            if arg == "--force" && !options.force {
                options.force = true;
            } else if arg == "--local" && !options.local {
                options.local = true;
            } else if arg == "--select" && !options.select {
                options.select = true;
            } else if arg == "--dry-run" && !options.dry {
                options.dry = true;
            } else if arg == "--check" && !options.check {
                options.check = true;
            } else if arg == "--branch" && options.branch.is_none() {
                options.branch = Some(
                    iter.next()
                        .ok_or_else(|| invalid("Missing branch name"))?
                        .to_owned(),
                );
            } else if let Some(value) = arg.strip_prefix("--branch=")
                && options.branch.is_none()
            {
                options.branch = Some(value.to_owned());
            } else if arg == "--version" && options.version.is_none() {
                options.version = Some(
                    iter.next()
                        .ok_or_else(|| invalid("Missing release version"))?
                        .to_owned(),
                );
            } else if let Some(value) = arg.strip_prefix("--version=")
                && options.version.is_none()
            {
                options.version = Some(value.to_owned());
            } else {
                return Err(invalid(
                    "Usage: df-update [--dry-run|--check] [--branch NAME] [--version TAG] [--select|--local] [--force]",
                ));
            }
        }
        if options.force && (options.dry || options.check) {
            return Err(invalid("--force requires an update"));
        }
        if options.local
            && (options.check
                || options.branch.is_some()
                || options.version.is_some()
                || options.select)
        {
            return Err(invalid(
                "Use --local alone or with --dry-run or --force; it cannot select GitHub source",
            ));
        }
        if options.dry && options.check {
            return Err(invalid(
                "Choose --dry-run for a local plan or --check for a read-only GitHub check",
            ));
        }
        if options.select
            && (options.branch.is_some()
                || options.version.is_some()
                || options.dry
                || options.check)
        {
            return Err(invalid(
                "Use --select alone, or supply --branch/--version for a scripted update",
            ));
        }
        if let Some(branch) = &options.branch
            && (branch.is_empty()
                || branch.len() > 200
                || branch.starts_with('-')
                || branch.chars().any(char::is_control)
                || !process::run(
                    &[
                        "git".into(),
                        "check-ref-format".into(),
                        format!("refs/heads/{branch}"),
                    ],
                    None,
                    SHORT,
                    true,
                )?
                .status
                .success())
        {
            return Err(invalid("Invalid GitHub branch name"));
        }
        if let Some(version) = &options.version {
            if version.is_empty() || version.len() > 200 || version.chars().any(char::is_control) {
                return Err(invalid("Invalid release tag"));
            }
            let reference = format!("refs/tags/{version}");
            if !process::run(
                &["git".into(), "check-ref-format".into(), reference],
                None,
                SHORT,
                true,
            )?
            .status
            .success()
            {
                return Err(invalid("Invalid release tag"));
            }
        }
        Ok(options)
    }
}
fn release_candidates(version: &str) -> Vec<String> {
    let alternative = if let Some(rest) = version.strip_prefix('v') {
        rest.to_string()
    } else {
        format!("v{version}")
    };
    let mut refs = vec![format!("refs/tags/{version}")];
    if !alternative.is_empty() {
        refs.push(format!("refs/tags/{alternative}"));
    }
    refs
}
fn selected_release<'a>(rows: &'a str, candidates: &[String]) -> Option<(&'a str, String)> {
    candidates.iter().find_map(|candidate| {
        rows.lines()
            .filter_map(|line| line.split_once('\t'))
            .find(|(_, name)| *name == candidate)
            .map(|(hash, _)| (hash, candidate.clone()))
    })
}
fn fetch_release(root: &Path, source: &str, version: &str, log: &File) -> Result<String> {
    let candidates = release_candidates(version);
    let mut args = vec!["ls-remote", "--refs", source];
    args.extend(candidates.iter().map(String::as_str));
    let output = process::checked_capture(&git(root, &args), Duration::from_secs(120), 16384)?;
    let rows =
        std::str::from_utf8(&output.stdout).map_err(|_| invalid("Invalid release metadata"))?;
    let (advertised, tag) = selected_release(rows, &candidates)
        .ok_or_else(|| invalid(format!("Release tag not found: {version}")))?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| invalid("Invalid system clock"))?
        .as_nanos();
    let reference = format!(
        "refs/desktop-foundation/release-{}-{nonce}",
        std::process::id()
    );
    let refspec = format!("+{tag}:{reference}");
    let result = (|| {
        step(
            log,
            "Fetching selected release…",
            &git(root, &["fetch", "--no-tags", source, &refspec]),
            Duration::from_secs(180),
        )?;
        if text(&git(root, &["rev-parse", &reference]))? != advertised {
            return Err(invalid(
                "Release tag changed while fetching; retry the update",
            ));
        }
        text(&git(
            root,
            &["rev-parse", &format!("{reference}^{{commit}}")],
        ))
    })();
    let _ = text(&git(root, &["update-ref", "-d", &reference]));
    result
}

// A commit alone cannot identify a local deployment. Include the actual
// worktree overlay, but never store its contents in the update marker.
fn deployment_key(
    revision: &str,
    selected: &Installation,
    changes: &[u8],
    files: &LocalFiles,
) -> String {
    let mut hash = Sha256::new();
    for field in [
        revision.as_bytes(),
        selected.profile.as_bytes(),
        selected.compositor.as_bytes(),
        changes,
    ] {
        hash.update(field.len().to_le_bytes());
        hash.update(field);
    }
    for (path, (signature, mode)) in files {
        let path = path.as_os_str().as_bytes();
        hash.update(path.len().to_le_bytes());
        hash.update(path);
        hash.update(mode.to_le_bytes());
        hash.update(signature.len().to_le_bytes());
        hash.update(signature);
    }
    format!("{:x}", hash.finalize())
}

fn already_deployed(
    root: &Path,
    home: &Path,
    revision: &str,
    selected: &Installation,
) -> Result<bool> {
    if home.join("update.json").try_exists()?
        || fs::read_to_string(home.join("last-update-revision"))
            .unwrap_or_default()
            .trim()
            != revision
    {
        return Ok(false);
    }
    let changes = diff(root, false)?;
    let files = untracked(root)?;
    Ok(fs::read_to_string(home.join("last-update-key"))
        .is_ok_and(|saved| saved == deployment_key(revision, selected, &changes, &files)))
}

pub fn run(root: &Path, args: &[String]) -> Result<()> {
    if matches!(args, [arg] if arg == "--help" || arg == "-h") {
        println!(
            "Usage: df-update [--dry-run|--check] [--branch NAME] [--version TAG] [--select|--local] [--force]\n  --dry-run  Show the local plan without network access or changes\n  --check    Check GitHub without fetching, building or deploying\n  --branch   Select the GitHub source branch (scripted default: main)\n  --local    Rebuild this checkout and edits without fetching GitHub source\n  --force    Rebuild even if already up to date\n  --select   Terminal branch then release picker\n  default    Open the picker in a terminal; otherwise update from main"
        );
        return Ok(());
    }
    let mut options = Options::parse(args)?;
    // SAFETY: geteuid has no pointer arguments or side effects.
    if unsafe { libc::geteuid() } == 0 {
        return Err(invalid(
            "Run df-update as your normal desktop user, without sudo",
        ));
    }
    let root = root.canonicalize()?;
    let home = state::xdg("XDG_STATE_HOME", ".local/state")?.join("desktop-foundation");
    let selected = installation(&root, &home)?;
    let before = checkout_revision(&root)?;
    let branch = current_branch(&root)?;
    let source = if options.local {
        String::new()
    } else {
        upstream_source(&root)?
    };
    if options.select
        || (args.is_empty() && std::io::stdin().is_terminal() && std::io::stdout().is_terminal())
    {
        let Some(choice) = picker::choose(&root, &source)? else {
            println!("Update cancelled; desktop unchanged.");
            return Ok(());
        };
        match choice {
            picker::Choice::Local => options.local = true,
            picker::Choice::Remote(selected_branch, version) => {
                options.branch = Some(selected_branch);
                options.version = version;
            }
        }
    }
    if options.check {
        return check_remote(&root, &source, &options, &before);
    }
    if options.dry {
        println!(
            "{}, rebuild and redeploy {} profile {}; preserve settings.",
            if options.local {
                "Use local files"
            } else {
                "Fetch"
            },
            selected.compositor,
            selected.profile
        );
        println!(
            "Checkout: {} on {branch}; branch, local commits and edits are preserved.",
            &before[..12]
        );
        if options.local {
            println!(
                "Source: local checkout including edits; no GitHub fetch. Cargo may download missing dependencies."
            );
        } else {
            println!(
                "Source: {OFFICIAL} ({}); use --check for current GitHub metadata.",
                if source == "origin" {
                    "origin"
                } else {
                    "direct GitHub fallback; no origin configured"
                }
            );
        }
        if let Some(upstream_branch) = &options.branch {
            println!("GitHub branch: {upstream_branch}");
        }
        if let Some(version) = &options.version {
            println!("Release: {version}");
        }
        return Ok(());
    }
    let compositor_before = compositor_config_digest(&home);
    let _lock = state::lock(&home.join("update.lock"), Duration::from_secs(1))?;
    if options.local && !options.force && already_deployed(&root, &home, &before, &selected)? {
        println!("{branch} is already up to date ({before:.12}).");
        return Ok(());
    }
    // Validate credentials before fetching or building. Keep the
    // updater unprivileged and let sudo own the terminal and timestamp.
    if !std::process::Command::new("sudo")
        .arg("/usr/bin/true")
        .status()?
        .success()
    {
        return Err(invalid("Sudo authentication failed; update cancelled"));
    }
    let log_path = home.join("update.log");
    state::atomic(&log_path, b"", 0o600)?;
    let log = fs::OpenOptions::new()
        .append(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&log_path)?;
    println!(
        "{}",
        if options.local {
            "Rebuilding local Desktop Foundation…"
        } else {
            "Fetching Desktop Foundation…"
        }
    );
    let mut phase = "fetch";
    let result = (|| {
        let upstream = if options.local {
            writeln!(&log, "Source: local checkout, no upstream fetch")?;
            before.clone()
        } else if let Some(version) = &options.version {
            let target = fetch_release(&root, &source, version, &log)?;
            if let Some(selected_branch) = &options.branch {
                let reference = format!("refs/remotes/origin/{selected_branch}");
                let refspec = format!("+refs/heads/{selected_branch}:{reference}");
                step(
                    &log,
                    "Checking release branch history…",
                    &git(&root, &["fetch", "--no-tags", &source, &refspec]),
                    Duration::from_secs(180),
                )?;
                if !ancestor(
                    &root,
                    &target,
                    &text(&git(&root, &["rev-parse", &reference]))?,
                )? {
                    return Err(invalid(
                        "Selected release does not belong to the selected branch",
                    ));
                }
            }
            if !ancestor(&root, &before, &target)? {
                return Err(invalid(
                    "Selected release is older than or divergent from this checkout; safe release rollback is not yet supported",
                ));
            }
            target
        } else {
            let upstream_branch = options.branch.as_deref().unwrap_or("main");
            let reference = format!("refs/remotes/origin/{upstream_branch}");
            let refspec = format!("+refs/heads/{upstream_branch}:{reference}");
            writeln!(&log, "Selected GitHub branch: {upstream_branch}")?;
            step(
                &log,
                "Fetching Desktop Foundation…",
                &git(&root, &["fetch", "--no-tags", &source, &refspec]),
                Duration::from_secs(180),
            )?;
            text(&git(&root, &["rev-parse", &reference]))?
        };
        let diverged =
            !ancestor(&root, &before, &upstream)? && !ancestor(&root, &upstream, &before)?;
        let mut candidate = if ancestor(&root, &before, &upstream)? {
            upstream.clone()
        } else {
            before.clone()
        };
        if !options.local
            && !options.force
            && !diverged
            && candidate == before
            && already_deployed(&root, &home, &before, &selected)?
        {
            println!("{branch} is already up to date ({before:.12}).");
            return Ok(());
        }
        let original_diff = diff(&root, false)?;
        let original_index = diff(&root, true)?;
        let index_before = text(&git(&root, &["write-tree"]))?;
        let local_files = untracked(&root)?;
        // stash create records tracked edits without changing the live worktree
        // or the user's stash stack. A private ref keeps this backup reachable.
        let local_commit = text(&git(
            &root,
            &["stash", "create", "Desktop Foundation local update backup"],
        ))?;
        let backup = if local_commit.is_empty() {
            None
        } else {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| invalid("Invalid system clock"))?
                .as_nanos();
            let reference = format!("refs/desktop-foundation/local-update-{stamp}");
            text(&git(&root, &["update-ref", &reference, &local_commit]))?;
            writeln!(&log, "Preserving local settings in {reference}")?;
            Some(reference)
        };
        phase = "build/validation";
        writeln!(&log, "Building and checking…")?;
        let cache = state::xdg("XDG_CACHE_HOME", ".cache")?.join("desktop-foundation/update");
        state::private_directory(&cache)?;
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| invalid("Invalid system clock"))?
            .as_nanos();
        let path = cache.join(format!("source-{}-{nonce}", std::process::id()));
        step(
            &log,
            "Preparing isolated build checkout…",
            &git(
                &root,
                &[
                    "worktree",
                    "add",
                    "--detach",
                    &path.to_string_lossy(),
                    &candidate,
                ],
            ),
            SHORT,
        )?;
        let staging = Staging {
            root: root.clone(),
            path,
        };
        if diverged {
            step(
                &log,
                "Merging upstream in the isolated checkout…",
                &git(&staging.path, &["merge", "--no-edit", "--no-ff", &upstream]),
                SHORT,
            )?;
            candidate = text(&git(&staging.path, &["rev-parse", "HEAD"]))?;
        }
        if !local_commit.is_empty() {
            step(
                &log,
                "Checking local settings against the update…",
                &git(&staging.path, &["stash", "apply", "--index", &local_commit]),
                SHORT,
            )?;
        }
        overlay_files(&root, &staging.path, &local_files)?;
        let published_index = text(&git(&staging.path, &["write-tree"]))?;
        let published_diff = diff(&staging.path, false)?;
        for (crate_name, script) in [
            ("foundation", "build-backend"),
            ("nothing", "build-nothing"),
        ] {
            let target = cache.join(format!("target-{crate_name}"));
            state::private_directory(&target)?;
            symlink(
                target,
                staging.path.join(format!("native/{crate_name}/target")),
            )?;
            step(
                &log,
                &format!("Building {crate_name} backend…"),
                &[
                    "env".into(),
                    "--unset=CARGO_TARGET_DIR".into(),
                    staging
                        .path
                        .join(format!("scripts/{script}"))
                        .to_string_lossy()
                        .into_owned(),
                ],
                BUILD,
            )?;
        }
        // Verify every output before touching the live checkout or binaries.
        for binary in BINARIES {
            let meta = fs::symlink_metadata(staging.path.join(binary))?;
            if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
                return Err(invalid("A required backend was not built"));
            }
        }
        let preflight = [
            staging
                .path
                .join("scripts/preflight")
                .to_string_lossy()
                .into_owned(),
            "--update".into(),
            "--profile".into(),
            selected.profile.clone(),
            "--compositor".into(),
            selected.compositor.clone(),
        ];
        step(
            &log,
            "Validating updated configuration…",
            &preflight,
            Duration::from_secs(120),
        )?;
        if !staging
            .path
            .join("profiles")
            .join(&selected.profile)
            .is_dir()
        {
            return Err(invalid(
                "The update removed the selected hardware profile; nothing deployed",
            ));
        }
        if diff(&staging.path, false)? != published_diff
            || text(&git(&staging.path, &["write-tree"]))? != published_index
            || local_files.iter().any(|(path, signature)| {
                fingerprint(&staging.path.join(path)).as_ref().ok() != Some(signature)
            })
        {
            return Err(invalid(
                "The build changed project source or local settings; nothing deployed",
            ));
        }
        if checkout_revision(&root)? != before
            || current_branch(&root)? != branch
            || diff(&root, false)? != original_diff
            || diff(&root, true)? != original_index
            || untracked(&root)? != local_files
        {
            return Err(invalid(
                "Checkout changed during the build; nothing deployed",
            ));
        }
        installation(&root, &home)?;
        // Package mutation follows all build/source/configuration validation.
        // Its own journal retains stock recovery and never restarts this session.
        if crate::niri_package::ensure_managed(&staging.path)? {
            step(
                &log,
                "Validating with the updated Niri package…",
                &preflight,
                Duration::from_secs(120),
            )?;
        }
        if checkout_revision(&root)? != before
            || diff(&root, false)? != original_diff
            || diff(&root, true)? != original_index
            || untracked(&root)? != local_files
        {
            return Err(invalid(
                "Checkout changed during compositor preparation; nothing deployed; package recovery journal retained",
            ));
        }
        crate::authentication_ui::quickshell::ensure(&staging.path)?;
        if staging.path.join("patches/quickshell/PKGBUILD").is_file() {
            crate::authentication_ui::runtime_check(&staging.path, false)?;
        }
        crate::keyring::ensure_prompt_fix(&staging.path)?;
        crate::scheduler::update(&staging.path, &home)?;
        phase = "publication";
        writeln!(&log, "Applying update…")?;
        let previous = if home.join("update.json").exists() {
            let saved = read(&home.join("update.json"))?;
            if saved["revision"].as_str() == Some(&candidate) {
                saved["previousRevision"]
                    .as_str()
                    .unwrap_or(&before)
                    .to_owned()
            } else {
                before.clone()
            }
        } else {
            before.clone()
        };
        let recovery_ref = format!("refs/desktop-foundation/update-before-{nonce}");
        text(&git(&root, &["update-ref", &recovery_ref, &previous]))?;
        writeln!(
            &log,
            "Owning branch: {branch}; upstream: {upstream}; previous source retained at {recovery_ref}"
        )?;
        let journal = json!({"previousRevision":previous, "revision":candidate, "branch":branch, "upstreamRevision":upstream, "upstreamBranch":if options.local { None } else { Some(options.branch.as_deref().unwrap_or("main")) }, "source":if options.local { "local" } else { OFFICIAL }, "recoveryRef":recovery_ref, "compositor":selected.compositor, "profile":selected.profile,"localChangesRef":backup});
        state::atomic(
            &home.join("update.json"),
            &serde_json::to_vec_pretty(&journal)?,
            0o600,
        )?;
        let publication = step(
            &log,
            "Publishing Desktop Foundation with local settings…",
            &git(
                &root,
                &["merge", "--ff-only", "--autostash", "--no-edit", &candidate],
            ),
            SHORT,
        );
        if publication.is_err() {
            // A rejected merge normally reapplies its autostash. Restore staging
            // only when both the old HEAD and all worktree bytes are unchanged.
            if checkout_revision(&root)? == before
                && current_branch(&root)? == branch
                && diff(&root, false)? == original_diff
                && text(&git(&root, &["ls-files", "--unmerged"]))?.is_empty()
            {
                text(&git(&root, &["read-tree", &index_before]))?;
            }
            publication?;
        }
        if !text(&git(&root, &["ls-files", "--unmerged"]))?.is_empty() {
            return Err(invalid(
                "Local changes conflicted during publication; recover from localChangesRef in update.json",
            ));
        }
        // Restore staged additions too, before comparing the complete worktree.
        text(&git(&root, &["read-tree", &published_index]))?;
        if diff(&root, false)? != published_diff {
            return Err(invalid(
                "Local changes could not be restored exactly; no binaries deployed. Recover from localChangesRef in update.json",
            ));
        }
        for binary in BINARIES {
            copy_binary(&staging.path.join(binary), &root.join(binary))?;
        }
        let module = "native/auth-wallpaper/build/qml/Foundation/Auth";
        for file in ["qmldir", "libfoundationauthplugin.so"] {
            let source = staging.path.join(module).join(file);
            let target = root.join(module).join(file);
            let bytes = fs::read(&source)?;
            if bytes.is_empty() || (file.ends_with(".so") && !bytes.starts_with(b"\x7fELF")) {
                return Err(invalid(
                    "Authentication renderer was not built; nothing deployed",
                ));
            }
            fs::create_dir_all(target.parent().unwrap())?;
            state::atomic(&target, &bytes, 0o644)?;
        }
        phase = "deployment";
        step(
            &log,
            "Redeploying Desktop Foundation…",
            &[
                root.join("scripts/deploy").to_string_lossy().into_owned(),
                "--update".into(),
                "--defer-dns".into(),
                "--compositor".into(),
                selected.compositor.clone(),
                "--profile".into(),
                selected.profile.clone(),
            ],
            Duration::from_secs(300),
        )?;
        // The freshly built command can authenticate in the caller's terminal.
        // Package transactions are outside the deployment child's deadline.
        if let Err(error) = reconcile_dns(&root) {
            eprintln!("Desktop deployed; DNS setup needs attention: {error}");
            writeln!(&log, "DNS setup needs attention: {error}")?;
        }
        crate::maintenance::update(&root, &home)?;
        crate::authentication_ui::refresh(&root, &home, &log)?;
        if let Err(error) = reconcile_limine(&root) {
            eprintln!("Desktop deployed; quiet Limine setup needs attention: {error}");
            writeln!(&log, "Quiet Limine setup needs attention: {error}")?;
        }
        phase = "component reload";
        let compositor_after = compositor_config_digest(&home);
        let compositor_changed =
            compositor_before.is_none() || compositor_after != compositor_before;
        if compositor_changed && env::var_os("NIRI_SOCKET").is_some_and(|value| !value.is_empty()) {
            let command: Vec<String> = vec![
                "niri".into(),
                "msg".into(),
                "action".into(),
                "load-config-file".into(),
            ];
            step(&log, "Reloading compositor configuration…", &command, SHORT)?;
        }
        if active("desktop-foundation-shell.service") {
            step(
                &log,
                "Reloading the shell…",
                &[root
                    .join("scripts/shell-reload")
                    .to_string_lossy()
                    .into_owned()],
                Duration::from_secs(15),
            )?;
        }
        if active("desktop-foundation-monitor.service") {
            step(
                &log,
                "Refreshing the sidebar…",
                &[
                    root.join("scripts/monitor").to_string_lossy().into_owned(),
                    "refresh".into(),
                ],
                SHORT,
            )?;
        }
        // Local commits can advance HEAD between successful deployments.
        // Keep this separate from the Git recovery revision in the journal.
        let marker = home.join("last-update-revision");
        let installed = fs::read_to_string(&marker).unwrap_or_default();
        let from = installed.trim();
        let from = if [40, 64].contains(&from.len()) && from.bytes().all(|b| b.is_ascii_hexdigit())
        {
            from
        } else {
            &previous
        };
        let key = deployment_key(&candidate, &selected, &published_diff, &local_files);
        state::atomic(&home.join("last-update-key"), key.as_bytes(), 0o600)?;
        state::atomic(&marker, candidate.as_bytes(), 0o600)?;
        fs::remove_file(home.join("update.json"))?;
        println!("Updated {branch} to {candidate:.12} from {from:.12}");
        if home.join("performance-profile").is_file()
            && process::checked_capture(
                &[
                    root.join("scripts/performance-profile")
                        .to_string_lossy()
                        .into_owned(),
                    "status".into(),
                ],
                SHORT,
                16 * 1024,
            )
            .is_err()
        {
            println!(
                "Performance policy pending administrator reconciliation: scripts/performance-profile enable lucky38"
            );
        }
        Ok(())
    })();
    result.map_err(|error| {
        invalid(format!(
            "Update stopped during {phase}: {error}.\nDetails: {}",
            log_path.display()
        ))
    })
}

#[cfg(test)]
mod release_tests {
    use super::*;
    #[test]
    fn exact_tag_spelling_is_used_without_version_arithmetic() {
        for version in ["0.3.3", "0.33", "0.3-3", "0.001.1", "1.0.0-rc.1"] {
            let options =
                Options::parse(&["--version".into(), version.into(), "--dry-run".into()]).unwrap();
            assert_eq!(options.version.as_deref(), Some(version));
            let candidates = release_candidates(version);
            let advertised = format!("abc\t{}\ndef\t{}\n", candidates[1], candidates[0]);
            assert_eq!(
                selected_release(&advertised, &candidates).unwrap().1,
                candidates[0]
            );
            assert_eq!(
                selected_release(&format!("abc\t{}\n", candidates[1]), &candidates)
                    .unwrap()
                    .1,
                candidates[1]
            );
        }
        assert_eq!(
            release_candidates("v0.3.3"),
            ["refs/tags/v0.3.3", "refs/tags/0.3.3"]
        );
    }
    #[test]
    fn invalid_or_ambiguous_options_fail() {
        for args in [
            vec!["--version"],
            vec!["--version", "../bad"],
            vec!["--version", ""],
            vec!["--version", "a", "--version", "b"],
        ] {
            assert!(
                Options::parse(&args.into_iter().map(str::to_owned).collect::<Vec<_>>()).is_err()
            );
        }
    }
    #[test]
    fn fetches_annotated_release_from_private_git_fixture_and_cleans_ref() {
        use std::process::Command;
        let base = std::env::temp_dir().join(format!("foundation-release-{}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        let remote = base.join("remote.git");
        let source = base.join("source");
        let checkout = base.join("checkout");
        let run = |args: &[&str]| {
            let output = Command::new("git")
                .args(args)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        run(&["init", "--bare", remote.to_str().unwrap()]);
        run(&["init", "-b", "main", source.to_str().unwrap()]);
        fs::write(source.join("content"), "fixture").unwrap();
        run(&["-C", source.to_str().unwrap(), "add", "content"]);
        run(&[
            "-C",
            source.to_str().unwrap(),
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "fixture",
        ]);
        let expected = run(&["-C", source.to_str().unwrap(), "rev-parse", "HEAD"]);
        run(&[
            "-C",
            source.to_str().unwrap(),
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "tag",
            "-a",
            "v0.3-3",
            "-m",
            "fixture",
        ]);
        run(&[
            "-C",
            source.to_str().unwrap(),
            "remote",
            "add",
            "origin",
            remote.to_str().unwrap(),
        ]);
        run(&[
            "-C",
            source.to_str().unwrap(),
            "push",
            "origin",
            "main",
            "refs/tags/v0.3-3",
        ]);
        run(&["init", "-b", "main", checkout.to_str().unwrap()]);
        run(&[
            "-C",
            checkout.to_str().unwrap(),
            "remote",
            "add",
            "origin",
            remote.to_str().unwrap(),
        ]);
        let log = File::create(base.join("update.log")).unwrap();
        assert_eq!(
            fetch_release(&checkout, "origin", "0.3-3", &log).unwrap(),
            expected
        );
        assert!(
            run(&[
                "-C",
                checkout.to_str().unwrap(),
                "for-each-ref",
                "refs/desktop-foundation/"
            ])
            .is_empty()
        );
        assert!(fetch_release(&checkout, "origin", "0.001.1", &log).is_err());
        fs::remove_dir_all(base).unwrap();
    }
}
