use crate::{
    CommandSpec, Request, Runner, checked,
    inspect::HostFacts,
    journal::{Lock, atomic_json, read_json},
    plan::Plan,
    snapshot::Checkpoint,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pending,
    Running,
    Succeeded,
    Failed,
    RolledBack,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SourceUpdate {
    pub old_head: String,
    pub target: String,
    pub recovery_branch: String,
    pub changed: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Transaction {
    pub version: u32,
    pub id: String,
    pub root: PathBuf,
    pub locations: BTreeMap<String, PathBuf>,
    pub plan: Plan,
    pub request: Request,
    pub plan_digest: String,
    pub status: Status,
    pub phases: BTreeMap<String, Status>,
    pub error: Option<String>,
    pub source: Option<SourceUpdate>,
    pub settings_before: BTreeMap<String, String>,
    pub settings_after: BTreeMap<String, String>,
    pub service_before: BTreeMap<String, bool>,
    pub retained_package_changes: bool,
    #[serde(default)]
    pub retained_system_changes: bool,
    #[serde(default)]
    pub aur_recipe: Option<String>,
}
fn plan_digest(plan: &Plan) -> Result<String, String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(plan).map_err(|e| e.to_string())?)
    ))
}
fn git(runner: &mut dyn Runner, root: &Path, args: &[&str]) -> Result<String, String> {
    Ok(checked(
        runner,
        &CommandSpec::new("git", args.iter().copied()).at(root),
    )?
    .stdout
    .trim()
    .into())
}
pub fn source_policy(
    runner: &mut dyn Runner,
    root: &Path,
    source: &Path,
    target: Option<&str>,
) -> Result<Option<SourceUpdate>, String> {
    let Some(target) = target else {
        return Ok(None);
    };
    if target.len() != 40 || !target.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("Source update requires an exact 40-character commit".into());
    }
    let pinned = git(runner, source, &["rev-parse", "HEAD"])?;
    if pinned != target {
        return Err("Staged source does not match the pinned commit".into());
    }
    let remote = git(runner, root, &["remote", "get-url", "origin"])?;
    if remote != "https://github.com/ppqalt/desktop-foundation.git"
        && remote != "https://github.com/ppqalt/desktop-foundation"
        && remote != "git@github.com:ppqalt/desktop-foundation.git"
        && remote != "ssh://git@github.com/ppqalt/desktop-foundation.git"
    {
        return Err("Source update requires the documented HTTPS upstream; local remotes are left untouched".into());
    }
    let old_head = git(runner, root, &["rev-parse", "HEAD"])?;
    let known = runner
        .run(
            &CommandSpec::new("git", ["cat-file", "-e", &format!("{target}^{{commit}}")]).at(root),
        )?
        .success;
    if known {
        let contains = runner.run(
            &CommandSpec::new("git", ["merge-base", "--is-ancestor", target, &old_head]).at(root),
        )?;
        if contains.success {
            return Ok(Some(SourceUpdate {
                old_head,
                target: target.into(),
                recovery_branch: String::new(),
                changed: false,
            }));
        }
        if contains.code != Some(1) {
            return Err("Cannot determine source ancestry".into());
        }
    }
    if !git(runner, root, &["status", "--porcelain"])?.is_empty() {
        return Err("Checkout has local changes. Preserve them in a reviewed commit before automatic source update; no files were overwritten".into());
    }
    let ancestry_root = if known { root } else { source };
    let ancestor = runner.run(
        &CommandSpec::new("git", ["merge-base", "--is-ancestor", &old_head, target])
            .at(ancestry_root),
    )?;
    if !ancestor.success {
        return Err("Local source diverges from upstream. Merge it deliberately; automatic update preserves all branches and refuses a destructive guess".into());
    }
    Ok(Some(SourceUpdate {
        old_head,
        target: target.into(),
        recovery_branch: String::new(),
        changed: true,
    }))
}
fn read_settings(runner: &mut dyn Runner) -> Result<BTreeMap<String, String>, String> {
    let mut values = BTreeMap::new();
    for key in ["color-scheme", "gtk-theme"] {
        let result = checked(
            runner,
            &CommandSpec::new("gsettings", ["get", "org.gnome.desktop.interface", key]),
        )?;
        values.insert(key.into(), result.stdout.trim().into());
    }
    Ok(values)
}
fn service_state(runner: &mut dyn Runner) -> Result<BTreeMap<String, bool>, String> {
    let mut values = BTreeMap::new();
    for unit in [
        "desktop-foundation-shell.service",
        "desktop-foundation-clipboard.service",
        "desktop-foundation-notifications.service",
    ] {
        let result = runner.run(&CommandSpec::new(
            "systemctl",
            ["--user", "is-active", "--quiet", unit],
        ))?;
        values.insert(unit.into(), result.success);
    }
    Ok(values)
}
fn config_paths(
    root: &Path,
    source: &Path,
    facts: &HostFacts,
    plan: &Plan,
    runner: &mut dyn Runner,
) -> Result<Vec<PathBuf>, String> {
    let state = facts.state_home.join("desktop-foundation");
    let mut paths = Vec::new();
    let deploy = checked(
        runner,
        &CommandSpec::new(
            source.join("scripts/deploy").to_string_lossy(),
            [
                "--dry-run",
                "--json",
                "--profile",
                &plan.profile,
                "--keyring",
                &plan.keyring,
            ],
        ),
    )?;
    let targets: Vec<serde_json::Value> = serde_json::from_str(&deploy.stdout)
        .map_err(|e| format!("Invalid deployment target inventory: {e}"))?;
    for target in targets {
        let p = PathBuf::from(
            target["path"]
                .as_str()
                .ok_or("Deployment target lacks path")?,
        );
        paths.push(p);
    }
    if fs::symlink_metadata(state.join("manifest.json")).is_ok() {
        let value: serde_json::Value =
            crate::journal::read_owned_json(&state.join("manifest.json"))?;
        for entry in value["entries"]
            .as_array()
            .ok_or("Invalid deployment manifest entries")?
        {
            paths.push(PathBuf::from(
                entry["path"].as_str().ok_or("Manifest entry lacks path")?,
            ));
        }
    }
    for name in [
        "manifest.json",
        "niri.kdl",
        "hyprland.lua",
        "session-units",
        "keyring-provider.json",
        "preferences.json",
        "application-roles.json",
        "mimeapps.json",
        "mimeapps.v011-migrated.json",
        "mimeapps.original",
        "theme/current",
        "theme/previous",
        "theme/profile.json",
        "theme/brave/manifest.json",
        "launchers/odysseus.desktop",
    ] {
        paths.push(state.join(name));
    }
    for name in [
        "mimeapps.list",
        "desktop-foundation/application-roles.json",
        "desktop-foundation/keyring-provider.json",
    ] {
        paths.push(facts.config_home.join(name));
    }
    // Keep immutable previous/current bundles recoverable if cache maintenance runs.
    for name in ["current", "previous"] {
        let p = state.join("theme").join(name);
        if let Ok(target) = fs::read_link(&p) {
            let target = if target.is_absolute() {
                target
            } else {
                p.parent().ok_or("Missing theme parent")?.join(target)
            };
            if target.starts_with(state.join("theme")) {
                paths.push(target);
            }
        }
    }
    // Fish's mutable universal-variable file belongs to the user and is excluded.
    for checkout in [root, source] {
        if let Ok(entries) = fs::read_dir(checkout.join("terminal/fish")) {
            for entry in entries {
                let entry = entry.map_err(|e| e.to_string())?;
                if entry.file_name() == "fish_variables" {
                    continue;
                }
                paths.push(state.join("terminal/fish").join(entry.file_name()));
            }
        }
    }
    paths.extend(backend_paths(root));
    Ok(paths)
}
fn backend_paths(root: &Path) -> Vec<PathBuf> {
    [
        "native/foundation/target/release/desktop-foundationctl",
        "native/foundation/target/release/foundation-oo7-ready",
        "native/foundation/target/release/foundation-browser-policy",
        "native/nothing/target/release/foundation-nothing",
    ]
    .map(|p| root.join(p))
    .into()
}
fn remap(plan: &mut Plan, source: &Path, root: &Path) {
    let source = source.to_string_lossy();
    let root = root.to_string_lossy();
    for step in &mut plan.steps {
        for command in &mut step.commands {
            if let Some(suffix) = command
                .program
                .strip_prefix(source.as_ref())
                .filter(|s| s.starts_with('/'))
            {
                command.program = format!("{root}{suffix}");
            }
            for arg in &mut command.args {
                if let Some(suffix) = arg
                    .strip_prefix(source.as_ref())
                    .filter(|s| s.starts_with('/'))
                {
                    *arg = format!("{root}{suffix}");
                }
            }
            if let Some(cwd) = &command.cwd
                && let Ok(suffix) = cwd.strip_prefix(source.as_ref())
            {
                command.cwd = Some(PathBuf::from(root.as_ref()).join(suffix));
            }
        }
    }
}
fn publish_roles(facts: &HostFacts, plan: &Plan) -> Result<(), String> {
    if !plan.file_manager.adopted {
        return Ok(());
    }
    let path = facts
        .config_home
        .join("desktop-foundation/application-roles.json");
    let value = serde_json::json!({"files":{"desktop":plan.file_manager.desktop,"executable":plan.file_manager.executable,"package":plan.file_manager.package,"mimes":["inode/directory"]}});
    // This is a selected owned role override, not a browser/user-data export.
    let parent = path.parent().ok_or("Missing role parent")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    if fs::symlink_metadata(parent).is_ok_and(|m| m.is_symlink()) {
        return Err("Role override parent cannot be a symlink".into());
    }
    let bytes = serde_json::to_vec_pretty(&value).map_err(|e| e.to_string())?;
    if let Ok(existing) = fs::read(&path)
        && serde_json::from_slice::<serde_json::Value>(&existing)
            .ok()
            .as_ref()
            == Some(&value)
    {
        return Ok(());
    }
    if fs::read(&path).ok().as_deref() == Some(bytes.as_slice()) {
        return Ok(());
    }
    if fs::symlink_metadata(&path).is_ok_and(|m| m.is_symlink()) {
        return Err("Role override cannot be a symlink".into());
    }
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let temporary = parent.join(format!(".roles-{}.tmp", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&temporary)
        .map_err(|e| e.to_string())?;
    file.write_all(&bytes)
        .and_then(|_| file.sync_all())
        .map_err(|e| e.to_string())?;
    fs::rename(temporary, &path).map_err(|e| e.to_string())?;
    fs::File::open(parent)
        .and_then(|f| f.sync_all())
        .map_err(|e| e.to_string())
}
fn write_owned_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    write_owned_bytes(
        path,
        &serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?,
    )
}
fn write_owned_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let parent = path.parent().ok_or("Publication has no parent")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    if fs::symlink_metadata(parent).is_ok_and(|m| m.is_symlink())
        || fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink())
    {
        return Err(format!(
            "Refusing linked publication path {}",
            path.display()
        ));
    }
    if fs::read(path).ok().as_deref() == Some(bytes) {
        return Ok(());
    }
    let temporary = parent.join(format!(
        ".{}-{}.tmp",
        path.file_name()
            .ok_or("Missing file name")?
            .to_string_lossy(),
        std::process::id()
    ));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&temporary)
        .map_err(|e| e.to_string())?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|e| e.to_string())?;
    fs::rename(&temporary, path).map_err(|e| e.to_string())?;
    fs::File::open(parent)
        .and_then(|f| f.sync_all())
        .map_err(|e| e.to_string())
}
pub struct Engine<'a> {
    pub root: PathBuf,
    pub source: PathBuf,
    pub state: PathBuf,
    pub facts: HostFacts,
    pub runner: &'a mut dyn Runner,
}
impl Engine<'_> {
    fn locations(&self) -> BTreeMap<String, PathBuf> {
        [
            ("home", self.facts.home.clone()),
            ("config", self.facts.config_home.clone()),
            ("data", self.facts.data_home.clone()),
            ("state", self.facts.state_home.clone()),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v))
        .collect()
    }
    fn verify_context(&self, tx: &Transaction) -> Result<(), String> {
        if tx.locations != self.locations() {
            return Err("HOME/XDG locations differ from the transaction; restore its original user environment before applying recovery".into());
        }
        Ok(())
    }
    fn odysseus_launcher(&mut self, tx: &Transaction) -> Result<(), String> {
        let output = checked(
            self.runner,
            &CommandSpec::new(
                self.root.join("scripts/local-ai").to_string_lossy(),
                ["plan"],
            ),
        )?;
        let details: serde_json::Value =
            serde_json::from_str(&output.stdout).map_err(|e| e.to_string())?;
        if details["configured"] != true {
            return Err("Odysseus requires an existing configured Compose project; no containers or models were provisioned".into());
        }
        let state = self.facts.state_home.join("desktop-foundation");
        let target = self
            .facts
            .data_home
            .join("applications/desktop-foundation-odysseus.desktop");
        let source = state.join("launchers/odysseus.desktop");
        let manifest_path = state.join("manifest.json");
        let mut manifest = if manifest_path.exists() {
            crate::journal::read_owned_json::<serde_json::Value>(&manifest_path)?
        } else {
            serde_json::json!({"root":self.root,"entries":[]})
        };
        if manifest["root"] != self.root.to_string_lossy().as_ref() {
            return Err(
                "Another checkout owns this installation; module cannot replace its launcher"
                    .into(),
            );
        }
        let entries = manifest["entries"]
            .as_array_mut()
            .ok_or("Invalid ownership manifest")?;
        let position = entries
            .iter()
            .position(|e| e["path"] == target.to_string_lossy().as_ref());
        if let Some(index) = position {
            let expected = entries[index]["source"]
                .as_str()
                .ok_or("Invalid launcher source")?;
            if fs::read_link(&target).ok().as_deref() != Some(Path::new(expected)) {
                return Err("Odysseus launcher changed outside deployment; preserving it".into());
            }
        } else {
            use std::os::unix::fs::MetadataExt;
            let old = fs::symlink_metadata(&target).ok();
            let backup = old
                .as_ref()
                .map(|_| state.join(format!("backup-odysseus-{}", tx.id)));
            if backup
                .as_ref()
                .is_some_and(|p| fs::symlink_metadata(p).is_ok())
            {
                return Err("Unexpected Odysseus backup exists".into());
            }
            entries.push(serde_json::json!({"path":target,"source":source,"backup":backup,"original":old.as_ref().map(|m|vec![m.dev(),m.ino(),m.mode() as u64])}));
            write_owned_json(&manifest_path, &manifest)?;
            if let Some(backup) = backup {
                fs::rename(&target, backup).map_err(|e| e.to_string())?;
            }
        }
        let executable = self.root.join("scripts/local-ai");
        let quote = executable
            .to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('$', "\\$")
            .replace('`', "\\`");
        let content = format!(
            "[Desktop Entry]\nType=Application\nName=Odysseus\nComment=Open existing local AI\nExec=\"{quote}\" start\nIcon=applications-science\nTerminal=false\nCategories=Utility;\n"
        );
        write_owned_bytes(&source, content.as_bytes())?;
        if fs::read_link(&target).ok().as_deref() != Some(source.as_path()) {
            fs::create_dir_all(target.parent().ok_or("Missing applications directory")?)
                .map_err(|e| e.to_string())?;
            let temporary = target.with_file_name(format!(".odysseus-{}.link", tx.id));
            std::os::unix::fs::symlink(&source, &temporary).map_err(|e| e.to_string())?;
            fs::rename(&temporary, &target).map_err(|e| e.to_string())?;
        }
        write_owned_json(&manifest_path, &manifest)?;
        println!(
            "Existing Odysseus launcher registered; Docker, Ollama and models were not started or provisioned."
        );
        Ok(())
    }
    fn bootstrap_paru(&mut self, tx: &mut Transaction) -> Result<(), String> {
        if unsafe { libc::geteuid() } == 0 {
            return Err("AUR recipes cannot run as root".into());
        }
        if !tx.request.approvals.contains("aur") {
            return Err("AUR recipe execution requires --approve aur".into());
        }
        let directory = self
            .state
            .join("transactions")
            .join(&tx.id)
            .join("paru-recipe");
        if !directory.exists() {
            checked(
                self.runner,
                &CommandSpec::new(
                    "git",
                    [
                        "-c",
                        "http.sslVerify=true",
                        "-c",
                        "http.followRedirects=false",
                        "clone",
                        "--depth",
                        "1",
                        "--",
                        "https://aur.archlinux.org/paru.git",
                        directory.to_str().ok_or("NonUTF8 build path")?,
                    ],
                ),
            )?;
        }
        checked(
            self.runner,
            &CommandSpec::new("git", ["diff", "--exit-code", "HEAD", "--"]).at(&directory),
        )?;
        let list = git(self.runner, &directory, &["ls-files"])?;
        if !list.lines().any(|name| name == "PKGBUILD")
            || !list.lines().any(|name| name == ".SRCINFO")
        {
            return Err(
                "Downloaded AUR recipe lacks PKGBUILD or .SRCINFO; no build executed".into(),
            );
        }
        let mut hash = Sha256::new();
        let mut total = 0;
        for name in list.lines() {
            let path = directory.join(name);
            if Path::new(name).is_absolute()
                || Path::new(name)
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                return Err("Unsafe path in AUR recipe".into());
            }
            let metadata = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
            if !metadata.is_file() || metadata.len() > 1024 * 1024 {
                return Err(
                    "AUR recipe contains a link/special/oversized file; review manually".into(),
                );
            }
            let bytes = fs::read(&path).map_err(|e| e.to_string())?;
            total += bytes.len();
            if total > 1024 * 1024 {
                return Err("AUR recipe exceeds review bound".into());
            }
            hash.update(name);
            hash.update(&bytes);
            println!("AUR recipe {name}:\n{}", String::from_utf8_lossy(&bytes));
        }
        let digest = format!("{:x}", hash.finalize());
        if tx.aur_recipe.as_ref().is_some_and(|saved| saved != &digest) {
            return Err("AUR recipe changed since journaled review".into());
        }
        tx.aur_recipe = Some(digest.clone());
        self.save(tx)?;
        println!(
            "Explicitly approved AUR recipe digest {digest}; makepkg runs as the login user and retains package-manager confirmation."
        );
        checked(
            self.runner,
            &CommandSpec::new(
                "env",
                [
                    "RUSTUP_TOOLCHAIN=1.98.1",
                    "makepkg",
                    "--syncdeps",
                    "--install",
                    "--needed",
                ],
            )
            .at(&directory)
            .interactive(),
        )?;
        Ok(())
    }
    fn save(&self, tx: &Transaction) -> Result<(), String> {
        atomic_json(
            &self
                .state
                .join("transactions")
                .join(&tx.id)
                .join("journal.json"),
            tx,
        )
    }
    fn checkpoint_dir(&self, tx: &Transaction) -> PathBuf {
        self.state
            .join("transactions")
            .join(&tx.id)
            .join("checkpoint")
    }
    fn load(&self) -> Result<Transaction, String> {
        let id: String = read_json(&self.state.join("current.json"))?;
        if id.is_empty()
            || id.len() > 100
            || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err("Invalid transaction identifier".into());
        }
        let tx: Transaction = read_json(
            &self
                .state
                .join("transactions")
                .join(&id)
                .join("journal.json"),
        )?;
        if tx.version != 1
            || tx.plan.schema_version != 1
            || tx.root != self.root
            || tx.id != id
            || tx.plan_digest != plan_digest(&tx.plan)?
        {
            return Err("Transaction schema, owner, or plan digest mismatch".into());
        }
        Ok(tx)
    }
    pub fn install(
        &mut self,
        mut plan: Plan,
        request: Request,
        source_update: Option<SourceUpdate>,
    ) -> Result<Transaction, String> {
        if source_update.as_ref().is_some_and(|s| s.changed)
            && (request.module.is_some() || request.packages_only)
        {
            return Err("Source updates require Standard install/update so the whole desktop and native binaries have a configuration checkpoint. Independent modules use the current reviewed checkout".into());
        }
        if !plan.valid || !plan.conflicts.is_empty() {
            return Err(format!(
                "Installation blocked: {}",
                plan.conflicts.join("; ")
            ));
        }
        let missing: Vec<_> = plan
            .required_approvals
            .difference(&request.approvals)
            .collect();
        if !missing.is_empty() {
            return Err(format!(
                "Review the plan and supply --approve for: {missing:?}; --yes does not approve security/AUR changes"
            ));
        }
        let _lock = Lock::acquire(&self.state)?;
        if self.state.join("current.json").exists() {
            let previous = self.load()?;
            if !matches!(previous.status, Status::Succeeded | Status::RolledBack) {
                return Err(format!(
                    "Unfinished transaction {}; use resume or rollback before starting another",
                    previous.id
                ));
            }
        }
        remap(&mut plan, &self.source, &self.root);
        let id = format!(
            "{}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|e| e.to_string())?
                .as_nanos(),
            std::process::id()
        );
        let mut tx = Transaction {
            version: 1,
            id,
            root: self.root.clone(),
            locations: self.locations(),
            plan_digest: plan_digest(&plan)?,
            plan,
            request,
            status: Status::Pending,
            phases: BTreeMap::new(),
            error: None,
            source: source_update,
            settings_before: BTreeMap::new(),
            settings_after: BTreeMap::new(),
            service_before: BTreeMap::new(),
            retained_package_changes: false,
            retained_system_changes: false,
            aur_recipe: None,
        };
        self.save(&tx)?;
        atomic_json(&self.state.join("current.json"), &tx.id)?;
        self.execute(&mut tx)?;
        Ok(tx)
    }
    pub fn resume(&mut self) -> Result<Transaction, String> {
        let _lock = Lock::acquire(&self.state)?;
        let mut tx = self.load()?;
        self.verify_context(&tx)?;
        if tx.status == Status::Succeeded {
            return Ok(tx);
        }
        if tx.status == Status::RolledBack {
            return Err("Transaction already rolled back; create a new plan".into());
        }
        if self.checkpoint_dir(&tx).exists() {
            Checkpoint::load(&self.checkpoint_dir(&tx))?.verify()?;
            self.verify_settings(&tx)?;
        }
        // Running phases are retried only after guarded config receipts still match.
        self.execute(&mut tx)?;
        Ok(tx)
    }
    fn verify_settings(&mut self, tx: &Transaction) -> Result<(), String> {
        if !tx.settings_after.is_empty() && read_settings(self.runner)? != tx.settings_after {
            return Err("Desktop preferences changed after installer phase; preserve these edits and review recovery manually".into());
        }
        Ok(())
    }
    fn source_update(&mut self, tx: &mut Transaction) -> Result<(), String> {
        let Some(update) = tx.source.clone().filter(|s| s.changed) else {
            return Ok(());
        };
        let head = git(self.runner, &self.root, &["rev-parse", "HEAD"])?;
        if head == update.target {
            tx.phases.insert("source".into(), Status::Succeeded);
            self.save(tx)?;
            return Ok(());
        }
        if head != update.old_head
            || !git(self.runner, &self.root, &["status", "--porcelain"])?.is_empty()
        {
            return Err("Source changed since reviewed plan; refusing automatic checkout".into());
        }
        git(
            self.runner,
            &self.root,
            &[
                "-c",
                "http.sslVerify=true",
                "-c",
                "http.followRedirects=false",
                "fetch",
                "--no-tags",
                "https://github.com/ppqalt/desktop-foundation.git",
                &update.target,
            ],
        )?;
        if update.recovery_branch.is_empty() {
            let name = format!("foundation/pre-install-{}", tx.id);
            tx.source
                .as_mut()
                .ok_or("Missing source journal")?
                .recovery_branch = name;
            self.save(tx)?;
        }
        let recovery = tx
            .source
            .as_ref()
            .ok_or("Missing source journal")?
            .recovery_branch
            .clone();
        let branch = self
            .runner
            .run(&CommandSpec::new("git", ["rev-parse", "--verify", &recovery]).at(&self.root))?;
        if branch.success {
            if branch.stdout.trim() != update.old_head {
                return Err("Recovery branch was changed outside installer".into());
            }
        } else {
            git(
                self.runner,
                &self.root,
                &["branch", &recovery, &update.old_head],
            )?;
        }
        tx.phases.insert("source".into(), Status::Running);
        self.save(tx)?;
        if tx.service_before.get("desktop-foundation-shell.service") == Some(&true) {
            checked(
                self.runner,
                &CommandSpec::new(
                    "systemctl",
                    ["--user", "stop", "desktop-foundation-shell.service"],
                ),
            )?;
        }
        git(
            self.runner,
            &self.root,
            &["merge", "--ff-only", &update.target],
        )?;
        tx.phases.insert("source".into(), Status::Succeeded);
        self.save(tx)
    }
    fn execute(&mut self, tx: &mut Transaction) -> Result<(), String> {
        tx.status = Status::Running;
        self.save(tx)?;
        let outcome = (|| {
            // No source or desktop mutation before a complete checkpoint exists.
            let desktop =
                tx.request.module.is_none() || tx.request.module.as_deref() == Some("core");
            if (desktop || tx.request.module.as_deref() == Some("odysseus"))
                && !tx.request.packages_only
                && tx.phases.get("checkpoint") != Some(&Status::Succeeded)
            {
                if !self.checkpoint_dir(tx).exists() {
                    let paths = if desktop {
                        config_paths(&self.root, &self.source, &self.facts, &tx.plan, self.runner)?
                    } else {
                        vec![
                            self.facts
                                .state_home
                                .join("desktop-foundation/manifest.json"),
                            self.facts
                                .state_home
                                .join("desktop-foundation/launchers/odysseus.desktop"),
                            self.facts
                                .data_home
                                .join("applications/desktop-foundation-odysseus.desktop"),
                        ]
                    };
                    Checkpoint::capture(&self.checkpoint_dir(tx), &self.facts.home, &paths)?;
                }
                if desktop {
                    if self.facts.executables.contains_key("gsettings") {
                        tx.settings_before = read_settings(self.runner)?;
                        tx.settings_after = tx.settings_before.clone();
                    }
                    tx.service_before = service_state(self.runner)?;
                }
                tx.phases.insert("checkpoint".into(), Status::Succeeded);
                self.save(tx)?;
            }
            self.source_update(tx)?;
            let checkpoint = self.checkpoint_dir(tx);
            if checkpoint.exists() {
                let mut cp = Checkpoint::load(&checkpoint)?;
                cp.verify()?;
                if desktop {
                    publish_roles(&self.facts, &tx.plan)?;
                    cp.seal_paths(&[self
                        .facts
                        .config_home
                        .join("desktop-foundation/application-roles.json")])?;
                }
            }
            for step in tx.plan.steps.clone() {
                // Verification is deliberately rerun on resume, not trusted from the old journal.
                if tx.phases.get(&step.id) == Some(&Status::Succeeded)
                    && !step.id.contains("verif")
                    && step.id != "doctor"
                {
                    continue;
                }
                if checkpoint.exists() {
                    Checkpoint::load(&checkpoint)?.verify()?;
                    self.verify_settings(tx)?;
                }
                println!("{}: {}", step.id, step.label);
                tx.phases.insert(step.id.clone(), Status::Running);
                self.save(tx)?;
                if step.id.contains("package") || step.id.contains("aur") {
                    tx.retained_package_changes = true;
                    self.save(tx)?;
                }
                if matches!(step.id.as_str(), "services" | "greeter") {
                    tx.retained_system_changes = true;
                    self.save(tx)?;
                }
                if step.id == "deploy" && tx.settings_before.is_empty() {
                    tx.settings_before = read_settings(self.runner)?;
                    tx.settings_after = tx.settings_before.clone();
                    self.save(tx)?;
                }
                let result = (|| {
                    if step.id == "aur-bootstrap" {
                        self.bootstrap_paru(tx)?;
                    }
                    for command in &step.commands {
                        let mut command = command.clone();
                        if step.id == "deploy" && command.program.ends_with("/scripts/deploy") {
                            command
                                .args
                                .extend(["--backup-prefix".into(), tx.id.clone()]);
                        }
                        checked(self.runner, &command)?;
                    }
                    if step.id == "odysseus" {
                        self.odysseus_launcher(tx)?;
                    }
                    Ok::<_, String>(())
                })();
                // Only known configuration publishers may claim changed paths.
                // A user edit during a long build/download remains an external edit.
                if checkpoint.exists() {
                    let mut cp = Checkpoint::load(&checkpoint)?;
                    match step.id.as_str() {
                        "deploy" => cp.seal()?,
                        "preferences" => cp.seal_paths(&[self
                            .facts
                            .state_home
                            .join("desktop-foundation/preferences.json")])?,
                        "build-backend" | "build-nothing" => {
                            cp.seal_paths(&backend_paths(&self.root))?
                        }
                        "applications" => cp.seal_paths(&[
                            self.facts.config_home.join("mimeapps.list"),
                            self.facts
                                .state_home
                                .join("desktop-foundation/application-roles.json"),
                            self.facts
                                .state_home
                                .join("desktop-foundation/mimeapps.json"),
                            self.facts
                                .state_home
                                .join("desktop-foundation/mimeapps.v011-migrated.json"),
                            self.facts
                                .state_home
                                .join("desktop-foundation/mimeapps.original"),
                        ])?,
                        "odysseus" => cp.seal_paths(&[
                            self.facts
                                .state_home
                                .join("desktop-foundation/manifest.json"),
                            self.facts
                                .state_home
                                .join("desktop-foundation/launchers/odysseus.desktop"),
                            self.facts
                                .data_home
                                .join("applications/desktop-foundation-odysseus.desktop"),
                        ])?,
                        _ => cp.verify()?,
                    }
                    cp.verify()?;
                    if !tx.settings_before.is_empty()
                        && matches!(step.id.as_str(), "deploy" | "preferences")
                    {
                        tx.settings_after = read_settings(self.runner)?;
                    } else {
                        self.verify_settings(tx)?;
                    }
                }
                if let Err(error) = result {
                    tx.phases.insert(step.id, Status::Failed);
                    return Err(error);
                }
                tx.phases.insert(step.id, Status::Succeeded);
                self.save(tx)?;
            }
            if tx.service_before.get("desktop-foundation-shell.service") == Some(&true) {
                checked(
                    self.runner,
                    &CommandSpec::new(
                        "systemctl",
                        ["--user", "restart", "desktop-foundation-shell.service"],
                    ),
                )?;
            }
            Ok::<_, String>(())
        })();
        match outcome {
            Ok(()) => {
                tx.status = Status::Succeeded;
                tx.error = None;
                self.save(tx)
            }
            Err(error) => {
                tx.status = Status::Failed;
                tx.error = Some(error.clone());
                self.save(tx)?;
                // Configuration rollback is automatic; package/system adapters retain their journals.
                if self.checkpoint_dir(tx).exists() {
                    match self.restore(tx) {
                        Ok(()) => eprintln!(
                            "Desktop configuration checkpoint restored. Package and approved system-service/login changes may remain; journal {}",
                            tx.id
                        ),
                        Err(recovery) => eprintln!(
                            "Automatic recovery stopped safely: {recovery}. Journal {}",
                            tx.id
                        ),
                    }
                }
                Err(format!(
                    "{error}. Recovery journal: {}",
                    self.state.join("transactions").join(&tx.id).display()
                ))
            }
        }
    }
    fn restore(&mut self, tx: &mut Transaction) -> Result<(), String> {
        self.verify_settings(tx)?;
        if self.checkpoint_dir(tx).exists() {
            Checkpoint::load(&self.checkpoint_dir(tx))?.rollback()?;
        }
        for (key, value) in &tx.settings_before {
            checked(
                self.runner,
                &CommandSpec::new(
                    "gsettings",
                    ["set", "org.gnome.desktop.interface", key, value],
                ),
            )?;
        }
        tx.settings_after = tx.settings_before.clone();
        self.save(tx)?;
        if let Some(source) = &tx.source.clone().filter(|s| s.changed) {
            let head = git(self.runner, &self.root, &["rev-parse", "HEAD"])?;
            if !git(self.runner, &self.root, &["status", "--porcelain"])?.is_empty() {
                return Err("Source has later local edits; configuration restored but Git recovery requires review".into());
            }
            if head == source.target {
                let branch = format!("foundation/recovered-{}", tx.id);
                git(
                    self.runner,
                    &self.root,
                    &["switch", "-c", &branch, &source.old_head],
                )?;
            } else if head != source.old_head {
                return Err(
                    "Git HEAD changed outside transaction; refusing source recovery".into(),
                );
            }
        }
        if !tx.service_before.is_empty() {
            checked(
                self.runner,
                &CommandSpec::new("systemctl", ["--user", "daemon-reload"]),
            )?;
            for (unit, active) in &tx.service_before {
                let action = if *active { "restart" } else { "stop" };
                checked(
                    self.runner,
                    &CommandSpec::new("systemctl", ["--user", action, unit]),
                )?;
            }
        }
        tx.status = Status::RolledBack;
        self.save(tx)
    }
    pub fn rollback(&mut self) -> Result<Transaction, String> {
        let _lock = Lock::acquire(&self.state)?;
        let mut tx = self.load()?;
        self.verify_context(&tx)?;
        if tx.status != Status::RolledBack {
            self.restore(&mut tx)?;
        }
        Ok(tx)
    }
    pub fn status(&self) -> Result<Transaction, String> {
        self.load()
    }
}
