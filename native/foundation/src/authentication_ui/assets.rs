//! Fixed, credential-free greeter assets. The publisher never reads user source paths.
use super::*;
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    time::Duration,
};
const DIRECTORY: &str = "/var/lib/desktop-foundation/authentication-ui";
const THEME: &str = super::greeter::ASSETS;
const HELPER: &str = "/usr/local/libexec/desktop-foundation-auth-ui";
const CONFIG: &str = "/etc/greetd/desktop-foundation-ui.toml";
const SERVICE: &str = "/etc/systemd/system/greetd.service.d/40-desktop-foundation-ui.conf";
// Keep driver diagnostics on VT12 and in the journal. Never block recovery
// if kbd is missing or the console does not support redirection.
const SERVICE_CONTENT: &[u8] = b"[Service]\nExecStartPre=-/usr/bin/setlogcons -C /dev/tty12 12\nExecStopPost=-/usr/bin/setlogcons -C /dev/tty12 0\nExecStart=\nExecStart=/usr/bin/greetd --config /etc/greetd/desktop-foundation-ui.toml\n";
const LEGACY_SERVICE_CONTENT: &[u8] = b"[Service]\nExecStart=\nExecStart=/usr/bin/greetd --config /etc/greetd/desktop-foundation-ui.toml\n";
const SELECTOR: &str = "/etc/systemd/system/display-manager.service";
const MAX_MEDIA: u64 = 512 * 1024 * 1024;
const CODE: &[(&str, &str)] = &[
    ("greet.qml", "shell/greet.qml"),
    ("niri.kdl", "session/authentication/greeter/niri.kdl"),
    ("auth/AuthDefaults.qml", "shell/auth/AuthDefaults.qml"),
    ("auth/AuthScene.qml", "shell/auth/AuthScene.qml"),
    ("auth/AuthWander.qml", "shell/auth/AuthWander.qml"),
    ("auth/AuthWallpaper.qml", "shell/auth/AuthWallpaper.qml"),
    ("auth/MpvSurface.qml", "shell/auth/MpvSurface.qml"),
    ("auth/RuntimeCheck.qml", "shell/auth/RuntimeCheck.qml"),
];
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Media {
    file: String,
    sha256: String,
    bytes: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    schema: u32,
    view: View,
    media: Vec<Media>,
    #[serde(default)]
    outputs: BTreeMap<String, View>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Account {
    uid: u32,
    gid: u32,
    home: PathBuf,
}
#[derive(Serialize, Deserialize)]
struct Owned {
    managed: String,
    original: Option<String>,
    backup: Option<PathBuf>,
    mode: u32,
    #[serde(default)]
    pending: Option<String>,
}
fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}
fn require_root() -> Result<()> {
    if unsafe { libc::geteuid() } != 0 {
        Err(invalid(
            "Authentication presentation installation requires administrator authentication",
        ))
    } else {
        Ok(())
    }
}
fn export_dir() -> Result<PathBuf> {
    Ok(state::xdg("XDG_STATE_HOME", ".local/state")?
        .join("desktop-foundation/authentication-ui/export"))
}
fn data_path(home: &Path) -> PathBuf {
    home.join(".local/state/desktop-foundation/authentication-ui/export")
}
fn read_owned(path: &Path, uid: u32, limit: u64) -> Result<Vec<u8>> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let m = file.metadata()?;
    if !m.is_file() || m.uid() != uid || m.mode() & 0o022 != 0 || m.len() > limit {
        return Err(invalid(
            "Authentication data must be a bounded regular file owned by the registered account",
        ));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(invalid("Authentication data grew beyond its limit"));
    }
    Ok(bytes)
}
fn protected(path: &Path) -> Result<()> {
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(m) if m.file_type().is_symlink() || m.uid() != 0 || m.mode() & 0o022 != 0 => {
                return Err(invalid("Unprotected authentication asset path"));
            }
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
fn directory(path: &Path) -> Result<()> {
    protected(path)?;
    if !path.exists() {
        if let Some(parent) = path.parent() {
            directory(parent)?;
        }
        fs::create_dir(path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    }
    if !path.is_dir() {
        return Err(invalid("Authentication asset parent is not a directory"));
    }
    Ok(())
}
fn write(path: &Path, data: &[u8], mode: u32) -> Result<()> {
    protected(path)?;
    directory(
        path.parent()
            .ok_or_else(|| invalid("Missing asset parent"))?,
    )?;
    state::atomic(path, data, mode)
}
fn account() -> Result<Account> {
    let uid = std::env::var("PKEXEC_UID")
        .or_else(|_| std::env::var("SUDO_UID"))
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|v| *v >= 1000 && *v < 65534)
        .ok_or_else(|| {
            invalid("Install from the desktop account using sudo or administrator authentication")
        })?;
    let out = crate::process::checked(
        &["getent".into(), "passwd".into(), uid.to_string()],
        None,
        Duration::from_secs(3),
        true,
    )?;
    let text = String::from_utf8(out.stdout).map_err(|_| invalid("Invalid account record"))?;
    let f: Vec<_> = text.trim_end().split(':').collect();
    if f.len() != 7
        || f[2] != uid.to_string()
        || !f[5].starts_with('/')
        || f[6].ends_with("nologin")
    {
        return Err(invalid("Invalid authentication desktop account"));
    }
    Ok(Account {
        uid,
        gid: f[3].parse().map_err(|_| invalid("Invalid account group"))?,
        home: f[5].into(),
    })
}
fn valid_media_name(name: &str, hash: &str) -> bool {
    [format!("{hash}.png"), format!("{hash}.mp4")].contains(&name.to_string())
}
fn validate_view(view: &View, media: &[Media]) -> Result<()> {
    if view.schema != 1
        || view.stage != Stage::Login
        || view.output.len() > 128
        || view.output.chars().any(|c| c.is_control())
    {
        return Err(invalid("Invalid authentication view"));
    }
    view.settings.validate()?;
    if view.palette.len() > 32
        || view.palette.values().any(|v| !colour(v))
        || view.information.len() > 16
        || view.information.values().any(|v| v.len() > 2048)
        || !["solid", "image", "video", "procedural"].contains(&view.wallpaper.kind.as_str())
        || !colour(&view.wallpaper.color)
    {
        return Err(invalid("Invalid authentication presentation data"));
    }
    for (url, fallback) in [
        (&view.wallpaper.url, false),
        (&view.wallpaper.fallback_url, true),
    ] {
        if url.is_empty() {
            continue;
        }
        if !media.iter().any(|m| &m.file == url) || (fallback && !url.ends_with(".png")) {
            return Err(invalid(
                "Authentication wallpaper must reference a verified exported asset",
            ));
        }
    }
    if (view.wallpaper.kind == "image" && !view.wallpaper.url.ends_with(".png"))
        || (view.wallpaper.kind == "video" && !view.wallpaper.url.ends_with(".mp4"))
    {
        return Err(invalid("Authentication wallpaper asset type mismatch"));
    }
    Ok(())
}
fn exported(path: &Path, account: &Account) -> Result<Export> {
    let data = read_owned(&path.join("request.json"), account.uid, 512 * 1024)?;
    let export: Export = serde_json::from_slice(&data)?;
    if export.schema != 1 || export.media.len() > 66 || export.outputs.len() > 32 {
        return Err(invalid("Invalid authentication publication request"));
    }
    let mut names = std::collections::BTreeSet::new();
    for media in &export.media {
        if !valid_media_name(&media.file, &media.sha256)
            || !names.insert(&media.file)
            || media.bytes > MAX_MEDIA
            || media.sha256.len() != 64
            || !media.sha256.bytes().all(|v| v.is_ascii_hexdigit())
        {
            return Err(invalid("Invalid authentication media manifest"));
        }
    }
    validate_view(&export.view, &export.media)?;
    for (output, view) in &export.outputs {
        if output != &view.output {
            return Err(invalid("Authentication output mismatch"));
        }
        validate_view(view, &export.media)?;
    }
    Ok(export)
}
fn export_media(
    directory: &Path,
    original: &Path,
    video: bool,
    media: &mut Vec<Media>,
) -> Result<String> {
    let data = if video {
        read_user_media(original)?
    } else {
        let image = crate::media::first_frame(original)?;
        let mut data = std::io::Cursor::new(Vec::new());
        image
            .write_to(&mut data, image::ImageFormat::Png)
            .map_err(|e| invalid(e.to_string()))?;
        data.into_inner()
    };
    let hash = digest(&data);
    let name = format!("{hash}.{}", if video { "mp4" } else { "png" });
    if !media.iter().any(|m| m.file == name) {
        state::atomic(&directory.join(&name), &data, 0o600)?;
        media.push(Media {
            file: name.clone(),
            sha256: hash,
            bytes: data.len() as u64,
        });
    }
    Ok(name)
}
fn prepare_view(root: &Path, output: &str, path: &Path, media: &mut Vec<Media>) -> Result<View> {
    let mut view = snapshot(root, Stage::Login, output);
    if !view.wallpaper.url.is_empty() {
        let original = state::path_from_file_uri(&view.wallpaper.url)?;
        view.wallpaper.url = export_media(path, &original, view.wallpaper.kind == "video", media)?;
    }
    if !view.wallpaper.fallback_url.is_empty() {
        let original = state::path_from_file_uri(&view.wallpaper.fallback_url)?;
        view.wallpaper.fallback_url = export_media(path, &original, false, media)?;
    }
    view.sources.clear();
    view.diagnostics.clear();
    view.settings.wallpaper.path.clear();
    view.settings.wallpaper.fallback.clear();
    Ok(view)
}
pub(super) fn export(root: &Path, mut output: impl std::io::Write) -> Result<()> {
    if unsafe { libc::geteuid() } == 0 {
        return Err(invalid(
            "Prepare public authentication assets as the desktop account, not root",
        ));
    }
    let path = export_dir()?;
    state::private_directory(&path)?;
    let mut media = vec![];
    let view = prepare_view(root, "", &path, &mut media)?;
    let effective = crate::config_layers::load(root, "authentication-ui", None)?;
    let document: Document = serde_json::from_value(effective.settings)?;
    let mut outputs = BTreeMap::new();
    for output in document.monitors.keys() {
        outputs.insert(
            output.clone(),
            prepare_view(root, output, &path, &mut media)?,
        );
    }
    let request = Export {
        schema: 1,
        view,
        media,
        outputs,
    };
    let data = serde_json::to_vec(&request)?;
    if data.len() > 512 * 1024 {
        return Err(invalid("Authentication publication request exceeds limit"));
    }
    state::atomic(&path.join("request.json"), &data, 0o600)?;
    writeln!(
        output,
        "Prepared public authentication wallpaper and settings"
    )?;
    Ok(())
}
fn read_user_media(path: &Path) -> Result<Vec<u8>> {
    let file = fs::File::open(path)?;
    let m = file.metadata()?;
    if !m.is_file() || m.len() > MAX_MEDIA {
        return Err(invalid(
            "Authentication media must be a regular file no larger than 512 MiB",
        ));
    }
    let mut data = vec![];
    file.take(MAX_MEDIA + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX_MEDIA {
        return Err(invalid("Authentication media grew beyond its limit"));
    }
    Ok(data)
}
fn journal() -> PathBuf {
    Path::new(DIRECTORY).join("manifest.json")
}
fn load_journal() -> Result<BTreeMap<String, Owned>> {
    let p = journal();
    if !p.exists() {
        return Ok(BTreeMap::new());
    }
    protected(&p)?;
    serde_json::from_slice(&read_owned(&p, 0, 1024 * 1024)?).map_err(Into::into)
}
fn owned_target(name: &str) -> bool {
    name == HELPER
        || name == CONFIG
        || name == SERVICE
        || name == "/etc/systemd/system/desktop-foundation-auth-assets.path"
        || name == "/etc/systemd/system/desktop-foundation-auth-assets.service"
        || name.starts_with(&format!("{THEME}/")) && !name.contains("..")
}
fn install_file(
    entries: &mut BTreeMap<String, Owned>,
    path: &Path,
    data: &[u8],
    mode: u32,
) -> Result<()> {
    let name = path
        .to_str()
        .ok_or_else(|| invalid("Invalid authentication asset target"))?;
    if !owned_target(name) {
        return Err(invalid("Unexpected authentication asset target"));
    }
    protected(path)?;
    if let Some(entry) = entries.get(name) {
        if path.exists() && {
            let current = digest(&read_owned(path, 0, MAX_MEDIA)?);
            current != entry.managed
                && Some(&current) != entry.pending.as_ref()
                && Some(&current) != entry.original.as_ref()
        } {
            return Err(invalid(
                "Authentication asset changed outside DF; preserved",
            ));
        }
    } else {
        let old = if path.exists() {
            Some(read_owned(path, 0, MAX_MEDIA)?)
        } else {
            None
        };
        let backup = old
            .as_ref()
            .map(|_| Path::new(DIRECTORY).join(format!("original-{}", digest(name.as_bytes()))));
        if let (Some(old), Some(backup)) = (&old, &backup) {
            write(backup, old, 0o600)?;
        }
        entries.insert(
            name.into(),
            Owned {
                managed: String::new(),
                pending: None,
                original: old.as_ref().map(|b| digest(b)),
                backup,
                mode: fs::metadata(path).map(|m| m.mode() & 0o777).unwrap_or(mode),
            },
        );
    }
    entries.get_mut(name).unwrap().pending = Some(digest(data));
    write(&journal(), &serde_json::to_vec_pretty(entries)?, 0o600)?;
    write(path, data, mode)?;
    entries.get_mut(name).unwrap().managed = digest(data);
    entries.get_mut(name).unwrap().pending = None;
    write(&journal(), &serde_json::to_vec_pretty(entries)?, 0o600)
}
fn public_view(mut view: View, media: &BTreeMap<String, String>) -> Result<View> {
    // Never preserve user-provided paths, URLs or watchers in a login process.
    view.wallpaper.url = if view.wallpaper.url.is_empty() {
        String::new()
    } else {
        media
            .get(&view.wallpaper.url)
            .cloned()
            .ok_or_else(|| invalid("Missing verified wallpaper"))?
    };
    view.wallpaper.fallback_url = if view.wallpaper.fallback_url.is_empty() {
        String::new()
    } else {
        media
            .get(&view.wallpaper.fallback_url)
            .cloned()
            .ok_or_else(|| invalid("Missing verified wallpaper fallback"))?
    };
    view.sources.clear();
    view.diagnostics.clear();
    view.settings.wallpaper.path.clear();
    view.settings.wallpaper.fallback.clear();
    Ok(view)
}
fn publish_for(account: &Account, entries: &mut BTreeMap<String, Owned>) -> Result<()> {
    let data = data_path(&account.home);
    let request = exported(&data, account)?;
    let mut urls = BTreeMap::new();
    for media in &request.media {
        let bytes = read_owned(&data.join(&media.file), account.uid, MAX_MEDIA)?;
        if bytes.len() as u64 != media.bytes || digest(&bytes) != media.sha256 {
            return Err(invalid("Authentication media changed during publication"));
        }
        if media.file.ends_with(".png") && !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err(invalid("Invalid authentication image"));
        }
        let target = Path::new(THEME).join("media").join(&media.file);
        install_file(entries, &target, &bytes, 0o644)?;
        urls.insert(media.file.clone(), state::file_uri(&target)?);
    }
    let mut value = serde_json::to_value(public_view(request.view, &urls)?)?;
    let mut outputs = BTreeMap::new();
    for (name, view) in request.outputs {
        outputs.insert(name, public_view(view, &urls)?);
    }
    value["outputs"] = serde_json::to_value(outputs)?;
    install_file(
        entries,
        &Path::new(THEME).join("settings.json"),
        &serde_json::to_vec(&value)?,
        0o644,
    )
}
pub(super) fn installation_status() -> (bool, bool) {
    (
        [
            Path::new(HELPER),
            Path::new(SERVICE),
            &Path::new(THEME).join("greet.qml"),
        ]
        .iter()
        .any(|path| path.is_file()),
        // The journal lives under a root-only directory. Only the exact DF
        // greetd drop-in may stand in for an unreadable journal during discovery.
        // The privileged installer still verifies asset ownership and hashes.
        match fs::metadata(journal()) {
            Ok(meta) => meta.is_file(),
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => fs::read(SERVICE)
                .is_ok_and(|bytes| bytes == SERVICE_CONTENT || bytes == LEGACY_SERVICE_CONTENT),
            Err(_) => false,
        },
    )
}

pub(super) fn install(root: &Path) -> Result<()> {
    require_root()?;
    let account = account()?;
    let data = data_path(&account.home);
    exported(&data, &account)?;
    directory(Path::new(DIRECTORY))?;
    let _lock = state::lock(&Path::new(DIRECTORY).join("lock"), Duration::from_secs(5))?;
    let mut entries = load_journal()?;
    for (dest, source) in CODE {
        let bytes = fs::read(root.join(source))?;
        install_file(&mut entries, &Path::new(THEME).join(dest), &bytes, 0o644)?;
    }
    let font = root.join("fonts/googlesansflex/GoogleSansFlex.ttf");
    let font = if font.is_file() {
        font
    } else {
        fs::read_dir(root.join("fonts/googlesansflex"))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| p.extension().is_some_and(|e| e == "ttf"))
            .ok_or_else(|| invalid("Missing approved Google Sans Flex font"))?
    };
    install_file(
        &mut entries,
        &Path::new(THEME).join("auth/fonts/GoogleSansFlex.ttf"),
        &fs::read(font)?,
        0o644,
    )?;
    let plugin_dir = root.join("native/auth-wallpaper/build/qml/Foundation/Auth");
    for name in ["qmldir", "libfoundationauthplugin.so"] {
        install_file(
            &mut entries,
            &Path::new(THEME).join("qml/Foundation/Auth").join(name),
            &fs::read(plugin_dir.join(name))?,
            0o644,
        )?;
    }
    let name = crate::process::checked(
        &["getent".into(), "passwd".into(), account.uid.to_string()],
        None,
        Duration::from_secs(3),
        true,
    )?;
    let name = String::from_utf8(name.stdout).map_err(|_| invalid("Invalid login account"))?;
    let name = name
        .split(':')
        .next()
        .filter(|n| {
            !n.is_empty()
                && n.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        })
        .ok_or_else(|| invalid("Unsupported login account name"))?;
    install_file(
        &mut entries,
        &Path::new(THEME).join("accounts.json"),
        &serde_json::to_vec(&json!([{"name":name,"label":name}]))?,
        0o644,
    )?;
    let helper = fs::read(root.join("native/foundation/target/release/foundation-auth-ui"))?;
    if !helper.starts_with(b"\x7fELF") {
        return Err(invalid(
            "Build native authentication presentation helper first",
        ));
    }
    install_file(&mut entries, Path::new(HELPER), &helper, 0o755)?;
    publish_for(&account, &mut entries)?;
    write(
        &Path::new(DIRECTORY).join("account.json"),
        &serde_json::to_vec(&account)?,
        0o600,
    )?;
    let watch = data.join("request.json");
    let watch = watch
        .to_str()
        .filter(|p| !p.contains(['\n', '\r', '%']))
        .ok_or_else(|| invalid("Unsupported authentication export path"))?;
    install_file(&mut entries,Path::new("/etc/systemd/system/desktop-foundation-auth-assets.path"),format!("[Unit]\nDescription=Watch DF authentication presentation exports\n[Path]\nPathChanged={watch}\nUnit=desktop-foundation-auth-assets.service\n[Install]\nWantedBy=multi-user.target\n").as_bytes(),0o644)?;
    install_file(&mut entries,Path::new("/etc/systemd/system/desktop-foundation-auth-assets.service"),format!("[Unit]\nDescription=Publish DF authentication presentation assets\n[Service]\nType=oneshot\nExecStart={HELPER} publish\nUMask=0077\nNoNewPrivileges=yes\nProtectHome=read-only\nPrivateTmp=yes\nNice=10\n").as_bytes(),0o644)?;
    install_file(
        &mut entries,
        Path::new(CONFIG),
        &fs::read(root.join("session/authentication/greeter/config.toml"))?,
        0o644,
    )?;
    install_file(&mut entries, Path::new(SERVICE), SERVICE_CONTENT, 0o644)?;
    crate::process::checked(
        &["systemctl".into(), "daemon-reload".into()],
        None,
        Duration::from_secs(5),
        true,
    )?;
    crate::process::checked(
        &[
            "systemctl".into(),
            "enable".into(),
            "--now".into(),
            "desktop-foundation-auth-assets.path".into(),
        ],
        None,
        Duration::from_secs(5),
        true,
    )?;
    println!(
        "Authentication presentation installed; current display manager and session were not restarted"
    );
    Ok(())
}
pub(super) fn publish() -> Result<()> {
    require_root()?;
    directory(Path::new(DIRECTORY))?;
    let _lock = state::lock(&Path::new(DIRECTORY).join("lock"), Duration::from_secs(5))?;
    let account: Account = serde_json::from_slice(&read_owned(
        &Path::new(DIRECTORY).join("account.json"),
        0,
        65536,
    )?)?;
    if !(1000..65534).contains(&account.uid) || !account.home.is_absolute() {
        return Err(invalid("Invalid registered authentication account"));
    }
    let mut entries = load_journal()?;
    publish_for(&account, &mut entries)
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Activation {
    previous: Option<PathBuf>,
}
const GREETD_UNIT: &str = "/usr/lib/systemd/system/greetd.service";
fn selector() -> Result<Option<PathBuf>> {
    protected(Path::new(SELECTOR).parent().unwrap())?;
    match fs::symlink_metadata(SELECTOR) {
        Ok(m) if m.file_type().is_symlink() && m.uid() == 0 => Ok(Some(fs::read_link(SELECTOR)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        _ => Err(invalid(
            "Display manager selector is not a root-owned symlink; preserved",
        )),
    }
}
fn select(target: Option<&Path>) -> Result<()> {
    if let Some(target) = target {
        let temporary = Path::new(SELECTOR).with_extension("desktop-foundation-pending");
        if fs::symlink_metadata(&temporary).is_ok() {
            fs::remove_file(&temporary)?;
        }
        std::os::unix::fs::symlink(target, &temporary)?;
        fs::rename(temporary, SELECTOR)?;
    } else if fs::symlink_metadata(SELECTOR).is_ok() {
        fs::remove_file(SELECTOR)?;
    }
    crate::process::checked(
        &["systemctl".into(), "daemon-reload".into()],
        None,
        Duration::from_secs(5),
        true,
    )?;
    Ok(())
}
pub(super) fn activate() -> Result<()> {
    require_root()?;
    directory(Path::new(DIRECTORY))?;
    let _lock = state::lock(&Path::new(DIRECTORY).join("lock"), Duration::from_secs(5))?;
    for binary in [
        "/usr/bin/greetd",
        "/usr/bin/agreety",
        "/usr/bin/niri",
        "/usr/bin/niri-session",
        "/usr/bin/quickshell",
        HELPER,
    ] {
        protected(Path::new(binary))?;
        if !Path::new(binary).is_file() {
            return Err(invalid(
                "Authentication dependency missing; login selection unchanged",
            ));
        }
    }
    for file in [
        CONFIG,
        SERVICE,
        "/usr/share/desktop-foundation/authentication/greet.qml",
        "/usr/share/desktop-foundation/authentication/settings.json",
        "/usr/share/desktop-foundation/authentication/accounts.json",
        "/usr/share/desktop-foundation/authentication/qml/Foundation/Auth/libfoundationauthplugin.so",
    ] {
        protected(Path::new(file))?;
        if !Path::new(file).is_file() {
            return Err(invalid(
                "Authentication assets incomplete; login selection unchanged",
            ));
        }
    }
    crate::process::checked(
        &["getent".into(), "passwd".into(), "greeter".into()],
        None,
        Duration::from_secs(3),
        true,
    )?;
    let current = selector()?;
    let record = Path::new(DIRECTORY).join("activation.json");
    if !record.exists() {
        write(
            &record,
            &serde_json::to_vec(&Activation {
                previous: current.clone(),
            })?,
            0o600,
        )?;
    } else {
        let original: Activation = serde_json::from_slice(&read_owned(&record, 0, 65536)?)?;
        if current != original.previous && current.as_deref() != Some(Path::new(GREETD_UNIT)) {
            return Err(invalid("Display manager changed outside DF; preserved"));
        }
    }
    select(Some(Path::new(GREETD_UNIT)))?;
    println!(
        "DF greetd selected for the next login boot; the active display manager and session were not restarted"
    );
    Ok(())
}
fn restore_activation() -> Result<()> {
    let record = Path::new(DIRECTORY).join("activation.json");
    if !record.exists() {
        return Ok(());
    }
    let original: Activation = serde_json::from_slice(&read_owned(&record, 0, 65536)?)?;
    let current = selector()?;
    if current.as_deref() == Some(Path::new(GREETD_UNIT)) {
        if let Some(target) = &original.previous
            && target.to_string_lossy().contains('\n')
        {
            return Err(invalid("Invalid saved login selector"));
        }
        select(original.previous.as_deref())?;
    } else if current != original.previous {
        return Err(invalid("Display manager changed outside DF; preserved"));
    }
    fs::remove_file(record)?;
    Ok(())
}
pub(super) fn restore() -> Result<()> {
    require_root()?;
    crate::process::checked(
        &[
            "systemctl".into(),
            "disable".into(),
            "--now".into(),
            "desktop-foundation-auth-assets.path".into(),
        ],
        None,
        Duration::from_secs(5),
        true,
    )?;
    crate::process::checked(
        &[
            "systemctl".into(),
            "stop".into(),
            "desktop-foundation-auth-assets.service".into(),
        ],
        None,
        Duration::from_secs(5),
        true,
    )?;
    let _lock = state::lock(&Path::new(DIRECTORY).join("lock"), Duration::from_secs(5))?;
    restore_activation()?;
    let mut entries = load_journal()?;
    for name in entries.keys() {
        if !owned_target(name) {
            return Err(invalid("Unexpected authentication journal target"));
        }
        protected(Path::new(name))?;
        let e = &entries[name];
        if Path::new(name).exists() && {
            let current = digest(&read_owned(Path::new(name), 0, MAX_MEDIA)?);
            current != e.managed
                && Some(&current) != e.pending.as_ref()
                && Some(&current) != e.original.as_ref()
        } {
            return Err(invalid("Authentication asset changed outside DF; retained"));
        }
        if let Some(p) = &e.backup
            && (p.parent() != Some(Path::new(DIRECTORY))
                || Some(digest(&read_owned(p, 0, MAX_MEDIA)?)) != e.original)
        {
            return Err(invalid("Authentication backup changed"));
        }
    }
    crate::process::checked(
        &[
            "systemctl".into(),
            "disable".into(),
            "--now".into(),
            "desktop-foundation-auth-assets.path".into(),
        ],
        None,
        Duration::from_secs(5),
        true,
    )?;
    let names: Vec<_> = entries.keys().cloned().collect();
    for name in names {
        let e = &entries[&name];
        if let Some(p) = &e.backup {
            write(Path::new(&name), &read_owned(p, 0, MAX_MEDIA)?, e.mode)?;
        } else if Path::new(&name).exists() {
            fs::remove_file(&name)?;
        }
        entries.remove(&name);
        write(&journal(), &serde_json::to_vec_pretty(&entries)?, 0o600)?;
    }
    crate::process::checked(
        &["systemctl".into(), "daemon-reload".into()],
        None,
        Duration::from_secs(5),
        true,
    )?;
    println!("Authentication presentation restored without restarting the current session");
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn publication_rejects_symlinks_wrong_owner_and_oversize() {
        let p = std::env::temp_dir().join(format!("df-auth-data-{}", std::process::id()));
        fs::create_dir(&p).unwrap();
        fs::write(p.join("file"), b"data").unwrap();
        std::os::unix::fs::symlink(p.join("file"), p.join("link")).unwrap();
        let uid = unsafe { libc::geteuid() };
        assert!(read_owned(&p.join("file"), uid, 4).is_ok());
        assert!(read_owned(&p.join("file"), uid, 3).is_err());
        assert!(read_owned(&p.join("file"), uid + 1, 4).is_err());
        assert!(read_owned(&p.join("link"), uid, 4).is_err());
        fs::remove_dir_all(p).unwrap();
    }
}
