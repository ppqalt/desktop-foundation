//! Atomic immutable theme revisions, explicit finite reloads and retained rollback.
use crate::{
    Result, backdrop, browser_policy, cache, invalid, monitor, preferences, process, shell,
    spotify_theme, state, theme, theme_render as render,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File},
    os::unix::fs::{MetadataExt, symlink},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
static SEQUENCE: AtomicU64 = AtomicU64::new(0);
const RELOAD: Duration = Duration::from_secs(15);
#[derive(Deserialize, Serialize)]
pub struct Wallpaper {
    pub image: PathBuf,
    #[serde(default = "default_mode")]
    pub mode: String,
}
fn default_mode() -> String {
    "fill".into()
}
pub fn directory() -> Result<PathBuf> {
    Ok(state::xdg("XDG_STATE_HOME", ".local/state")?.join("desktop-foundation/theme"))
}
fn nonce() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    let suffix = Sha256::digest(
        format!(
            "{}:{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        )
        .as_bytes(),
    );
    format!("{nanos}-{}", &format!("{suffix:x}")[..8])
}
pub fn current(home: &Path) -> Result<Option<PathBuf>> {
    match fs::read_link(home.join("current")) {
        Ok(path) => {
            let path = if path.is_absolute() {
                path
            } else {
                home.join(path)
            };
            Ok(Some(path.canonicalize()?))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn expand(path: &Path) -> Result<PathBuf> {
    if path == Path::new("~") {
        return state::home();
    }
    if let Ok(rest) = path.strip_prefix("~/") {
        return Ok(state::home()?.join(rest));
    }
    Ok(path.into())
}
pub fn config(root: &Path, home: &Path) -> Result<Wallpaper> {
    let active = home.join("current/wallpaper.toml");
    let runtime = active.is_file();
    let path = if runtime {
        active
    } else {
        root.join("compositor/niri/wallpaper.toml")
    };
    let mut config: Wallpaper =
        toml::from_str(&fs::read_to_string(path)?).map_err(|e| invalid(e.to_string()))?;
    if !["fill", "fit", "center", "tile", "none"].contains(&config.mode.as_str()) {
        return Err(invalid("Invalid wallpaper mode"));
    }
    config.image = expand(&config.image)?;
    if !config.image.is_file() && !runtime {
        config.image = root.join("wallpapers").join(
            config
                .image
                .file_name()
                .ok_or_else(|| invalid("Missing wallpaper filename"))?,
        );
    }
    Ok(config)
}
fn profile(home: &Path) -> Result<String> {
    let path = home.join("profile.json");
    if path.is_file() {
        Ok(render::read(&path)?["profile"]
            .as_str()
            .ok_or_else(|| invalid("Missing theme profile"))?
            .into())
    } else {
        Ok("default".into())
    }
}
fn check_owner(root: &Path, target: &Path) -> Result<()> {
    if render::read(&target.join("metadata.json"))?["root"] != root.to_string_lossy().as_ref() {
        return Err(invalid("Another checkout owns runtime theme state"));
    }
    Ok(())
}
fn link(home: &Path, name: &str, target: &Path) -> Result<()> {
    if !["current", "previous"].contains(&name) {
        return Err(invalid("Invalid theme link"));
    }
    let temporary = home.join(format!(".{name}-{}", nonce()));
    symlink(target, &temporary)?;
    if let Err(error) = fs::rename(&temporary, home.join(name)) {
        let _ = fs::remove_file(&temporary);
        return Err(error.into());
    }
    File::open(home)?.sync_all()?;
    Ok(())
}
fn sync_tree(path: &Path) -> Result<()> {
    for entry in fs::read_dir(path)? {
        let path = entry?.path();
        if path.is_dir() {
            sync_tree(&path)?;
        } else {
            File::open(path)?.sync_all()?;
        }
    }
    File::open(path)?.sync_all()?;
    Ok(())
}
fn copy_wallpaper_for_stage(source: &Path, destination: &Path) -> Result<()> {
    if let Some(helper) = crate::media::blood_wallpaper_helper()
        && let (Some(helper), Some(source), Some(destination)) =
            (helper.to_str(), source.to_str(), destination.to_str())
        && process::checked_capture(
            &[
                helper.into(),
                "stage-copy".into(),
                source.into(),
                destination.into(),
            ],
            Duration::from_secs(22),
            4096,
        )
        .is_ok()
    {
        return Ok(());
    }
    fs::copy(source, destination)?;
    Ok(())
}

pub fn stage(
    root: &Path,
    home: &Path,
    p: &Value,
    image: &Path,
    mode: &str,
    reset: bool,
    selected: &str,
) -> Result<PathBuf> {
    if !["fill", "fit", "center", "tile", "none"].contains(&mode) {
        return Err(invalid("Invalid wallpaper scaling mode"));
    }
    let image = expand(image)?.canonicalize()?;
    let revisions = home.join("revisions");
    state::private_directory(&revisions)?;
    let target = revisions.join(nonce());
    fs::create_dir(&target)?;
    let result = (|| {
        let extension = image
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("image")
            .to_ascii_lowercase();
        if !extension.bytes().all(|c| c.is_ascii_alphanumeric()) {
            return Err(invalid("Invalid wallpaper extension"));
        }
        let copied = target.join(format!("wallpaper.{extension}"));
        copy_wallpaper_for_stage(&image, &copied)?;
        let digest = backdrop::hash(&copied)?;
        if backdrop::hash(&image)? != digest {
            return Err(invalid("Wallpaper changed during staging"));
        }
        // Prepare the opening frame while staging so login can map it without
        // waiting for the video decoder. Older revisions remain usable.
        if mode != "none" && crate::media::is_video(&copied) {
            fs::write(
                target.join("wallpaper-first-frame.png"),
                crate::media::first_frame_png(&copied)?,
            )?;
        }
        let overview = backdrop::prepare(&copied, if mode == "none" { "fill" } else { mode })?;
        fs::copy(overview, target.join("overview.png"))?;
        render::render(root, &target, p, selected, reset)?;
        render::write(
            &target.join("wallpaper.toml"),
            &format!(
                "image = {}\nmode = {}\n",
                serde_json::to_string(&copied)?,
                serde_json::to_string(mode)?
            ),
        )?;
        render::write_json(
            &target.join("backdrop.json"),
            &json!({"image":state::file_uri(&target.join("overview.png"))?,"mode":mode}),
        )?;
        let mut original_input = image.clone();
        if image.starts_with(&revisions) {
            let mut candidates = vec![];
            if let Some(previous) = current(home)?
                && let Some(input) =
                    render::read(&previous.join("metadata.json"))?["input"].as_str()
            {
                candidates.push(PathBuf::from(input));
            }
            if let Some(source) = p["source"].as_str() {
                let source = PathBuf::from(source);
                candidates.push(if source.is_absolute() {
                    source
                } else {
                    root.join(source)
                });
            }
            for candidate in candidates {
                if let Ok(candidate) = candidate.canonicalize()
                    && !candidate.starts_with(&revisions)
                    && backdrop::hash(&candidate).is_ok_and(|hash| hash == digest)
                {
                    original_input = candidate;
                    break;
                }
            }
        }
        render::write_json(
            &target.join("metadata.json"),
            &json!({"root":root,"input":original_input,"wallpaperHash":digest,"profile":selected,"reset":reset,"renderer":render::VERSION}),
        )?;
        process::checked(
            &[
                "niri".into(),
                "validate".into(),
                "-c".into(),
                target.join("niri.kdl").to_string_lossy().into_owned(),
            ],
            None,
            RELOAD,
            true,
        )?;
        process::checked(
            &[
                "fish".into(),
                "--no-config".into(),
                "-n".into(),
                target
                    .join("terminal/fish/theme.fish")
                    .to_string_lossy()
                    .into_owned(),
            ],
            None,
            RELOAD,
            true,
        )?;
        sync_tree(&target)?;
        Ok(())
    })();
    if let Err(error) = result {
        let _ = fs::remove_dir_all(&target);
        return Err(error);
    }
    Ok(target)
}
fn command(args: &[&str]) -> Result<()> {
    process::checked(
        &args.iter().map(|s| (*s).into()).collect::<Vec<_>>(),
        None,
        RELOAD,
        true,
    )?;
    Ok(())
}
const PRIMARY: &str = "desktop-foundation-wallpaper.service";
const ALT: &str = "desktop-foundation-wallpaper-alt.service";

fn wallpaper_layers() -> Result<Layers> {
    if let Some(helper) = crate::media::blood_wallpaper_helper()
        && let Some(helper) = helper.to_str()
        && let Ok(result) = process::checked_capture(
            &[helper.into(), "layers".into()],
            Duration::from_secs(3),
            262144,
        )
        && let Ok(layers) = serde_json::from_slice(&result.stdout)
    {
        return Ok(layers);
    }
    query_wallpaper_layers(Duration::from_secs(2))
}

pub(crate) fn query_wallpaper_layers(timeout: Duration) -> Result<Layers> {
    let output = process::checked(
        &["niri".into(), "msg".into(), "-j".into(), "layers".into()],
        None,
        timeout,
        true,
    )?;
    let layers: Vec<Value> = serde_json::from_slice(&output.stdout)?;
    let mut counts = std::collections::BTreeMap::new();
    for layer in layers {
        if layer["layer"] == "Background"
            && matches!(layer["namespace"].as_str(), Some("wallpaper" | "mpvpaper"))
        {
            let name = layer["output"]
                .as_str()
                .ok_or_else(|| invalid("Missing wallpaper output"))?;
            *counts.entry(name.to_owned()).or_default() += 1;
        }
    }
    Ok(counts)
}

fn running(unit: &str) -> Result<bool> {
    let out = process::checked(
        &[
            "systemctl".into(),
            "--user".into(),
            "show".into(),
            "-p".into(),
            "ActiveState".into(),
            "--value".into(),
            unit.into(),
        ],
        None,
        Duration::from_secs(2),
        true,
    )?;
    match out.stdout.trim_ascii() {
        b"active" => Ok(true),
        b"inactive" | b"failed" => Ok(false),
        _ => Err(invalid("Wallpaper service is still changing state")),
    }
}

pub(crate) type Layers = std::collections::BTreeMap<String, usize>;

fn covered(before: &Layers, now: &Layers) -> bool {
    !now.is_empty()
        && before
            .iter()
            .all(|(output, n)| now.get(output).is_some_and(|count| count > n))
}

pub(crate) fn wait_for_cover(before: &Layers, video_socket: Option<&Path>) -> Result<Layers> {
    if let Some(helper) = crate::media::blood_wallpaper_helper()
        && let Some(socket) = video_socket.map_or(Some(""), Path::to_str)
        && let Some(helper) = helper.to_str()
        && let Ok(result) = process::checked_capture(
            &[
                helper.into(),
                "wait-layers".into(),
                serde_json::to_string(before)?,
                socket.into(),
            ],
            Duration::from_secs(13),
            262144,
        )
        && let Ok(layers) = serde_json::from_slice::<Option<Layers>>(&result.stdout)
    {
        return layers
            .filter(|layers| covered(before, layers))
            .ok_or_else(|| invalid("Replacement wallpaper did not become ready on every output"));
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut mapped_at = None;
    let mut previous_position = None;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(70));
        let now = query_wallpaper_layers(Duration::from_secs(2))?;
        if !covered(before, &now) {
            mapped_at = None;
            previous_position = None;
            continue;
        }
        let mapped = mapped_at.get_or_insert_with(Instant::now);
        let moving = match video_socket {
            None => true,
            Some(socket) => match video_position(socket) {
                Some(position) => previous_position
                    .replace(position)
                    .is_some_and(|previous| (position - previous).abs() >= 0.001),
                None => {
                    previous_position = None;
                    false
                }
            },
        };
        // Let the native animation run while checking playback progress.
        if moving && mapped.elapsed() >= Duration::from_millis(950) {
            return Ok(now);
        }
    }
    Err(invalid(
        "Replacement wallpaper did not become ready on every output",
    ))
}

fn video_position(path: &Path) -> Option<f64> {
    use std::io::{BufRead, BufReader, Read, Write};
    let mut ipc = std::os::unix::net::UnixStream::connect(path).ok()?;
    let timeout = Some(Duration::from_millis(150));
    ipc.set_read_timeout(timeout).ok()?;
    ipc.set_write_timeout(timeout).ok()?;
    ipc.write_all(b"{\"command\":[\"get_property\",\"time-pos\"],\"request_id\":1}\n")
        .ok()?;
    let mut input = BufReader::new(ipc).take(4096);
    let mut line = Vec::new();
    while input.read_until(b'\n', &mut line).ok()? > 0 {
        let reply: Value = serde_json::from_slice(&line).ok()?;
        if reply["request_id"] == 1 {
            return reply["data"]
                .as_f64()
                .filter(|position| position.is_finite());
        }
        line.clear();
    }
    None
}

// mpvpaper can map a transparent surface well before decoding its first frame.
struct Cover(std::process::Child);
impl Drop for Cover {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn video_cover(config: &Wallpaper, dir: &Path, before: &Layers) -> Result<(Cover, Layers)> {
    state::private_directory(dir)?;
    let path = dir.join(format!("cover-{}.png", std::process::id()));
    let prepared = config.image.with_file_name("wallpaper-first-frame.png");
    let staged = prepared.is_file();
    if !staged {
        use std::io::Write;
        let frame = crate::media::first_frame_png(&config.image)?;
        let mut file = File::create_new(&path)?;
        if let Err(error) = file.write_all(&frame) {
            let _ = fs::remove_file(&path);
            return Err(error.into());
        }
    }
    let result = (|| {
        let cover = Cover(
            std::process::Command::new("swaybg")
                .arg("-i")
                .arg(if staged { &prepared } else { &path })
                .args(["-m", &config.mode])
                .spawn()?,
        );
        Ok((cover, wait_for_cover(before, None)?))
    })();
    if !staged {
        let _ = fs::remove_file(path);
    }
    result
}

#[derive(serde::Deserialize)]
struct WallpaperSwitchPlan {
    alternate: bool,
    video_cover: bool,
}

fn blood_switch_plan(primary: bool, path: &Path, player: bool) -> Option<WallpaperSwitchPlan> {
    let helper = crate::media::blood_wallpaper_helper()?;
    let output = process::checked_capture(
        &[
            helper.to_str()?.into(),
            "switch".into(),
            if primary { "primary" } else { "other" }.into(),
            path.to_str()?.into(),
            if player { "mpvpaper" } else { "still" }.into(),
        ],
        Duration::from_secs(1),
        1024,
    )
    .ok()?;
    let plan: WallpaperSwitchPlan = serde_json::from_slice(&output.stdout).ok()?;
    // The replacement cannot target the outgoing service.
    (plan.alternate == primary && (!plan.video_cover || player)).then_some(plan)
}

// The normal login unit and a session-scoped alternate take turns. A mapped
// layer has committed a buffer. Keep the opaque outgoing layer underneath
// through the entire native map animation, including on slower outputs.
fn switch_wallpaper(root: &Path, home: &Path) -> Result<()> {
    let primary = running(PRIMARY)?;
    let alt = running(ALT)?;
    let selected = config(root, home)?;
    if selected.mode == "none" {
        if primary {
            command(&["systemctl", "--user", "stop", PRIMARY])?;
        }
        if alt {
            command(&["systemctl", "--user", "stop", ALT])?;
        }
        return Ok(());
    }
    if primary && alt {
        return Err(invalid("Two wallpaper services already active"));
    }
    let before = wallpaper_layers()?;
    let player = crate::apps::executable("mpvpaper");
    let plan = blood_switch_plan(primary, &selected.image, player).unwrap_or_else(|| {
        WallpaperSwitchPlan {
            alternate: primary,
            video_cover: player && crate::media::is_video(&selected.image),
        }
    });
    let (old, new) = if plan.alternate {
        (PRIMARY, ALT)
    } else {
        (ALT, PRIMARY)
    };
    let runtime = state::xdg("XDG_RUNTIME_DIR", ".runtime")?.join("desktop-foundation-wallpaper");
    let (_cover, before, socket) = if plan.video_cover {
        let (cover, mapped) = video_cover(&selected, &runtime, &before)?;
        (
            Some(cover),
            mapped,
            Some(runtime.join(if new == ALT {
                "mpv-alt.sock"
            } else {
                "mpv.sock"
            })),
        )
    } else {
        (None, before, None)
    };
    let result = (|| -> Result<()> {
        if new == ALT {
            command(&[
                "systemd-run",
                "--user",
                "--collect",
                "--unit",
                ALT,
                "--property=PartOf=niri.service graphical-session.target",
                "--property=After=niri.service",
                "--property=Restart=on-failure",
                "--property=UMask=0077",
                "--setenv=DF_WALLPAPER_ALT=1",
                root.join("scripts/niri-wallpaper-start")
                    .to_str()
                    .ok_or_else(|| invalid("Invalid wallpaper launcher path"))?,
            ])?;
        } else {
            command(&["systemctl", "--user", "reset-failed", PRIMARY])?;
            command(&["systemctl", "--user", "start", PRIMARY])?;
        }
        wait_for_cover(&before, socket.as_deref())?;
        if !running(new)? {
            return Err(invalid("Wallpaper renderer exited during fade"));
        }
        if primary || alt {
            command(&["systemctl", "--user", "stop", old])?;
        }
        Ok(())
    })();
    if result.is_err()
        && let Err(error) = command(&["systemctl", "--user", "stop", new])
    {
        eprintln!("Could not stop the failed wallpaper replacement {new}: {error}");
    }
    result
}

fn refresh_browser_theme(root: &Path, palette: &Value) -> Result<Value> {
    if !crate::ui_preferences::oled(root)? {
        return browser_policy::refresh(root, render::role(palette, "elevated")?);
    }
    let status = browser_policy::status()?;
    if status["color"].is_string()
        && let Err(error) = browser_policy::remove(root)
    {
        eprintln!("OLED Black needs the managed Brave theme color cleared: {error}");
    }
    Ok(status)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Activation {
    FilesOnly,
    Live,
    Installation,
}

fn installation_session_inactive(
    root: &Path,
    mut query: impl FnMut(&[String]) -> Result<String>,
) -> Result<bool> {
    let states = query(&[
        "systemctl".into(),
        "--user".into(),
        "show".into(),
        "--property=ActiveState".into(),
        "--value".into(),
        "desktop-foundation-session.target".into(),
        "desktop-foundation-shell.service".into(),
    ])?;
    if !states.split_whitespace().eq(["inactive", "inactive"]) {
        return Ok(false);
    }
    let instances = query(&[
        "quickshell".into(),
        "list".into(),
        "--json".into(),
        "--path".into(),
        root.join("shell").to_string_lossy().into_owned(),
    ])?;
    Ok(crate::doctor::shell_instance_count(&instances)? == 0)
}

fn graphical_reload_deferred(root: &Path, activation: Activation) -> Result<bool> {
    if activation != Activation::Installation {
        return Ok(false);
    }
    installation_session_inactive(root, |args| {
        let output = process::checked(args, None, Duration::from_secs(3), true)?;
        String::from_utf8(output.stdout).map_err(|error| invalid(error.to_string()))
    })
}

fn reload(root: &Path, home: &Path, wallpaper: bool, activation: Activation) -> Result<()> {
    let p = render::read(&home.join("current/semantic.json"))?;
    let policy = refresh_browser_theme(root, &p)?;
    if env::var_os("NIRI_SOCKET").is_some_and(|v| !v.is_empty()) {
        if graphical_reload_deferred(root, activation)? {
            println!("The Foundation session will load the installed theme at the next login.");
        } else {
            command(&["niri", "msg", "action", "load-config-file"])?;
            if wallpaper {
                switch_wallpaper(root, home)?;
            }
            if !crate::widget_performance::suspended() {
                shell::call(root, &["reloadTheme".into()])?;
            }
            monitor::refresh(root)?;
        }
    }
    if crate::apps::executable("makoctl")
        && let Err(e) = command(&["makoctl", "reload"])
    {
        eprintln!("Notification colors apply at next start: {e}");
    }
    // Only signal this user's Kitty processes, as in the prior implementation.
    for proc in fs::read_dir("/proc")? {
        let proc = proc?;
        let name = proc.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|s| s.parse::<i32>().ok())
            .filter(|p| *p > 0)
        else {
            continue;
        };
        if proc
            .metadata()
            .is_ok_and(|m| m.uid() == unsafe { libc::getuid() })
            && fs::read_to_string(proc.path().join("comm")).is_ok_and(|s| s.trim() == "kitty")
        {
            unsafe {
                libc::kill(pid, libc::SIGUSR1);
            }
        }
    }
    preferences::gtk_refresh(&preferences::directory()?)?;
    spotify_theme::run(root, "refresh")?;
    if !crate::ui_preferences::oled(root)?
        && policy["enabled"] != true
        && home.join("brave-devtools.json").is_file()
    {
        process::checked(
            &[root
                .join("scripts/brave-theme-reload")
                .to_string_lossy()
                .into_owned()],
            None,
            Duration::from_secs(30),
            true,
        )?;
    }
    Ok(())
}
/// Publication is factored from reload so failure/recovery can be verified
/// without contacting any real compositor, browser or service.
pub fn publish_with(
    root: &Path,
    home: &Path,
    target: &Path,
    mut refresh: impl FnMut() -> Result<()>,
) -> Result<()> {
    check_owner(root, target)?;
    let old = current(home)?;
    if let Some(old) = &old {
        check_owner(root, old)?;
    }
    let manifest = fs::read_to_string(target.join("brave/manifest.json"))?;
    let stable = home.join("brave/manifest.json");
    state::private_directory(stable.parent().expect("manifest parent"))?;
    link(home, "current", target)?;
    if let Err(error) = render::write(&stable, &manifest).and_then(|()| refresh()) {
        if let Some(old) = &old {
            link(home, "current", old)?;
            render::write(
                &stable,
                &fs::read_to_string(old.join("brave/manifest.json"))?,
            )?;
            if let Err(error) = refresh() {
                eprintln!("Rollback published; reload needs attention: {error}");
            }
        } else {
            fs::remove_file(home.join("current"))?;
            if stable.exists() {
                fs::remove_file(&stable)?;
            }
        }
        return Err(error);
    }
    if let Some(old) = old {
        link(home, "previous", &old)?;
    }
    Ok(())
}
fn publish(
    root: &Path,
    home: &Path,
    target: &Path,
    wallpaper: bool,
    activation: Activation,
) -> Result<()> {
    check_owner(root, target)?;
    if let Some(active) = current(home)? {
        check_owner(root, &active)?;
    }
    let palette = render::read(&target.join("semantic.json"))?;
    crate::qt_theme::with_assets(&crate::deploy::Paths::environment()?, &palette, || {
        publish_with(root, home, target, || {
            if activation != Activation::FilesOnly {
                reload(root, home, wallpaper, activation)
            } else {
                Ok(())
            }
        })
    })
}
fn retention(root: &Path) {
    if let Err(error) =
        cache::CachePaths::from_environment().and_then(|paths| cache::prune(root, &paths))
    {
        eprintln!("Theme cache maintenance deferred: {error}");
    }
}
fn configure(root: &Path, selected: &str, activation: Activation) -> Result<()> {
    // Reject bad shell settings before staging or publishing any theme files.
    crate::config_layers::desktop(root)?;
    let home = directory()?;
    state::private_directory(home.parent().expect("theme parent"))?;
    {
        let _lock = state::lock(
            &home.parent().expect("theme parent").join("theme.lock"),
            Duration::from_secs(120),
        )?;
        state::private_directory(&home)?;
        let mut c = config(root, &home)?;
        if activation == Activation::FilesOnly
            && !home.join("current/wallpaper.toml").exists()
            && c.mode != "none"
            && c.image.starts_with(root.join("wallpapers"))
        {
            c.image = crate::wallpapers::install_default(&c.image)?;
        }
        let old = current(&home)?;
        let (p, reset) = if let Some(old) = old {
            check_owner(root, &old)?;
            (
                render::read(&old.join("semantic.json"))?,
                render::read(&old.join("metadata.json"))?["reset"] == true,
            )
        } else {
            (render::read(&root.join("theme/generated.json"))?, false)
        };
        let target = stage(root, &home, &p, &c.image, &c.mode, reset, selected)?;
        publish(root, &home, &target, false, activation)?;
        render::write_json(&home.join("profile.json"), &json!({"profile":selected}))?;
    }
    retention(root);
    Ok(())
}
pub fn ensure(root: &Path, selected: &str) -> Result<()> {
    configure(root, selected, Activation::FilesOnly)
}
/// Re-render settings using the active wallpaper/palette, without regenerating colors.
pub fn reconfigure(root: &Path) -> Result<()> {
    configure(root, &profile(&directory()?)?, Activation::Live)
}
fn equal_palette(a: &Value, b: &Value) -> bool {
    let mut a = a.clone();
    let mut b = b.clone();
    if let Some(a) = a.as_object_mut() {
        a.remove("source");
    }
    if let Some(b) = b.as_object_mut() {
        b.remove("source");
    }
    a == b
}
pub fn run(root: &Path, args: &[String]) -> Result<()> {
    let Some(action) = args.first().map(String::as_str) else {
        return Err(invalid(
            "Expected generate|apply|reset|wallpaper|wallpaper-only|wallpaper-clear|rollback|promote|ensure",
        ));
    };
    if action == "ensure" {
        if args.len() > 2 {
            return Err(invalid("Expected ensure [PROFILE]"));
        }
        return ensure(root, args.get(1).map(String::as_str).unwrap_or("default"));
    }
    if ![
        "generate",
        "apply",
        "reset",
        "wallpaper",
        "wallpaper-clear",
        "wallpaper-only",
        "rollback",
        "promote",
    ]
    .contains(&action)
    {
        return Err(invalid("Unknown theme action"));
    }
    let mut image = None;
    let mut mode = None;
    let (activation, mut index) = if args == ["apply", "--installation"] {
        (Activation::Installation, args.len())
    } else {
        (Activation::Live, 1)
    };
    while index < args.len() {
        if args[index] == "--mode" {
            index += 1;
            let value = args
                .get(index)
                .ok_or_else(|| invalid("Missing wallpaper mode"))?;
            if mode.is_some()
                || !["fill", "fit", "center", "tile", "none"].contains(&value.as_str())
            {
                return Err(invalid("Invalid wallpaper mode"));
            }
            mode = Some(value.clone());
        } else if args[index].starts_with('-') || image.is_some() {
            return Err(invalid("Unexpected theme argument"));
        } else {
            image = Some(PathBuf::from(&args[index]));
        }
        index += 1;
    }
    if matches!(action, "wallpaper" | "wallpaper-only") && image.is_none() {
        return Err(invalid("wallpaper-set requires an image path"));
    }
    if ["wallpaper-clear", "rollback", "promote"].contains(&action)
        && (image.is_some() || mode.is_some())
    {
        return Err(invalid("Unexpected theme argument"));
    }
    let started = Instant::now();
    let home = directory()?;
    state::private_directory(home.parent().expect("theme parent"))?;
    let mut cached = false;
    {
        let _lock = state::lock(
            &home.parent().expect("theme parent").join("theme.lock"),
            Duration::from_secs(120),
        )?;
        state::private_directory(&home)?;
        if action == "rollback" {
            let target = home
                .join("previous")
                .canonicalize()
                .map_err(|_| invalid("No previous runtime theme exists"))?;
            return publish(root, &home, &target, true, Activation::Live);
        }
        if action == "promote" {
            let target = current(&home)?.ok_or_else(|| invalid("No runtime palette"))?;
            let mut p = render::read(&target.join("semantic.json"))?;
            p["source"] = json!("promoted-runtime-palette");
            return render::write_json(&root.join("theme/generated.json"), &p);
        }
        let c = config(root, &home)?;
        if matches!(action, "wallpaper-clear" | "wallpaper-only") {
            if action == "wallpaper-clear" && c.mode == "none" {
                return Ok(());
            }
            let old = current(&home)?.ok_or_else(|| invalid("No runtime wallpaper"))?;
            check_owner(root, &old)?;
            let palette = render::read(&old.join("semantic.json"))?;
            let reset = render::read(&old.join("metadata.json"))?["reset"] == true;
            let (image, scaling) = match image {
                Some(path) => (
                    path,
                    mode.as_deref()
                        .unwrap_or(if c.mode == "none" { "fill" } else { &c.mode }),
                ),
                None => (root.join("wallpapers/neutral.png"), "none"),
            };
            let target = stage(
                root,
                &home,
                &palette,
                &image,
                scaling,
                reset,
                &profile(&home)?,
            )?;
            publish_with(root, &home, &target, || {
                if env::var_os("NIRI_SOCKET").is_some_and(|value| !value.is_empty()) {
                    command(&["niri", "msg", "action", "load-config-file"])?;
                    switch_wallpaper(root, &home)?;
                    if !crate::widget_performance::suspended() {
                        shell::call(root, &["reloadTheme".into()])?;
                    }
                }
                Ok(())
            })?;
            drop(_lock);
            retention(root);
            return Ok(());
        }
        let chosen = expand(image.as_deref().unwrap_or(&c.image))?.canonicalize()?;
        let p = if action == "reset" {
            render::read(&root.join("theme/fallback/semantic.json"))?
        } else {
            let generated = theme::generate(root, &chosen)?;
            cached = generated.cached;
            generated.palette
        };
        if action == "generate" {
            println!("{}", serde_json::to_string_pretty(&p)?);
            return Ok(());
        }
        let wallpaper = action == "wallpaper";
        // theme-apply IMAGE derives that image's colors while retaining the selected
        // wallpaper, matching the existing command's behavior.
        let selected_image = if wallpaper { chosen } else { c.image.clone() };
        let selected_mode = if wallpaper {
            mode.as_deref()
                .unwrap_or(if c.mode == "none" { "fill" } else { &c.mode })
        } else {
            &c.mode
        };
        let old = current(&home)?;
        let unchanged = if let Some(old) = &old {
            check_owner(root, old)?;
            equal_palette(&render::read(&old.join("semantic.json"))?, &p)
                && render::read(&old.join("metadata.json"))?["wallpaperHash"]
                    == backdrop::hash(&selected_image)?
                && selected_mode == c.mode
                && render::read(&old.join("metadata.json"))?["renderer"] == render::VERSION
                && fs::read_to_string(old.join("niri.kdl"))?
                    == render::niri(root, &profile(&home)?, Some(&p))?
                && crate::qt_theme::ready(&crate::deploy::Paths::environment()?, &p)
        } else {
            false
        };
        if unchanged {
            refresh_browser_theme(root, &p)?;
        } else {
            let target = stage(
                root,
                &home,
                &p,
                &selected_image,
                selected_mode,
                action == "reset",
                &profile(&home)?,
            )?;
            if wallpaper
                && render::read(&target.join("metadata.json"))?["wallpaperHash"]
                    != p["wallpaperHash"]
            {
                fs::remove_dir_all(&target)?;
                return Err(invalid("Wallpaper changed after palette generation"));
            }
            publish(root, &home, &target, wallpaper, activation)?;
        }
    }
    retention(root);
    eprintln!(
        "{action}: {:.3}s; palette cache hit={cached}",
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_position_reads_the_matching_newline_delimited_reply() {
        use std::io::{BufRead, BufReader, Write};
        let scratch = std::env::temp_dir().join(format!("df-mpv-test-{}", std::process::id()));
        std::fs::create_dir(&scratch).unwrap();
        let path = scratch.join("mpv.sock");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut client, _) = listener.accept().unwrap();
            let mut query = String::new();
            BufReader::new(&client).read_line(&mut query).unwrap();
            assert!(query.contains("time-pos"));
            client
                .write_all(b"{\"event\":\"file-loaded\"}\n{\"request_id\":1,")
                .unwrap();
            client.write_all(b"\"data\":0.25}\n").unwrap();
        });
        assert_eq!(video_position(&path), Some(0.25));
        server.join().unwrap();
        std::fs::remove_dir_all(scratch).unwrap();
    }

    #[test]
    fn replacement_must_cover_every_previous_output() {
        let old = Layers::from([("A".into(), 1), ("B".into(), 1)]);
        assert!(!covered(&old, &Layers::from([("A".into(), 3)])));
        assert!(!covered(
            &old,
            &Layers::from([("A".into(), 2), ("B".into(), 1)])
        ));
        assert!(covered(
            &old,
            &Layers::from([("A".into(), 2), ("B".into(), 2)])
        ));
        assert!(!covered(&Layers::new(), &Layers::new()));
    }

    #[test]
    fn only_a_provably_inactive_foundation_session_can_defer_install_reload() {
        let root = Path::new("/checkout");
        for (states, instances, deferred) in [
            ("inactive\n\ninactive\n", "[]", true),
            ("inactive\n\ninactive\n", r#"[{"pid":123}]"#, false),
            ("active\n\ninactive\n", "", false),
            ("inactive\n\nfailed\n", "", false),
            ("inactive\n\nactivating\n", "", false),
        ] {
            let mut calls = Vec::new();
            let result = installation_session_inactive(root, |args| {
                calls.push(args.to_vec());
                match args[0].as_str() {
                    "systemctl" => Ok(states.into()),
                    "quickshell" => Ok(instances.into()),
                    _ => panic!("unexpected call"),
                }
            });
            assert_eq!(result.unwrap(), deferred, "{states:?} {instances:?}");
            assert_eq!(
                calls.len(),
                if states.split_whitespace().eq(["inactive", "inactive"]) {
                    2
                } else {
                    1
                }
            );
            if let Some(list) = calls.get(1) {
                assert_eq!(
                    list,
                    &["quickshell", "list", "--json", "--path", "/checkout/shell"]
                );
            }
        }
        assert!(
            installation_session_inactive(root, |_| Err(invalid("user bus unavailable"))).is_err()
        );
    }
}
