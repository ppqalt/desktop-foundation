//! An on-demand, real Kitty layer-shell panel running btop. No hidden sampler.
use crate::{Result, apps, invalid, monitor_config, process, state};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{
            fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
            net::{UnixListener, UnixStream},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

// Invoke the same upstream panel entry inside Kitty, without loading the generic
// interactive kitten runner/TUI. Keep PID ownership and every panel argument.
// Import compatibility failure occurs before any panel is created; exec the
// public CLI in that case. Never retry a failure after panel_main is entered.
const PANEL_ENTRY: &str = r#"import os
import sys
try:
    from kittens.panel.main import main as panel_main
except ImportError:
    os.execv(sys.executable, [sys.executable, "+kitten", "panel", *sys.argv[1:]])
else:
    panel_main(["panel", *sys.argv[1:]])
"#;

const UNIT: &str = "desktop-foundation-monitor.service";
const FRAME: Duration = Duration::from_millis(8);
const RPC_TIMEOUT: Duration = Duration::from_millis(250);
static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn stop(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    width: u32,
    font_size: f32,
    animation_ms: u64,
    #[serde(default = "closing_animation_ms")]
    closing_animation_ms: u64,
    #[serde(default = "corner_radius")]
    corner_radius: u32,
    #[serde(default = "padding")]
    padding: u32,
    #[serde(default = "background_opacity")]
    background_opacity: f32,
    update_ms: u32,
}

fn closing_animation_ms() -> u64 {
    180
}

fn corner_radius() -> u32 {
    14
}

fn padding() -> u32 {
    12
}

fn background_opacity() -> f32 {
    0.75
}

struct Paths {
    directory: PathBuf,
    control: PathBuf,
    kitty: PathBuf,
}

impl Paths {
    fn new() -> Result<Self> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| invalid("The monitor requires XDG_RUNTIME_DIR"))?;
        let metadata = fs::symlink_metadata(&runtime)?;
        if !metadata.is_dir() || metadata.uid() != uid() || metadata.mode() & 0o077 != 0 {
            return Err(invalid(
                "The monitor requires a private, owned runtime directory",
            ));
        }
        let directory = runtime.join("desktop-foundation-monitor");
        if directory.exists() {
            let metadata = fs::symlink_metadata(&directory)?;
            if !metadata.is_dir() || metadata.uid() != uid() {
                return Err(invalid("The monitor runtime directory is not owned"));
            }
        }
        state::private_directory(&directory)?;
        Ok(Self {
            control: directory.join("control.sock"),
            kitty: directory.join("kitty.sock"),
            directory,
        })
    }
}

fn uid() -> u32 {
    // SAFETY: geteuid has no arguments or retained pointers.
    unsafe { libc::geteuid() }
}

fn peer(stream: &UnixStream, pid: Option<u32>) -> Result<()> {
    let mut credentials = std::mem::MaybeUninit::<libc::ucred>::uninit();
    let mut size = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: credentials is a writable ucred-sized buffer and stream is live.
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            credentials.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if result != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    if size as usize != std::mem::size_of::<libc::ucred>() {
        return Err(invalid("Invalid monitor socket credentials"));
    }
    // SAFETY: successful SO_PEERCRED initialized the supplied buffer.
    let credentials = unsafe { credentials.assume_init() };
    if credentials.uid != uid() || pid.is_some_and(|pid| credentials.pid as u32 != pid) {
        return Err(invalid("The monitor socket peer is not its owner"));
    }
    Ok(())
}

fn socket(path: &Path) -> Result<bool> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    if !metadata.file_type().is_socket() || metadata.uid() != uid() {
        return Err(invalid("The monitor socket is not an owned Unix socket"));
    }
    Ok(true)
}

fn stale(path: &Path) -> Result<()> {
    if socket(path)? {
        fs::remove_file(path)?;
    }
    Ok(())
}

fn record(stream: &mut UnixStream, maximum: usize) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    let mut byte = [0_u8; 1];
    loop {
        match stream.read(&mut byte)? {
            0 => return Err(invalid("The monitor connection closed before its response")),
            _ if byte[0] == b'\n' => return Ok(data),
            _ if data.len() >= maximum => return Err(invalid("Monitor message exceeds its limit")),
            _ => data.push(byte[0]),
        }
    }
}

fn request(paths: &Paths, action: &str) -> Result<Option<Value>> {
    if !socket(&paths.control)? {
        return Ok(None);
    }
    let mut stream = match UnixStream::connect(&paths.control) {
        Ok(stream) => stream,
        Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    peer(&stream, None)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    stream.write_all(serde_json::to_string(action)?.as_bytes())?;
    stream.write_all(b"\n")?;
    let response: Value = serde_json::from_slice(&record(&mut stream, 4096)?)?;
    if response.get("ok") != Some(&json!(true)) {
        return Err(invalid("The monitor rejected its control request"));
    }
    Ok(Some(response))
}

pub fn toggle(_: &Path) -> Result<()> {
    let paths = Paths::new()?;
    let _request = state::lock(
        &paths.directory.join("request.lock"),
        Duration::from_secs(6),
    )?;
    if request(&paths, "toggle")?.is_some() {
        return Ok(());
    }
    process::checked(
        &[
            "systemctl".into(),
            "--user".into(),
            "start".into(),
            UNIT.into(),
        ],
        None,
        Duration::from_secs(5),
        true,
    )?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if request(&paths, "status")?.is_some() {
            return Ok(()); // A new service starts opening; do not toggle it closed.
        }
        if Instant::now() >= deadline {
            return Err(invalid(
                "The monitor did not become ready; inspect its user service",
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub fn close(_: &Path) -> Result<()> {
    let paths = Paths::new()?;
    if request(&paths, "close")?.is_none() {
        // This also safely cancels a service that has not bound its socket yet.
        process::checked(
            &[
                "systemctl".into(),
                "--user".into(),
                "stop".into(),
                UNIT.into(),
            ],
            None,
            Duration::from_secs(4),
            true,
        )?;
    }
    Ok(())
}

pub fn status(_: &Path) -> Result<Value> {
    Ok(request(&Paths::new()?, "status")?.unwrap_or_else(|| json!({"ok":true,"state":"closed"})))
}

pub fn refresh(_: &Path) -> Result<()> {
    let _ = request(&Paths::new()?, "refresh")?;
    Ok(())
}

fn settings(root: &Path) -> Result<Settings> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(root.join("config/monitor.toml"))?;
    if !file.metadata()?.is_file() || file.metadata()?.len() > 4096 {
        return Err(invalid(
            "Monitor settings must be a regular file below 4 KiB",
        ));
    }
    let mut text = String::new();
    Read::by_ref(&mut file)
        .take(4097)
        .read_to_string(&mut text)?;
    if text.len() > 4096 {
        return Err(invalid("Monitor settings exceed 4 KiB"));
    }
    let settings: Settings = toml::from_str(&text)
        .map_err(|error| invalid(format!("Invalid monitor settings: {error}")))?;
    if !(480..=1600).contains(&settings.width)
        || !settings.font_size.is_finite()
        || !(8.0..=18.0).contains(&settings.font_size)
        || !(80..=400).contains(&settings.animation_ms)
        || !(80..=400).contains(&settings.closing_animation_ms)
        || settings.corner_radius > 32
        || settings.padding > 24
        || !settings.background_opacity.is_finite()
        || !(0.0..=1.0).contains(&settings.background_opacity)
        || !(1000..=10000).contains(&settings.update_ms)
    {
        return Err(invalid(
            "Monitor size, font, corners, padding, opacity, animation or update interval is out of range",
        ));
    }
    Ok(settings)
}

/// Shared geometry for the mirrored QML sidebar; no monitor process is started.
pub fn sidebar_style(root: &Path) -> Result<Value> {
    let s = settings(root)?;
    Ok(
        json!({"width":s.width, "padding":s.padding, "radius":s.corner_radius,
        "opacity":s.background_opacity, "openingMs":s.animation_ms,
        "closingMs":s.closing_animation_ms}),
    )
}

fn niri(action: &str) -> Result<Value> {
    let output = process::checked(
        &["niri".into(), "msg".into(), "-j".into(), action.into()],
        None,
        Duration::from_secs(2),
        true,
    )?;
    Ok(serde_json::from_slice(&output.stdout)?)
}

fn config_path(path: &Path) -> Result<String> {
    let path = path
        .to_str()
        .ok_or_else(|| invalid("Monitor paths must be UTF-8"))?;
    if path.contains(['\n', '\r', '\0', '$']) || path.trim() != path {
        return Err(invalid(
            "Monitor paths contain unsupported configuration characters",
        ));
    }
    // Kitty's include value is the entire remainder of the line, including
    // spaces. It does not strip shell quotes around an absolute path.
    Ok(path.to_owned())
}

fn write_changed(path: &Path, contents: &[u8]) -> Result<()> {
    if let Ok(metadata) = fs::symlink_metadata(path)
        && metadata.is_file()
        && metadata.uid() == uid()
        && metadata.mode() & 0o077 == 0
        && metadata.len() == contents.len() as u64
        && fs::read(path)? == contents
    {
        return Ok(());
    }
    state::atomic(path, contents, 0o600)
}

fn outline_rgb() -> Result<[f64; 3]> {
    let path = state::xdg("XDG_STATE_HOME", ".local/state")?
        .join("desktop-foundation/theme/current/shell-palette.json");
    let generated = fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    let fallback: Value =
        serde_json::from_str(include_str!("../../../theme/fallback/material.json"))?;
    let hex = generated
        .as_ref()
        .and_then(|v| v["material"]["primary"].as_str())
        .or_else(|| generated.as_ref().and_then(|v| v["accent"].as_str()))
        .or_else(|| fallback["primary"].as_str())
        .ok_or_else(|| invalid("Monitor outline has no primary color"))?;
    let hex = hex.strip_prefix('#').unwrap_or(hex);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid("Invalid monitor outline color"));
    }
    Ok([
        f64::from(
            u8::from_str_radix(&hex[0..2], 16)
                .map_err(|_| invalid("Invalid monitor outline color"))?,
        ) / 255.0,
        f64::from(
            u8::from_str_radix(&hex[2..4], 16)
                .map_err(|_| invalid("Invalid monitor outline color"))?,
        ) / 255.0,
        f64::from(
            u8::from_str_radix(&hex[4..6], 16)
                .map_err(|_| invalid("Invalid monitor outline color"))?,
        ) / 255.0,
    ])
}

fn shader(paths: &Paths, settings: &Settings, scale: f64) -> Result<String> {
    let pipeline = paths.directory.join("rounding.pipeline");
    Ok(if settings.corner_radius == 0 {
        String::new()
    } else {
        if !apps::executable("slangc") {
            return Err(invalid(
                "Rounded monitor corners require shader-slang; install it through scripts/bootstrap",
            ));
        }
        write_changed(
            &paths.directory.join("monitor-rounding.slang"),
            include_bytes!("../../../terminal/monitor/monitor-rounding.slang"),
        )?;
        let [red, green, blue] = outline_rgb()?;
        write_changed(
            &pipeline,
            format!(
                "startgroup\n    animation_step 0\n    var float RADIUS = {}\n    var float BORDER_WIDTH = {}\n    var float BORDER_R = {red}\n    var float BORDER_G = {green}\n    var float BORDER_B = {blue}\n    shaders monitor-rounding\nendgroup\n",
                f64::from(settings.corner_radius) * scale, scale,
            ).as_bytes(),
        )?;
        // Unlike include, custom_shaders uses shell-style tokenization.
        format!(
            "custom_shaders {}\n",
            shell_words::quote(&config_path(&pipeline)?)
        )
    })
}

fn kitty_environment(root: &Path, command: &mut Command) -> Result<()> {
    let cache = state::xdg("XDG_CACHE_HOME", ".cache")?.join("desktop-foundation/monitor/kitty");
    state::private_directory(&cache)?;
    let compiler = format!(
        "{} --root {} monitor shader-compiler",
        shell_words::quote(&config_path(&std::env::current_exe()?)?),
        shell_words::quote(&config_path(root)?),
    );
    command
        .env("SLANGC", compiler)
        .env("KITTY_CACHE_DIRECTORY", cache);
    Ok(())
}

/// Prepare the shader headlessly at deployment; no panel or sampler is started.
pub fn prepare(root: &Path) -> Result<()> {
    let settings = settings(root)?;
    monitor_config::btop(settings.update_ms)?;
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        return Ok(()); // An offline installation can compile on its first opening.
    }
    if settings.corner_radius == 0 {
        return Ok(());
    }
    let paths = Paths::new()?;
    // Share toggle's lock order so deployment cannot race a normal panel start.
    let _request = state::lock(
        &paths.directory.join("request.lock"),
        Duration::from_secs(6),
    )?;
    if request(&paths, "status")?.is_some() {
        return Ok(()); // The visible monitor already owns its prepared pipeline.
    }
    let _owner = match state::lock(
        &paths.directory.join("owner.lock"),
        Duration::from_millis(100),
    ) {
        Ok(owner) => owner,
        Err(crate::Error::Invalid(_)) => return Ok(()), // A direct service start owns it.
        Err(error) => return Err(error),
    };
    let scale = if std::env::var_os("NIRI_SOCKET").is_some() {
        niri("focused-output")?["logical"]["scale"]
            .as_f64()
            .filter(|scale| scale.is_finite() && (0.5..=8.0).contains(scale))
            .unwrap_or(1.0)
    } else {
        1.0
    };
    config(root, &paths, &settings, scale)?;
    let mut environment = Command::new("kitty");
    kitty_environment(root, &mut environment)?;
    let mut args = vec![
        "env".into(),
        "-u".into(),
        "DISPLAY".into(),
        "-u".into(),
        "WAYLAND_DISPLAY".into(),
    ];
    for (key, value) in environment.get_envs() {
        if let Some(value) = value {
            args.push(format!(
                "{}={}",
                key.to_string_lossy(),
                value.to_string_lossy()
            ));
        }
    }
    args.extend([
        "kitty".into(), "+runpy".into(),
        "import sys; from kitty.shaders.slang import parse_pipeline,build_custom_shader_pipeline_glsl; build_custom_shader_pipeline_glsl(parse_pipeline(sys.argv[1]))".into(),
        config_path(&paths.directory.join("rounding.pipeline"))?,
    ]);
    process::checked(&args, None, Duration::from_secs(5), true)?;
    Ok(())
}

fn config(
    root: &Path,
    paths: &Paths,
    settings: &Settings,
    scale: f64,
) -> Result<(PathBuf, PathBuf, PathBuf)> {
    let theme =
        state::xdg("XDG_STATE_HOME", ".local/state")?.join("desktop-foundation/theme/current");
    let colors = theme.join("terminal/kitty/colors.conf");
    let themes = theme.join("btop");
    if !colors.is_file() || !themes.join("desktop-foundation.theme").is_file() {
        return Err(invalid(
            "The monitor theme is unavailable; deploy the current desktop theme",
        ));
    }
    let shaders = shader(paths, settings, scale)?;
    let kitty = paths.directory.join("kitty.conf");
    let oled = crate::ui_preferences::oled(root)?;
    let background = if oled { "background #000000\n" } else { "" };
    let opacity = if oled {
        1.0
    } else {
        settings.background_opacity
    };
    write_changed(
        &kitty,
        format!(
            "include {}\n{background}linux_display_server wayland\nfont_family GoogleSansCode Nerd Font Mono\nfont_size {}\nbackground_opacity {}\nwindow_padding_width {}\nwindow_margin_width 0\nwindow_border_width 0px\nscrollback_lines 0\ncursor_blink_interval 0\nconfirm_os_window_close 0\nclose_on_child_death yes\nclear_all_shortcuts yes\nallow_remote_control password\nremote_control_password \"\" resize-os-window close-window load-config signal-child\n{}",
            config_path(&colors)?, settings.font_size, opacity,
            // Kitty padding uses points; Wayland uses 96 DPI at scale one.
            f64::from(settings.padding) * 0.75, shaders,
        ).as_bytes(),
    )?;
    let btop = monitor_config::btop(settings.update_ms)?;
    Ok((kitty, btop, themes))
}

struct OwnedPanel<'a> {
    child: Child,
    paths: &'a Paths,
    shutdown_started: bool,
}
impl Drop for OwnedPanel<'_> {
    fn drop(&mut self) {
        // btop saves on SIGINT/q, but not SIGTERM or terminal hangup. Keep its
        // PTY alive until it saves and close_on_child_death lets Kitty exit.
        if !self.shutdown_started && matches!(self.child.try_wait(), Ok(None)) {
            let _ = rpc(
                self.paths,
                self.child.id(),
                "signal-child",
                json!({"match":"all","signals":["SIGINT"]}),
            );
        }
        let deadline = Instant::now()
            + if self.shutdown_started {
                Duration::ZERO
            } else {
                Duration::from_secs(2)
            };
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = rpc(
                self.paths,
                self.child.id(),
                "close-window",
                json!({"match":"all","ignore_no_match":true}),
            );
            let deadline = Instant::now() + Duration::from_millis(100);
            while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
        // The session unit's final cgroup kill reaps any unresponsive descendants.
    }
}

struct Cleanup<'a>(&'a Paths);
impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        let _ = stale(&self.0.control);
        let _ = stale(&self.0.kitty);
    }
}

fn rpc(paths: &Paths, pid: u32, command: &str, payload: Value) -> Result<()> {
    if !socket(&paths.kitty)? {
        return Err(invalid("The monitor terminal is not ready"));
    }
    let mut stream = UnixStream::connect(&paths.kitty)?;
    peer(&stream, Some(pid))?;
    stream.set_read_timeout(Some(RPC_TIMEOUT))?;
    stream.set_write_timeout(Some(RPC_TIMEOUT))?;
    stream.write_all(b"\x1bP@kitty-cmd")?;
    serde_json::to_writer(
        &mut stream,
        &json!({
            "cmd":command,"version":[0,49,2],"no_response":false,"payload":payload,
        }),
    )?;
    stream.write_all(b"\x1b\\")?;
    stream.shutdown(std::net::Shutdown::Write)?;
    let mut response = Vec::new();
    Read::by_ref(&mut stream)
        .take(16385)
        .read_to_end(&mut response)?;
    if response.len() > 16384 {
        return Err(invalid("The monitor terminal response exceeds its limit"));
    }
    let response = response
        .strip_prefix(b"\x1bP@kitty-cmd")
        .and_then(|value| value.strip_suffix(b"\x1b\\"))
        .ok_or_else(|| invalid("Invalid monitor terminal response"))?;
    let response: Value = serde_json::from_slice(response)?;
    if response.get("ok") != Some(&json!(true)) {
        return Err(invalid(format!(
            "Monitor terminal: {}",
            response
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("command failed")
        )));
    }
    Ok(())
}

fn place(paths: &Paths, pid: u32, x: i32, interactive: bool) -> Result<()> {
    // Enable user-directed focus after mapping; never monopolize the keyboard.
    rpc(
        paths,
        pid,
        "resize-os-window",
        json!({
            "match":"all","action":"os-panel","incremental":true,
            "os_panel":[format!("margin-left={x}"), format!("focus-policy={}", if interactive { "on-demand" } else { "not-allowed" })],
        }),
    )
}

// A bound socket can precede listen()/the remote-control event loop. The
// initial hidden placement is idempotent, so uncertain transport outcomes can
// be retried until the existing startup deadline. Credential/protocol failures
// remain fatal, and no second terminal is spawned.
fn initial_place(paths: &Paths, pid: u32, x: i32) -> Result<bool> {
    if !socket(&paths.kitty)? {
        return Ok(false);
    }
    match place(paths, pid, x, false) {
        Ok(()) => Ok(true),
        Err(crate::Error::Io(error))
            if matches!(
                error.kind(),
                std::io::ErrorKind::ConnectionRefused
                    | std::io::ErrorKind::NotFound
                    | std::io::ErrorKind::WouldBlock
                    | std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::Interrupted
                    | std::io::ErrorKind::UnexpectedEof
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

struct Motion {
    x: f64,
    velocity: f64,
    from: f64,
    initial_velocity: f64,
    to: f64,
    shown: f64,
    hidden: f64,
    started: Instant,
    duration: Duration,
    opening_duration: Duration,
    closing_duration: Duration,
    opening: bool,
}
impl Motion {
    fn sample(&mut self) -> bool {
        let seconds = self.duration.as_secs_f64().max(f64::EPSILON);
        let t = (self.started.elapsed().as_secs_f64() / seconds).min(1.0);
        if t >= 1.0 {
            self.x = self.to;
            self.velocity = 0.0;
            return true;
        }
        // Cubic Hermite interpolation starts from the current position and
        // velocity, and arrives at rest. Reversals brake smoothly rather than
        // restarting an ease-out curve with a discontinuous velocity.
        let distance = self.to - self.from;
        let x = self.from
            + distance * (3.0 * t * t - 2.0 * t * t * t)
            + self.initial_velocity * seconds * (t - 2.0 * t * t + t * t * t);
        self.x = x.clamp(self.shown, self.hidden);
        self.velocity = if self.x == x {
            distance * (6.0 * t - 6.0 * t * t) / seconds
                + self.initial_velocity * (1.0 - 4.0 * t + 3.0 * t * t)
        } else {
            // Repeated reversals can carry momentum toward an output edge.
            // Keep the entire motion inside its two endpoint positions.
            0.0
        };
        false
    }
    fn target(&mut self, opening: bool, shown: i32, hidden: i32) {
        self.sample();
        self.from = self.x;
        self.initial_velocity = self.velocity;
        self.to = f64::from(if opening { shown } else { hidden });
        self.duration = if opening {
            self.opening_duration
        } else {
            self.closing_duration
        };
        let distance = self.to - self.from;
        let speed = self.initial_velocity.abs();
        if speed > 0.0 {
            let room = if self.initial_velocity > 0.0 {
                self.hidden - self.from
            } else {
                self.from - self.shown
            };
            if room <= 0.0 || distance == 0.0 {
                // An outward velocity at an endpoint cannot be retained.
                self.initial_velocity = 0.0;
                self.velocity = 0.0;
            } else {
                let maximum_seconds = if self.initial_velocity * distance < 0.0 {
                    // The wrong-way Hermite term peaks at 4/27 * speed * T.
                    27.0 / 4.0 * room / speed
                } else {
                    // A normalized initial slope at most 3 stays monotonic.
                    3.0 * distance.abs() / speed
                };
                let duration =
                    Duration::from_secs_f64(self.duration.as_secs_f64().min(maximum_seconds));
                if duration.is_zero() {
                    // Sub-nanosecond braking cannot be represented by Instant.
                    self.initial_velocity = 0.0;
                    self.velocity = 0.0;
                } else {
                    self.duration = duration;
                }
            }
        }
        self.started = Instant::now();
        self.opening = opening;
    }
    fn state(&self, settled: bool) -> &'static str {
        match (settled, self.opening) {
            (true, true) => "open",
            (true, false) => "closed",
            (false, true) => "opening",
            (false, false) => "closing",
        }
    }
}

// Keep listening through the finite save/exit phase. A toggle can reverse a
// closing animation, cancel retirement, or request a fresh child after SIGINT.
struct Lifecycle {
    opening: bool,
    retire_at: Option<Instant>,
    shutdown_until: Option<Instant>,
}

impl Lifecycle {
    fn new() -> Self {
        Self {
            opening: true,
            retire_at: None,
            shutdown_until: None,
        }
    }
    fn target(&mut self, opening: bool) {
        self.opening = opening;
        if opening {
            self.retire_at = None;
        }
    }
    fn output_changed(&self) -> bool {
        self.opening
    }
    fn closed(&mut self, now: Instant) {
        if self.retire_at.is_none() {
            self.retire_at = Some(now + Duration::from_millis(120));
        }
    }
    fn shutdown_due(&self, now: Instant) -> bool {
        !self.opening && self.shutdown_until.is_none() && self.retire_at.is_some_and(|at| now >= at)
    }
    fn timed_out(&self, now: Instant) -> bool {
        self.shutdown_until.is_some_and(|until| now >= until)
    }
    fn wait_ms(&self) -> Option<i32> {
        self.shutdown_until.or(self.retire_at).map(|at| {
            at.saturating_duration_since(Instant::now())
                .as_millis()
                .clamp(1, i32::MAX as u128) as i32
        })
    }
}

pub fn serve(root: &Path) -> Result<()> {
    STOP.store(false, Ordering::Relaxed);
    loop {
        if !serve_once(root)? || STOP.load(Ordering::Relaxed) {
            return Ok(());
        }
    }
}

fn serve_once(root: &Path) -> Result<bool> {
    let initializing = Instant::now();
    let cgroup = fs::read_to_string("/proc/self/cgroup")?;
    if std::env::var_os("INVOCATION_ID").is_none()
        || !cgroup.lines().any(|line| {
            line.rsplit_once(':')
                .is_some_and(|(_, path)| path.ends_with(&format!("/{UNIT}")))
        })
    {
        return Err(invalid(
            "Start the monitor through its user service so child cleanup is owned",
        ));
    }
    let paths = Paths::new()?;
    let _owner = state::lock(
        &paths.directory.join("owner.lock"),
        Duration::from_millis(100),
    )?;
    stale(&paths.control)?;
    stale(&paths.kitty)?;
    let _cleanup = Cleanup(&paths);
    let settings = settings(root)?;
    let durations = |reduced| {
        if reduced {
            (Duration::ZERO, Duration::ZERO)
        } else {
            (
                Duration::from_millis(settings.animation_ms),
                Duration::from_millis(settings.closing_animation_ms),
            )
        }
    };
    let (opening_duration, closing_duration) =
        durations(crate::ui_preferences::read(root)?["reducedMotion"].as_bool() == Some(true));
    let output = niri("focused-output")?;
    let name = output
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("No focused output for the monitor"))?;
    let geometry = output
        .get("logical")
        .ok_or_else(|| invalid("The monitor output has no logical geometry"))?;
    let width = geometry
        .get("width")
        .and_then(Value::as_u64)
        .filter(|width| (520..=32768).contains(width))
        .ok_or_else(|| invalid("The output is too narrow for the monitor"))? as u32;
    let height = geometry
        .get("height")
        .and_then(Value::as_u64)
        .filter(|height| (480..=32768).contains(height))
        .ok_or_else(|| invalid("The output is too short for the monitor"))? as u32;
    let pane_width = settings.width.min(width - 26);
    let scale = geometry
        .get("scale")
        .and_then(Value::as_f64)
        .filter(|scale| scale.is_finite() && (0.5..=8.0).contains(scale))
        .ok_or_else(|| invalid("The monitor output has an invalid scale"))?;
    // Kitty adds scaled edge spacing and one sizing pixel to pixel requests.
    // Keep the outer surface full-height and the TUI clear of rounded corners.
    let spacing = 2.0 * f64::from(settings.padding) * scale;
    let content_size = |outer: u32| (f64::from(outer) - spacing - 1.0).ceil().max(1.0) as u32;
    let hidden = width as i32 + 12;
    let shown = (width - pane_width) as i32;
    let (kitty_config, btop_config, themes) = config(root, &paths, &settings, scale)?;
    let listener = UnixListener::bind(&paths.control)?;
    fs::set_permissions(&paths.control, fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    let mut events = UnixStream::connect(
        std::env::var_os("NIRI_SOCKET")
            .ok_or_else(|| invalid("The monitor requires a Niri session"))?,
    )?;
    peer(&events, None)?;
    events.write_all(b"\"EventStream\"\n")?;
    events.set_nonblocking(true)?;
    let mut event_buffer = Vec::new();
    // SAFETY: the handlers perform only an atomic store and retain no pointers.
    unsafe {
        libc::signal(libc::SIGTERM, stop as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, stop as *const () as libc::sighandler_t);
        libc::signal(libc::SIGHUP, stop as *const () as libc::sighandler_t);
    }
    let mut kitty = Command::new("kitty");
    kitty_environment(root, &mut kitty)?;
    let mut panel = OwnedPanel {
        child: kitty
            .args([
                "+runpy",
                PANEL_ENTRY,
                "--edge=none",
                "--layer=overlay",
                "--exclusive-zone=-1",
                // Niri can auto-focus a newly mapped on-demand layer. Enable
                // interactivity later on the existing, fully opened surface.
                "--focus-policy=not-allowed",
                "--app-id=desktop-foundation:monitor",
            ])
            .arg(format!("--columns={}px", content_size(pane_width)))
            .arg(format!("--lines={}px", content_size(height)))
            .arg("--margin-top=0")
            .arg(format!("--margin-left={hidden}"))
            .arg(format!("--output-name={name}"))
            .arg(format!("--listen-on=unix:{}", paths.kitty.display()))
            .arg("--config")
            .arg(&kitty_config)
            .arg("btop")
            .arg("--config")
            .arg(&btop_config)
            .arg("--themes-dir")
            .arg(&themes)
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()?,
        paths: &paths,
        shutdown_started: false,
    };
    // SAFETY: pidfd_open receives the PID of our own newly spawned child.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, panel.child.id(), 0) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: successful pidfd_open returned a fresh descriptor.
    let pidfd = unsafe { OwnedFd::from_raw_fd(fd as i32) };
    let mut motion = Motion {
        x: f64::from(hidden),
        velocity: 0.0,
        from: f64::from(hidden),
        initial_velocity: 0.0,
        to: f64::from(shown),
        shown: f64::from(shown),
        hidden: f64::from(hidden),
        started: Instant::now(),
        duration: opening_duration,
        opening_duration,
        closing_duration,
        opening: true,
    };
    let startup = Instant::now() + Duration::from_secs(5);
    let mut ready = false;
    let mut settled = false;
    let mut last_x = hidden;
    let mut lifecycle = Lifecycle::new();
    loop {
        if STOP.load(Ordering::Relaxed) {
            return Ok(false);
        }
        let timeout = if let Some(wait) = lifecycle.wait_ms() {
            wait
        } else if ready && settled {
            -1
        } else {
            FRAME.as_millis() as i32
        };
        let mut descriptors = [
            libc::pollfd {
                fd: listener.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: pidfd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: events.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        // SAFETY: descriptors is a writable array of pollfd records.
        let result = unsafe {
            libc::poll(
                descriptors.as_mut_ptr(),
                descriptors.len() as libc::nfds_t,
                timeout,
            )
        };
        if result < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error.into());
        }
        let child_exited = descriptors[1].revents != 0 || panel.child.try_wait()?.is_some();
        if descriptors[2].revents & (libc::POLLHUP | libc::POLLERR) != 0 {
            return Ok(false);
        }
        if descriptors[2].revents & libc::POLLIN != 0 {
            let mut buffer = [0_u8; 8192];
            loop {
                match events.read(&mut buffer) {
                    Ok(0) => return Ok(false),
                    Ok(count) => event_buffer.extend_from_slice(&buffer[..count]),
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(error) => return Err(error.into()),
                }
                if event_buffer.len() > 2 * 1024 * 1024 {
                    return Err(invalid("Niri event exceeded its limit"));
                }
            }
            while let Some(end) = event_buffer.iter().position(|byte| *byte == b'\n') {
                // All other events are discarded without reading window titles or
                // browser contents. Workspace changes include output removal.
                if event_buffer[..end].starts_with(b"{\"WorkspacesChanged\":") {
                    let outputs = niri("outputs")?;
                    if outputs.get(name).and_then(|output| output.get("logical")) != Some(geometry)
                    {
                        // Recreate the panel on the current focused output only
                        // if the user still intends it to be open.
                        return Ok(lifecycle.output_changed());
                    }
                }
                event_buffer.drain(..=end);
            }
        }
        if descriptors[0].revents & libc::POLLIN != 0 {
            for _ in 0..8 {
                let (mut client, _) = match listener.accept() {
                    Ok(client) => client,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(error) => return Err(error.into()),
                };
                if peer(&client, None).is_err() {
                    continue;
                }
                client.set_read_timeout(Some(Duration::from_millis(30)))?;
                client.set_write_timeout(Some(Duration::from_millis(30)))?;
                let action = record(&mut client, 64)
                    .ok()
                    .and_then(|data| serde_json::from_slice::<String>(&data).ok());
                let accepted = match action.as_deref() {
                    Some("toggle") | Some("close") => {
                        let opening = action.as_deref() == Some("toggle") && !lifecycle.opening;
                        lifecycle.target(opening);
                        if panel.shutdown_started {
                            // SIGINT cannot be undone; remember the latest intent
                            // while still acknowledging requests immediately.
                        } else if ready {
                            motion.target(opening, shown, hidden);
                        } else {
                            motion.opening = opening;
                            motion.to = f64::from(if opening { shown } else { hidden });
                        }
                        if !panel.shutdown_started {
                            settled = false;
                        }
                        true
                    }
                    Some("status") => true,
                    Some("refresh") if !panel.shutdown_started && !child_exited => {
                        if let Ok(preferences) = crate::ui_preferences::read(root) {
                            let reduced = preferences["reducedMotion"].as_bool() == Some(true);
                            (motion.opening_duration, motion.closing_duration) = durations(reduced);
                            if reduced {
                                motion.duration = Duration::ZERO;
                            }
                        }
                        if ready {
                            config(root, &paths, &settings, scale)?;
                            rpc(
                                &paths,
                                panel.child.id(),
                                "load-config",
                                json!({"paths":[],"override":[],"ignore_overrides":false}),
                            )?;
                        }
                        // SIGUSR2 would reload saved settings and discard any
                        // unsaved btop changes. Its own theme updates next open.
                        true
                    }
                    Some("refresh") => true,
                    _ => false,
                };
                let response = json!({"ok":accepted,"state":if panel.shutdown_started { "stopping" } else { motion.state(settled) },"output":name});
                let _ = writeln!(client, "{response}");
            }
        }
        // A toggle and child exit can become readable in the same poll. Apply
        // and acknowledge the pending intent before deciding whether to reopen.
        if child_exited {
            return Ok(panel.shutdown_started && lifecycle.opening);
        }
        if !ready {
            if initial_place(&paths, panel.child.id(), hidden)? {
                ready = true;
                eprintln!(
                    "Monitor terminal ready in {} ms",
                    initializing.elapsed().as_millis()
                );
                motion.started = Instant::now();
                if !lifecycle.opening {
                    settled = true;
                    lifecycle.closed(Instant::now());
                }
            } else if Instant::now() >= startup {
                return Err(invalid(
                    "The monitor terminal did not initialize within five seconds",
                ));
            }
            continue;
        }
        if !settled {
            settled = motion.sample();
            let x = motion.x.round() as i32;
            if x != last_x || settled {
                place(&paths, panel.child.id(), x, settled && motion.opening)?;
                last_x = x;
            }
            if settled && !motion.opening {
                lifecycle.closed(Instant::now());
            }
        }
        if lifecycle.shutdown_due(Instant::now()) {
            rpc(
                &paths,
                panel.child.id(),
                "signal-child",
                json!({"match":"all","signals":["SIGINT"]}),
            )?;
            panel.shutdown_started = true;
            lifecycle.shutdown_until = Some(Instant::now() + Duration::from_secs(2));
        }
        if lifecycle.timed_out(Instant::now()) {
            return Ok(lifecycle.opening);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_waits_for_listener_not_just_a_bound_socket() {
        use std::os::unix::ffi::OsStrExt;
        let directory =
            std::env::temp_dir().join(format!("foundation-monitor-listen-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let paths = Paths {
            control: directory.join("unused"),
            kitty: directory.join("kitty.sock"),
            directory: directory.clone(),
        };
        assert!(!initial_place(&paths, std::process::id(), 2000).unwrap());
        // SAFETY: socket() returns an owned descriptor, checked before adoption.
        let raw = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
        assert!(raw >= 0);
        // SAFETY: raw is a fresh, owned descriptor.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        // SAFETY: all-zero sockaddr_un is initialized before bind reads it.
        let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        address.sun_family = libc::AF_UNIX as libc::sa_family_t;
        let name = paths.kitty.as_os_str().as_bytes();
        assert!(name.len() < address.sun_path.len());
        for (target, byte) in address.sun_path.iter_mut().zip(name) {
            *target = *byte as libc::c_char;
        }
        // SAFETY: fd is live, and address is an initialized sockaddr_un buffer.
        assert_eq!(
            unsafe {
                libc::bind(
                    fd.as_raw_fd(),
                    (&address as *const libc::sockaddr_un).cast(),
                    std::mem::size_of_val(&address) as libc::socklen_t,
                )
            },
            0
        );
        assert!(socket(&paths.kitty).unwrap());
        assert!(!initial_place(&paths, std::process::id(), 2000).unwrap());
        // SAFETY: fd refers to the bound stream socket above.
        assert_eq!(unsafe { libc::listen(fd.as_raw_fd(), 1) }, 0);
        assert!(initial_place(&paths, std::process::id() + 1, 2000).is_err());
        let server = std::thread::spawn(move || {
            let listener = UnixListener::from(fd);
            // Rejecting a wrong peer closes without sending any command.
            let (mut rejected, _) = listener.accept().unwrap();
            let mut rejected_request = Vec::new();
            rejected.read_to_end(&mut rejected_request).unwrap();
            assert!(rejected_request.is_empty());
            let (mut client, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            client.read_to_end(&mut request).unwrap();
            client
                .write_all(b"\x1bP@kitty-cmd{\"ok\":true}\x1b\\")
                .unwrap();
            request
        });
        assert!(initial_place(&paths, std::process::id(), 2000).unwrap());
        let request = server.join().unwrap();
        assert!(
            request
                .windows(b"margin-left=2000".len())
                .any(|bytes| bytes == b"margin-left=2000")
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn panel_entry_preserves_arguments_pid_and_only_falls_back_before_launch() {
        for mode in ["direct", "unsupported", "failed"] {
            let directory = std::env::temp_dir().join(format!(
                "foundation-panel-entry-{}-{mode}",
                std::process::id()
            ));
            fs::create_dir_all(directory.join("kittens/panel")).unwrap();
            fs::write(directory.join("kittens/__init__.py"), "").unwrap();
            fs::write(directory.join("kittens/panel/__init__.py"), "").unwrap();
            let result = directory.join("result.json");
            let main = match mode {
                "direct" => {
                    "import os,json\ndef main(args):\n with open(os.environ['DF_PANEL_ENTRY_RESULT'],'w') as f:json.dump({'args':args,'pid':os.getpid()},f)\n"
                }
                "unsupported" => "raise ImportError('unsupported panel entry')\n",
                _ => "def main(args):\n raise RuntimeError('failure after entry')\n",
            };
            fs::write(directory.join("kittens/panel/main.py"), main).unwrap();
            let legacy = directory.join("legacy-kitty");
            fs::write(&legacy, "#!/usr/bin/python3\nimport os,sys,json\nwith open(os.environ['DF_PANEL_ENTRY_RESULT'],'w') as f:json.dump({'args':sys.argv[1:],'pid':os.getpid()},f)\n").unwrap();
            fs::set_permissions(&legacy, fs::Permissions::from_mode(0o700)).unwrap();
            let prefix = format!(
                "import sys; sys.executable = {};\n",
                serde_json::to_string(&legacy).unwrap()
            );
            let mut child = Command::new("python3")
                .arg("-c")
                .arg(format!("{prefix}{PANEL_ENTRY}"))
                .args([
                    "--app-id=desktop-foundation:monitor",
                    "--config",
                    "/private/with spaces.conf",
                    "btop",
                ])
                .env("PYTHONPATH", &directory)
                .env("PYTHONNOUSERSITE", "1")
                .env("DF_PANEL_ENTRY_RESULT", &result)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let pid = child.id();
            let status = child.wait().unwrap();
            if mode == "failed" {
                assert!(!status.success());
                assert!(!result.exists());
            } else {
                assert!(status.success());
                let value: Value = serde_json::from_slice(&fs::read(result).unwrap()).unwrap();
                assert_eq!(value["pid"], pid);
                let mut expected = vec![
                    "--app-id=desktop-foundation:monitor",
                    "--config",
                    "/private/with spaces.conf",
                    "btop",
                ];
                if mode == "direct" {
                    expected.insert(0, "panel");
                } else {
                    expected.splice(0..0, ["+kitten", "panel"]);
                }
                assert_eq!(value["args"], json!(expected));
            }
            fs::remove_dir_all(directory).unwrap();
        }
    }

    #[test]
    fn reduced_motion_settles_at_each_endpoint_without_invalid_velocity() {
        let mut motion = Motion {
            x: 1200.0,
            velocity: 0.0,
            from: 1200.0,
            initial_velocity: 0.0,
            to: 1920.0,
            shown: 1200.0,
            hidden: 1920.0,
            started: Instant::now(),
            duration: Duration::ZERO,
            opening_duration: Duration::ZERO,
            closing_duration: Duration::ZERO,
            opening: false,
        };
        assert!(motion.sample());
        assert_eq!(motion.x, 1920.0);
        assert_eq!(motion.velocity, 0.0);
        motion.target(true, 1200, 1920);
        assert!(motion.sample());
        assert_eq!(motion.x, 1200.0);
        assert_eq!(motion.velocity, 0.0);
    }

    #[test]
    fn unchanged_launch_files_keep_their_inode_and_changed_files_are_private() {
        let path =
            std::env::temp_dir().join(format!("foundation-monitor-config-{}", std::process::id()));
        write_changed(&path, b"first").unwrap();
        let inode = fs::metadata(&path).unwrap().ino();
        write_changed(&path, b"first").unwrap();
        assert_eq!(fs::metadata(&path).unwrap().ino(), inode);
        write_changed(&path, b"second").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn rapid_reopen_cancels_retirement_without_restarting_the_terminal() {
        let now = Instant::now();
        let mut lifecycle = Lifecycle::new();
        lifecycle.target(false);
        lifecycle.closed(now);
        assert!(!lifecycle.shutdown_due(now + Duration::from_millis(119)));
        lifecycle.target(true);
        assert!(lifecycle.retire_at.is_none());
        assert!(!lifecycle.shutdown_due(now + Duration::from_secs(1)));
        lifecycle.target(false);
        lifecycle.closed(now + Duration::from_secs(2));
        assert!(lifecycle.shutdown_due(now + Duration::from_millis(2120)));
    }

    #[test]
    fn output_change_preserves_requested_visibility() {
        let mut lifecycle = Lifecycle::new();
        assert!(lifecycle.output_changed());
        lifecycle.target(false);
        assert!(!lifecycle.output_changed());
        lifecycle.target(true);
        assert!(lifecycle.output_changed());
    }

    #[test]
    fn toggles_during_native_save_keep_the_latest_intent() {
        let now = Instant::now();
        let mut lifecycle = Lifecycle::new();
        lifecycle.target(false);
        lifecycle.closed(now);
        lifecycle.shutdown_until = Some(now + Duration::from_secs(2));
        for _ in 0..101 {
            lifecycle.target(!lifecycle.opening);
        }
        assert!(lifecycle.opening);
        assert!(!lifecycle.timed_out(now + Duration::from_secs(1)));
        assert!(lifecycle.timed_out(now + Duration::from_secs(2)));
        // Explicit close wins over all preceding toggle requests.
        lifecycle.target(false);
        assert!(!lifecycle.opening);
        assert!(lifecycle.shutdown_until.is_some());
    }

    #[test]
    fn startup_can_be_cancelled_and_reopened_before_the_terminal_is_ready() {
        let mut lifecycle = Lifecycle::new();
        lifecycle.target(false);
        assert!(lifecycle.shutdown_until.is_none());
        lifecycle.target(true);
        assert!(lifecycle.opening);
        assert!(lifecycle.retire_at.is_none());
    }

    #[test]
    fn already_graceful_shutdown_does_not_wait_another_two_seconds() {
        let directory =
            std::env::temp_dir().join(format!("foundation-monitor-drop-{}", std::process::id()));
        let paths = Paths {
            control: directory.join("control.sock"),
            kitty: directory.join("kitty.sock"),
            directory,
        };
        let child = Command::new("sleep").arg("10").spawn().unwrap();
        let pid = child.id();
        let started = Instant::now();
        drop(OwnedPanel {
            child,
            paths: &paths,
            shutdown_started: true,
        });
        assert!(started.elapsed() < Duration::from_secs(1));
        // SAFETY: checking whether our already-reaped child PID still exists.
        assert_eq!(unsafe { libc::kill(pid as i32, 0) }, -1);
    }
}
