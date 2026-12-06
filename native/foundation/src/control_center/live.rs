//! Shell-scoped read-only subscriptions. Block when idle; query only on events.
use crate::{
    Result, invalid,
    process::{StreamRead, Subscription},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{FileTypeExt, MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn stop(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VolumeFeedback {
    version: u8,
    level: u8,
    muted: bool,
}

struct Feedback {
    listener: UnixListener,
    path: PathBuf,
    identity: (u64, u64),
    _owner: File,
}
impl Feedback {
    fn bind(runtime: &Path) -> Result<Self> {
        let uid = unsafe { libc::geteuid() };
        let directory = fs::symlink_metadata(runtime)?;
        if !runtime.is_absolute()
            || !directory.is_dir()
            || directory.uid() != uid
            || directory.mode() & 0o077 != 0
        {
            return Err(invalid(
                "Volume feedback requires a private owned runtime directory",
            ));
        }
        let lock = runtime.join("desktop-foundation-volume-feedback-owner.lock");
        match fs::symlink_metadata(&lock) {
            Ok(meta) if !meta.is_file() || meta.uid() != uid => {
                return Err(invalid("Volume feedback owner lock is not owned"));
            }
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        // Allow the previous shell generation a bounded startup handoff.
        let owner = crate::state::lock(&lock, Duration::from_millis(100))?;
        let path = runtime.join("desktop-foundation-volume-feedback.sock");
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_socket() && meta.uid() == uid => {
                match crate::volume::feedback_connection(&path) {
                    Ok(_) => {
                        return Err(invalid(
                            "Volume feedback socket already has an active owner",
                        ));
                    }
                    Err(crate::Error::Io(error))
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
                        ) =>
                    {
                        fs::remove_file(&path)?
                    }
                    Err(error) => return Err(error),
                }
            }
            Ok(_) => {
                return Err(invalid(
                    "Volume feedback socket path is not an owned socket",
                ));
            }
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        let meta = fs::symlink_metadata(&path)?;
        Ok(Self {
            listener,
            path,
            identity: (meta.dev(), meta.ino()),
            _owner: owner,
        })
    }
    fn optional() -> Option<Self> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
        match Self::bind(Path::new(&runtime)) {
            Ok(server) => Some(server),
            Err(error) => {
                eprintln!("Volume feedback socket unavailable: {error}");
                None
            }
        }
    }
    fn serve(&self, output: &mut impl Write) -> Result<()> {
        // Bound malformed-client work and return to normal device subscriptions.
        for _ in 0..4 {
            let (mut client, _) = match self.listener.accept() {
                Ok(client) => client,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(error) => return Err(error.into()),
            };
            if !feedback_peer(&client) {
                continue;
            }
            client.set_read_timeout(Some(Duration::from_millis(2)))?;
            client.set_write_timeout(Some(Duration::from_millis(2)))?;
            let Some(request) = feedback_request(&mut client) else {
                continue;
            };
            serde_json::to_writer(
                &mut *output,
                &json!({"volumeFeedback":{"level":request.level,"muted":request.muted}}),
            )?;
            output.write_all(b"\n")?;
            output.flush()?;
            let _ = client.write_all(b"{\"ok\":true}\n");
        }
        Ok(())
    }
}
impl Drop for Feedback {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path).is_ok_and(|meta| {
            meta.file_type().is_socket() && (meta.dev(), meta.ino()) == self.identity
        }) {
            let _ = fs::remove_file(&self.path);
        }
    }
}
fn feedback_peer(client: &UnixStream) -> bool {
    let mut credentials = std::mem::MaybeUninit::<libc::ucred>::uninit();
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SO_PEERCRED fills this owned buffer; no peer-provided data is trusted.
    let result = unsafe {
        libc::getsockopt(
            client.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            credentials.as_mut_ptr().cast(),
            &mut length,
        )
    };
    result == 0
        && length as usize == std::mem::size_of::<libc::ucred>()
        && unsafe { credentials.assume_init().uid == libc::geteuid() }
}
fn feedback_request(client: &mut UnixStream) -> Option<VolumeFeedback> {
    let mut buffer = Vec::new();
    let deadline = Instant::now() + Duration::from_millis(5);
    for _ in 0..128 {
        if Instant::now() >= deadline {
            return None;
        }
        let mut byte = [0];
        if client.read(&mut byte).ok()? != 1 {
            return None;
        }
        if byte[0] == b'\n' {
            let request: VolumeFeedback = serde_json::from_slice(&buffer).ok()?;
            return (request.version == 1 && request.level <= 100).then_some(request);
        }
        buffer.push(byte[0]);
    }
    None
}

struct Query {
    completion: UnixStream,
    worker: Option<JoinHandle<Value>>,
    epoch: u64,
    generation: u64,
}
impl Query {
    fn finish(mut self) -> Value {
        self.worker
            .take()
            .unwrap()
            .join()
            .unwrap_or_else(|_| json!({"available":false,"error":"Device query failed"}))
    }
}
impl Drop for Query {
    fn drop(&mut self) {
        // Queries have bounded subprocess deadlines. Reap them on shell teardown.
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Source {
    key: &'static str,
    audio_refresh: super::AudioRefresh,
    epoch: u64,
    generation: u64,
    query: Option<Query>,
    subscription: Option<Subscription>,
    buffer: Vec<u8>,
    due: Option<Instant>,
    retry: Option<Instant>,
    backoff: u64,
    last: Option<(u64, Value)>,
}
impl Source {
    fn new(key: &'static str) -> Self {
        Self {
            key,
            audio_refresh: super::AudioRefresh::all(),
            epoch: 0,
            generation: 0,
            query: None,
            subscription: None,
            buffer: Vec::new(),
            due: None,
            retry: Some(Instant::now()),
            backoff: 1,
            last: None,
        }
    }
    fn emit(&mut self, value: Value) -> Result<()> {
        if self.last.as_ref() == Some(&(self.epoch, value.clone())) {
            return Ok(());
        }
        let epoch_key = format!("{}_epoch", self.key);
        let mut packet = json!({});
        packet[self.key] = value.clone();
        packet[epoch_key] = self.epoch.into();
        let mut out = std::io::stdout().lock();
        serde_json::to_writer(&mut out, &packet)?;
        out.write_all(b"\n")?;
        out.flush()?;
        self.last = Some((self.epoch, value));
        Ok(())
    }
    fn dirty(&mut self) {
        // Bound burst coalescing: continuous events cannot postpone forever.
        if self.subscription.is_some() {
            self.due
                .get_or_insert(Instant::now() + Duration::from_millis(35));
        }
    }
    fn disconnect(&mut self) -> Result<()> {
        self.generation = self.generation.wrapping_add(1);
        self.audio_refresh = super::AudioRefresh::all();
        self.subscription = None; // Reap only this owned process group.
        self.buffer.clear();
        self.due = None;
        self.retry = Some(Instant::now() + Duration::from_secs(self.backoff));
        self.backoff = (self.backoff * 2).min(8);
        self.emit(json!({"available":false,"error":"Event connection unavailable"}))
    }
    fn connect(&mut self) -> Result<()> {
        let args = if self.key == "audio" {
            ["pactl", "subscribe"]
        } else {
            ["nmcli", "monitor"]
        };
        match Subscription::open(&args.map(String::from)) {
            Ok(subscription) => {
                self.subscription = Some(subscription);
                self.retry = None;
                self.due = Some(Instant::now());
                Ok(())
            }
            Err(_) => self.disconnect(),
        }
    }
    fn events(&mut self) -> Result<()> {
        let result = self
            .subscription
            .as_mut()
            .unwrap()
            .read(Instant::now() + Duration::from_millis(1));
        match result {
            Ok(StreamRead::Data(bytes)) => {
                self.backoff = 1;
                self.buffer.extend(bytes);
                if self.buffer.len() > 65536 {
                    return self.disconnect();
                }
                while let Some(end) = self.buffer.iter().position(|b| *b == b'\n') {
                    let line: Vec<_> = self.buffer.drain(..=end).collect();
                    if relevant(self.key, &line) {
                        self.audio_refresh.event(&line);
                        self.dirty();
                    }
                }
                Ok(())
            }
            Ok(StreamRead::Timeout) => Ok(()),
            _ => self.disconnect(),
        }
    }
    fn start_query(&mut self) -> Result<()> {
        let (completion, mut wake) = UnixStream::pair()?;
        let key = self.key;
        let previous = self.last.as_ref().map(|(_, value)| value.clone());
        let refresh = std::mem::take(&mut self.audio_refresh);
        let worker = thread::Builder::new()
            .name(format!("control-{key}"))
            .spawn(move || {
                let value = if key == "audio" {
                    super::audio_refresh(previous.as_ref(), refresh)
                } else {
                    super::network()
                }
                .unwrap_or_else(|e| json!({"available":false,"error":e.to_string()}));
                let _ = wake.write_all(&[1]);
                value
            })?;
        self.query = Some(Query {
            completion,
            worker: Some(worker),
            epoch: self.epoch,
            generation: self.generation,
        });
        self.due = None;
        Ok(())
    }
    fn finish_query(&mut self) -> Result<()> {
        let query = self.query.take().unwrap();
        let current = query.epoch == self.epoch
            && query.generation == self.generation
            && self.subscription.is_some();
        let value = query.finish();
        if !current {
            self.dirty();
            return Ok(());
        }
        let available = value["available"] == true;
        self.emit(value)?;
        if available {
            self.backoff = 1;
        } else {
            // Retry unavailable domains even when their event stream stays quiet.
            self.audio_refresh = super::AudioRefresh::all();
            let delay = Duration::from_secs(self.backoff);
            self.due.get_or_insert(Instant::now() + delay);
            self.backoff = (self.backoff * 2).min(8);
        }
        Ok(())
    }
}
fn relevant(key: &str, bytes: &[u8]) -> bool {
    if key == "network" {
        return bytes.iter().any(|b| !b.is_ascii_whitespace());
    }
    [
        b" on sink ".as_slice(),
        b" on sink-input ",
        b" on source ",
        b" on server ",
        b" on card ",
    ]
    .iter()
    .any(|topic| bytes.windows(topic.len()).any(|part| part == *topic))
}
fn controls(buffer: &mut Vec<u8>, sources: &mut [Source; 2]) -> Result<bool> {
    loop {
        let mut bytes = [0; 8192];
        match std::io::stdin().read(&mut bytes) {
            Ok(0) => return Ok(false),
            Ok(count) => buffer.extend_from_slice(&bytes[..count]),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
        if buffer.len() > 65536 {
            return Err(invalid("Control Center watch input is too large"));
        }
        while let Some(end) = buffer.iter().position(|b| *b == b'\n') {
            let line: Vec<_> = buffer.drain(..=end).collect();
            let Ok(message) = serde_json::from_slice::<Value>(&line) else {
                continue;
            };
            for source in sources.iter_mut() {
                if let Some(epoch) = message[format!("{}_epoch", source.key)].as_u64()
                    && epoch > source.epoch
                {
                    source.epoch = epoch;
                    source.audio_refresh = super::AudioRefresh::all();
                    source.dirty();
                }
                if message["refresh"] == source.key || message["refresh"] == "all" {
                    source.audio_refresh = super::AudioRefresh::all();
                    source.dirty();
                }
            }
        }
    }
    Ok(true)
}
pub fn run() -> Result<()> {
    // This stdio protocol belongs to the shell. Never change terminal flags.
    // SAFETY: isatty/fcntl/signal operate on this process's standard descriptor.
    unsafe {
        if libc::isatty(0) == 1 {
            return Err(invalid("Control Center watch requires a stdin pipe"));
        }
        let flags = libc::fcntl(0, libc::F_GETFL);
        if flags < 0 || libc::fcntl(0, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        libc::signal(libc::SIGTERM, stop as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, stop as *const () as libc::sighandler_t);
    }
    STOP.store(false, Ordering::Relaxed);
    let mut sources = [Source::new("audio"), Source::new("network")];
    let mut input = Vec::new();
    let feedback = Feedback::optional();
    while !STOP.load(Ordering::Relaxed) {
        if !controls(&mut input, &mut sources)? {
            break;
        }
        for source in &mut sources {
            if source.retry.is_some_and(|at| at <= Instant::now()) {
                source.connect()?;
            }
        }
        let next = sources
            .iter()
            .flat_map(|s| [s.due.filter(|_| s.query.is_none()), s.retry])
            .flatten()
            .min();
        let timeout = next.map_or(-1, |at| {
            at.saturating_duration_since(Instant::now())
                .as_millis()
                .min(i32::MAX as u128) as i32
        });
        let mut fds = [
            libc::pollfd {
                fd: 0,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: sources[0]
                    .subscription
                    .as_ref()
                    .map_or(-1, AsRawFd::as_raw_fd),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: sources[1]
                    .subscription
                    .as_ref()
                    .map_or(-1, AsRawFd::as_raw_fd),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: feedback
                    .as_ref()
                    .map_or(-1, |server| server.listener.as_raw_fd()),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: sources[0]
                    .query
                    .as_ref()
                    .map_or(-1, |query| query.completion.as_raw_fd()),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: sources[1]
                    .query
                    .as_ref()
                    .map_or(-1, |query| query.completion.as_raw_fd()),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        // SAFETY: every subscribed descriptor stays owned throughout this poll.
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout) } < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e.into());
        }
        if !controls(&mut input, &mut sources)? {
            break;
        }
        if fds[3].revents != 0
            && let Some(server) = &feedback
        {
            server.serve(&mut std::io::stdout().lock())?;
        }
        for index in 0..2 {
            if fds[index + 1].revents != 0 && sources[index].subscription.is_some() {
                sources[index].events()?;
            }
        }
        for index in 0..2 {
            if fds[index + 4].revents != 0 && sources[index].query.is_some() {
                sources[index].finish_query()?;
            }
            if sources[index].query.is_none()
                && sources[index].due.is_some_and(|at| at <= Instant::now())
            {
                sources[index].start_query()?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Runtime(PathBuf);
    impl Runtime {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "foundation-volume-feedback-{}-{name}",
                std::process::id()
            ));
            crate::state::private_directory(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Runtime {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn feedback_emits_confirmed_values_before_acknowledgement() {
        let runtime = Runtime::new("delivery");
        let server = Feedback::bind(&runtime.0).unwrap();
        assert_eq!(fs::metadata(&server.path).unwrap().mode() & 0o777, 0o600);
        let mut client = UnixStream::connect(&server.path).unwrap();
        client
            .write_all(b"{\"version\":1,\"level\":47,\"muted\":true}\n")
            .unwrap();
        let mut out = Vec::new();
        server.serve(&mut out).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&out).unwrap(),
            json!({"volumeFeedback":{"level":47,"muted":true}})
        );
        let mut ack = String::new();
        client.read_to_string(&mut ack).unwrap();
        assert_eq!(ack, "{\"ok\":true}\n");
    }
    #[test]
    fn feedback_rejects_invalid_and_oversized_packets_without_emitting() {
        let runtime = Runtime::new("invalid");
        let server = Feedback::bind(&runtime.0).unwrap();
        for packet in [
            "{\"version\":2,\"level\":47,\"muted\":false}\n".to_owned(),
            "{\"version\":1,\"level\":101,\"muted\":false}\n".to_owned(),
            "{\"version\":1,\"level\":12.5,\"muted\":false}\n".to_owned(),
            "{\"version\":1,\"level\":10,\"muted\":0}\n".to_owned(),
            "{\"version\":1,\"level\":10,\"muted\":false,\"action\":\"other\"}\n".to_owned(),
            "x".repeat(129),
        ] {
            let mut client = UnixStream::connect(&server.path).unwrap();
            client.write_all(packet.as_bytes()).unwrap();
            let mut output = Vec::new();
            server.serve(&mut output).unwrap();
            assert!(output.is_empty(), "{packet}");
        }
    }
    #[test]
    fn feedback_preserves_an_active_owned_socket_without_our_lock() {
        let runtime = Runtime::new("foreign-active");
        let path = runtime.0.join("desktop-foundation-volume-feedback.sock");
        let foreign = UnixListener::bind(&path).unwrap();
        let original = fs::symlink_metadata(&path).unwrap();
        assert!(Feedback::bind(&runtime.0).is_err());
        assert_eq!(fs::symlink_metadata(&path).unwrap().ino(), original.ino());
        assert!(UnixStream::connect(&path).is_ok());
        drop(foreign);
    }

    #[test]
    fn feedback_owner_serializes_restart_and_preserves_foreign_paths() {
        let runtime = Runtime::new("ownership");
        let server = Feedback::bind(&runtime.0).unwrap();
        assert!(Feedback::bind(&runtime.0).is_err());
        let path = server.path.clone();
        drop(server);
        assert!(!path.exists());
        let stale = UnixListener::bind(&path).unwrap();
        drop(stale);
        let restarted = Feedback::bind(&runtime.0).unwrap();
        fs::remove_file(&path).unwrap();
        fs::write(&path, "preserve me").unwrap();
        drop(restarted);
        assert_eq!(fs::read_to_string(&path).unwrap(), "preserve me");
        assert!(Feedback::bind(&runtime.0).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "preserve me");
    }

    #[test]
    fn only_audio_state_events_trigger_queries() {
        for name in ["sink", "source", "sink-input", "server", "card"] {
            assert!(relevant(
                "audio",
                format!("Event 'change' on {name} #5\n").as_bytes()
            ));
        }
        assert!(!relevant("audio", b"Event 'new' on client #5\n"));
        assert!(!relevant("network", b" \n"));
        assert!(relevant("network", b"wlan0: disconnected\n"));
    }
}
