//! One session-owned PulseAudio connection, also used with PipeWire-Pulse.
//! Key clients enqueue commands; only asynchronous audio completion drives the OSD.
pub mod client;
mod pulse;
use crate::{Result, invalid};
use libpulse_binding::{
    context::{
        State as ConnectionState,
        subscribe::{Facility, Operation},
    },
    volume::{ChannelVolumes, Volume},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, File},
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{FileTypeExt, MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn stop(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    Output,
    Input,
    Application,
}
impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Output => "output",
            Self::Input => "input",
            Self::Application => "application",
        }
    }
    fn bit(self) -> u8 {
        match self {
            Self::Output => 2,
            Self::Input => 4,
            Self::Application => 8,
        }
    }
}
#[derive(Clone)]
pub(super) struct Device {
    id: u32,
    name: String,
    description: String,
    label: String,
    serial: String,
    volume: ChannelVolumes,
    muted: bool,
}
impl Device {
    fn endpoint(
        id: u32,
        name: Option<&str>,
        description: Option<&str>,
        label: Option<&str>,
        volume: ChannelVolumes,
        muted: bool,
    ) -> Self {
        let name = name.unwrap_or("").to_owned();
        let description = description.unwrap_or(&name).to_owned();
        let label = label.unwrap_or(&description).to_owned();
        Self {
            id,
            name,
            description,
            label,
            serial: String::new(),
            volume,
            muted,
        }
    }
    fn percent(&self) -> u32 {
        ((self.volume.max().0 as f64 / Volume::NORMAL.0 as f64) * 100.0)
            .round_ties_even()
            .clamp(0.0, 100.0) as u32
    }
    fn data(&self) -> Value {
        json!({"id":self.id,"name":self.name,"description":self.description,"label":self.label,"serial":self.serial,"volume":self.percent(),"muted":self.muted})
    }
    fn same_identity(&self, other: &Self) -> bool {
        self.name == other.name
            && self.description == other.description
            && self.label == other.label
            && self.serial == other.serial
    }
}
type ResolvedRequest = (Kind, u32, Option<ChannelVolumes>, Option<bool>, bool);

pub(super) enum Event {
    StateChanged,
    Changed(Facility, Operation, u32),
    Server(String, String),
    Record(Kind, u64, Box<Device>),
    Complete(Kind),
    QueryFailed(Kind),
    Removed(Kind, u32),
    Applied(bool),
}
#[derive(Clone)]
pub(super) struct Notify {
    queue: Arc<Mutex<VecDeque<Event>>>,
    wake: Arc<UnixStream>,
}
impl Notify {
    fn push(&self, event: Event) {
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(event);
        let mut wake = &*self.wake;
        let _ = wake.write(&[1]); // An already readable wake socket also covers a full buffer.
    }
}
#[derive(Clone, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case", deny_unknown_fields)]
enum Request {
    Step {
        delta: i8,
    },
    StepConfirmed {
        delta: i8,
    },
    Volume {
        kind: String,
        percent: u32,
    },
    Mute {
        kind: String,
        enabled: bool,
    },
    StreamVolume {
        id: u32,
        serial: String,
        percent: u32,
    },
    Snapshot,
    Subscribe,
}
struct Command {
    request: Request,
    client: Option<u64>,
}
struct InFlight {
    command: Command,
    kind: Kind,
    id: u32,
    volume: Option<ChannelVolumes>,
    muted: Option<bool>,
    show: bool,
}
struct Message {
    key: Option<(Kind, u32)>,
    bytes: Vec<u8>,
    show: bool,
}
struct Client {
    id: u64,
    stream: UnixStream,
    input: Vec<u8>,
    output: VecDeque<Message>,
    offset: usize,
    subscribed: bool,
    received: bool,
    close_after_write: bool,
    closed: bool,
}
impl Client {
    fn queue(&mut self, value: &Value, key: Option<(Kind, u32)>) {
        if let Some(key) = key {
            // Never replace a partially written JSON frame. Coalesce only whole,
            // queued visual updates for the same object, preserving stream framing.
            let start = usize::from(self.offset != 0);
            if let Some(index) =
                (start..self.output.len()).find(|&i| self.output[i].key == Some(key))
            {
                let previous = self.output.remove(index).unwrap();
                let mut value = value.clone();
                if previous.show {
                    value["audioVolume"]["show"] = true.into();
                }
                // Append the replacement so revisions remain monotonic across objects.
                let mut bytes = serde_json::to_vec(&value).unwrap();
                bytes.push(b'\n');
                self.output.push_back(Message {
                    key: Some(key),
                    bytes,
                    show: value["audioVolume"]["show"] == true,
                });
                return;
            }
        }
        let mut bytes = serde_json::to_vec(value).unwrap();
        bytes.push(b'\n');
        self.output.push_back(Message {
            key,
            bytes,
            show: value["audioVolume"]["show"] == true,
        });
        if self.output.len() > 256 {
            self.closed = true;
        } // A stalled UI cannot block audio.
    }
    fn flush(&mut self) {
        while let Some(message) = self.output.front() {
            match self.stream.write(&message.bytes[self.offset..]) {
                Ok(0) => {
                    self.closed = true;
                    return;
                }
                Ok(n) => {
                    self.offset += n;
                    if self.offset == message.bytes.len() {
                        self.output.pop_front();
                        self.offset = 0;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    self.closed = true;
                    return;
                }
            }
        }
        if self.close_after_write {
            self.closed = true;
        }
    }
}
struct Model {
    devices: BTreeMap<(Kind, u32), Device>,
    default_output: String,
    default_input: String,
    initialized: u8,
    connected: bool,
    generation: u64,
    last_write: BTreeMap<(Kind, u32), u64>,
    commands: VecDeque<Command>,
    inflight: Option<InFlight>,
    clients: Vec<Client>,
    sequence: u64,
    session: String,
}
impl Model {
    fn new() -> Self {
        Self {
            devices: BTreeMap::new(),
            default_output: String::new(),
            default_input: String::new(),
            initialized: 0,
            connected: false,
            generation: 0,
            last_write: BTreeMap::new(),
            commands: VecDeque::new(),
            inflight: None,
            clients: Vec::new(),
            sequence: 0,
            session: format!(
                "{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ),
        }
    }
    fn ready(&self) -> bool {
        self.connected && self.initialized == 15
    }
    fn snapshot(&self) -> Value {
        if !self.ready() {
            return json!({"available":false,"error":"Audio connection unavailable"});
        }
        let rows = |kind| {
            self.devices
                .iter()
                .filter(|((k, _), d)| {
                    *k == kind && !(kind == Kind::Input && d.name.ends_with(".monitor"))
                })
                .take(if kind == Kind::Application { 256 } else { 1024 })
                .map(|(_, d)| d.data())
                .collect::<Vec<_>>()
        };
        json!({"available":true,"outputs":rows(Kind::Output),"inputs":rows(Kind::Input),"applications":rows(Kind::Application),"output":self.default_output,"input":self.default_input})
    }
    fn broadcast(&mut self, mut value: Value, key: Option<(Kind, u32)>) {
        self.sequence = self.sequence.wrapping_add(1);
        value["audio_revision"] = self.sequence.into();
        value["audio_session"] = self.session.clone().into();
        for client in &mut self.clients {
            if client.subscribed {
                client.queue(&value, key);
            }
        }
    }
    fn topology(&mut self) {
        self.broadcast(json!({"audio":self.snapshot()}), None);
    }
    fn delta(&mut self, kind: Kind, id: u32, show: bool) {
        if let Some(device) = self.devices.get(&(kind, id)) {
            self.broadcast(json!({"audioVolume":{"kind":kind.name(),"id":id,"name":device.name,"serial":device.serial,"level":device.percent(),"muted":device.muted,"show":show}}),Some((kind,id)));
        }
    }
    fn reply(&mut self, id: Option<u64>, mut value: Value) {
        value["audio_revision"] = self.sequence.into();
        value["audio_session"] = self.session.clone().into();
        if let Some(id) = id
            && let Some(client) = self.clients.iter_mut().find(|c| c.id == id)
        {
            client.queue(&value, None);
            client.close_after_write = true;
        }
    }
    fn record(&mut self, kind: Kind, generation: u64, mut device: Device) {
        let key = (kind, device.id);
        let previous = self.devices.get(&key);
        if generation < self.last_write.get(&key).copied().unwrap_or(0)
            && let Some(previous) = previous
        {
            device.volume = previous.volume;
            device.muted = previous.muted;
        }
        let topology = previous.is_none_or(|old| !old.same_identity(&device));
        let changed =
            previous.is_none_or(|old| old.volume != device.volume || old.muted != device.muted);
        let id = device.id;
        self.devices.insert(key, device);
        if self.ready() {
            if topology {
                self.topology();
            } else if changed {
                self.delta(kind, id, false);
            }
        }
    }
    fn selected(&self, kind: Kind) -> Option<&Device> {
        let name = if kind == Kind::Output {
            &self.default_output
        } else {
            &self.default_input
        };
        self.devices
            .iter()
            .find(|((k, _), d)| *k == kind && &d.name == name)
            .map(|(_, d)| d)
    }
    fn start_next(&mut self, pulse: &mut pulse::Pulse) {
        if !self.ready() || self.inflight.is_some() {
            return;
        }
        while let Some(command) = self.commands.pop_front() {
            if matches!(
                command.request,
                Request::Step { .. } | Request::StepConfirmed { .. }
            ) && self.selected(Kind::Output).is_none()
            {
                self.commands.push_front(command);
                break;
            }
            let resolved = self.resolve(&command.request);
            let (kind, id, volume, muted, show) = match resolved {
                Ok(value) => value,
                Err(error) => {
                    self.reply(command.client, json!({"error":error.to_string()}));
                    continue;
                }
            };
            if self.devices.get(&(kind, id)).is_some_and(|device| {
                volume.is_none_or(|value| value == device.volume)
                    && muted.is_none_or(|value| value == device.muted)
            }) {
                self.delta(kind, id, show);
                if command.client.is_some() {
                    self.reply(command.client, json!({"audio":self.snapshot()}));
                }
                continue;
            }
            self.generation = self.generation.wrapping_add(1);
            self.last_write.insert((kind, id), self.generation);
            self.inflight = Some(InFlight {
                command,
                kind,
                id,
                volume,
                muted,
                show,
            });
            if let Some(volume) = volume {
                pulse.volume(kind, id, volume);
            } else if let Some(muted) = muted {
                pulse.mute(kind, id, muted);
            }
            break;
        }
    }
    fn resolve(&self, request: &Request) -> Result<ResolvedRequest> {
        let (kind, device, percent, muted, show) = match request {
            Request::Step { delta } | Request::StepConfirmed { delta }
                if [-3, 3].contains(delta) =>
            {
                let device = self
                    .selected(Kind::Output)
                    .ok_or_else(|| invalid("No default audio output"))?;
                let value = (device.volume.max().0 as i64
                    + (*delta as i64 * Volume::NORMAL.0 as i64 / 100))
                    .clamp(0, Volume::NORMAL.0 as i64);
                let mut volume = device.volume;
                volume.scale(Volume(value as u32));
                return Ok((Kind::Output, device.id, Some(volume), None, true));
            }
            Request::Volume { kind, percent } => {
                let kind = parse_kind(kind)?;
                (kind, self.selected(kind), Some(*percent), None, false)
            }
            Request::Mute { kind, enabled } => {
                let kind = parse_kind(kind)?;
                (kind, self.selected(kind), None, Some(*enabled), false)
            }
            Request::StreamVolume {
                id,
                serial,
                percent,
            } => {
                let device = self
                    .devices
                    .get(&(Kind::Application, *id))
                    .filter(|d| &d.serial == serial && !serial.is_empty());
                (Kind::Application, device, Some(*percent), None, false)
            }
            _ => return Err(invalid("Invalid audio command")),
        };
        let device =
            device.ok_or_else(|| invalid("The selected audio object is no longer available"))?;
        let volume = if let Some(percent) = percent {
            if percent > 100 {
                return Err(invalid("Volume must be between 0 and 100"));
            }
            let mut volume = device.volume;
            volume.scale(Volume(
                (percent as u64 * Volume::NORMAL.0 as u64 / 100) as u32,
            ));
            Some(volume)
        } else {
            None
        };
        Ok((kind, device.id, volume, muted, show))
    }
    fn applied(&mut self, ok: bool) {
        let Some(inflight) = self.inflight.take() else {
            return;
        };
        if !ok {
            eprintln!("Audio server rejected a queued change");
            self.reply(
                inflight.command.client,
                json!({"error":"Audio server rejected the change"}),
            );
            return;
        }
        if let Some(device) = self.devices.get_mut(&(inflight.kind, inflight.id)) {
            if let Some(volume) = inflight.volume {
                device.volume = volume;
            }
            if let Some(muted) = inflight.muted {
                device.muted = muted;
            }
            self.delta(inflight.kind, inflight.id, inflight.show);
            if inflight.command.client.is_some() {
                self.reply(inflight.command.client, json!({"audio":self.snapshot()}));
            }
        } else {
            self.reply(
                inflight.command.client,
                json!({"error":"Audio object disappeared during the change"}),
            );
        }
    }
}
fn parse_kind(kind: &str) -> Result<Kind> {
    match kind {
        "output" => Ok(Kind::Output),
        "input" => Ok(Kind::Input),
        _ => Err(invalid("Expected output or input")),
    }
}

struct Listener {
    listener: UnixListener,
    path: std::path::PathBuf,
    identity: (u64, u64),
    _owner: File,
}
impl Listener {
    fn bind() -> Result<Self> {
        let path = client::path()?;
        let directory = fs::metadata(path.parent().unwrap())?;
        let uid = unsafe { libc::geteuid() };
        if !directory.is_dir() || directory.uid() != uid || directory.mode() & 0o077 != 0 {
            return Err(invalid("Audio requires a private runtime directory"));
        }
        // Startup ownership only. Key clients never acquire or publish files.
        let owner = crate::state::lock(&path.with_extension("owner"), Duration::from_secs(2))?;
        if let Ok(meta) = fs::symlink_metadata(&path) {
            if !meta.file_type().is_socket() || meta.uid() != uid {
                return Err(invalid("Audio socket path is not owned"));
            }
            match client::connect() {
                Ok(_) => return Err(invalid("Audio service is already running")),
                Err(error) => {
                    let stale = matches!(&error, crate::Error::Io(error) if matches!(error.kind(), std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound));
                    if !stale {
                        return Err(error);
                    }
                }
            }
            fs::remove_file(&path)?;
        }
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        let metadata = fs::metadata(&path)?;
        Ok(Self {
            listener,
            path,
            identity: (metadata.dev(), metadata.ino()),
            _owner: owner,
        })
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path)
            .is_ok_and(|m| m.file_type().is_socket() && (m.dev(), m.ino()) == self.identity)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}
fn peer(stream: &UnixStream) -> bool {
    let mut credentials = std::mem::MaybeUninit::<libc::ucred>::uninit();
    let mut size = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            credentials.as_mut_ptr().cast(),
            &mut size,
        ) == 0
            && size as usize == std::mem::size_of::<libc::ucred>()
            && credentials.assume_init().uid == libc::geteuid()
    }
}
pub fn run() -> Result<()> {
    unsafe {
        libc::signal(libc::SIGTERM, stop as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, stop as *const () as libc::sighandler_t);
    }
    STOP.store(false, Ordering::Relaxed);
    let listener = Listener::bind()?;
    let shortcuts = crate::shortcut_transport::Receiver::bind(crate::shortcut_transport::AUDIO)?;
    let (mut wake, notify_write) = UnixStream::pair()?;
    wake.set_nonblocking(true)?;
    notify_write.set_nonblocking(true)?;
    let notify = Notify {
        queue: Arc::new(Mutex::new(VecDeque::new())),
        wake: Arc::new(notify_write),
    };
    let mut audio = None;
    let mut retry = Instant::now();
    let mut backoff = 1;
    let mut model = Model::new();
    let mut next_client = 0;
    while !STOP.load(Ordering::Relaxed) {
        if audio.is_none() && Instant::now() >= retry {
            match pulse::Pulse::connect(notify.clone()) {
                Ok(connection) => audio = Some(connection),
                Err(error) => {
                    eprintln!("Audio connection: {error}");
                    retry = Instant::now() + Duration::from_secs(backoff);
                    backoff = (backoff * 2).min(8);
                }
            }
        }
        let mut fds = vec![
            libc::pollfd {
                fd: listener.listener.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: wake.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        fds.push(libc::pollfd {
            fd: shortcuts.fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        for client in &model.clients {
            fds.push(libc::pollfd {
                fd: client.stream.as_raw_fd(),
                events: libc::POLLIN
                    | if client.output.is_empty() {
                        0
                    } else {
                        libc::POLLOUT
                    },
                revents: 0,
            });
        }
        let timeout = if audio.is_none() {
            retry
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(i32::MAX as u128) as i32
        } else {
            -1
        };
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout) } < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error.into());
        }
        if fds[0].revents != 0 {
            for _ in 0..64 {
                match listener.listener.accept() {
                    Ok((stream, _)) => {
                        if !peer(&stream) {
                            continue;
                        }
                        stream.set_nonblocking(true)?;
                        next_client += 1;
                        model.clients.push(Client {
                            id: next_client,
                            stream,
                            input: Vec::new(),
                            output: VecDeque::new(),
                            offset: 0,
                            subscribed: false,
                            received: false,
                            close_after_write: false,
                            closed: false,
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(e) => return Err(e.into()),
                }
            }
        }
        if fds[2].revents != 0 {
            for _ in 0..256 {
                let Some(bytes) = shortcuts.receive()? else {
                    break;
                };
                if let Ok(request @ Request::Step { delta: -3 | 3 }) =
                    serde_json::from_slice::<Request>(&bytes)
                {
                    model.commands.push_back(Command {
                        request,
                        client: None,
                    });
                }
            }
        }
        let events = if fds[1].revents != 0 {
            let mut bytes = [0; 512];
            while wake.read(&mut bytes).is_ok_and(|n| n > 0) {}
            notify
                .queue
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .drain(..)
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        for event in events {
            let Some(connection) = audio.as_mut() else {
                continue;
            };
            match event {
                Event::StateChanged => {
                    match connection.state() {
                        ConnectionState::Ready if !model.connected => {
                            model.connected = true;
                            model.initialized = 0;
                            model.devices.clear();
                            connection.subscribe();
                            connection.server();
                            for kind in [Kind::Output, Kind::Input, Kind::Application] {
                                connection.query(kind, None, model.generation);
                            }
                        }
                        ConnectionState::Failed | ConnectionState::Terminated => {
                            model.connected = false;
                            model.initialized = 0;
                            model.topology();
                            if let Some(inflight) = model.inflight.take() {
                                model.reply(inflight.command.client,json!({"error":"Audio connection interrupted before confirmation"}));
                            }
                            audio = None;
                            retry = Instant::now() + Duration::from_secs(backoff);
                            backoff = (backoff * 2).min(8);
                        }
                        _ => {}
                    }
                }
                Event::Server(output, input) => {
                    let changed = model.default_output != output || model.default_input != input;
                    model.default_output = output;
                    model.default_input = input;
                    model.initialized |= 1;
                    if model.ready() && changed {
                        model.topology();
                    }
                }
                Event::Record(kind, generation, device) => model.record(kind, generation, *device),
                Event::Complete(kind) => {
                    let ready = model.ready();
                    model.initialized |= kind.bit();
                    if !ready && model.ready() {
                        backoff = 1;
                        eprintln!(
                            "Native audio ready: outputs, inputs and playback streams subscribed"
                        );
                        model.topology();
                    }
                }
                Event::QueryFailed(kind) => {
                    if !model.ready() {
                        eprintln!("Initial audio query failed: {kind:?}");
                        model.connected = false;
                        model.topology();
                        audio = None;
                        retry = Instant::now() + Duration::from_secs(1);
                    }
                }
                Event::Removed(kind, index) => {
                    if model.devices.remove(&(kind, index)).is_some() && model.ready() {
                        model.topology();
                    }
                }
                Event::Changed(facility, operation, index) => {
                    if let Some(kind) = pulse::changed_kind(facility) {
                        if pulse::removed(operation) {
                            if model.devices.remove(&(kind, index)).is_some() {
                                model.topology();
                            }
                            connection.server();
                        } else {
                            connection.query(kind, Some(index), model.generation);
                        }
                    } else if facility == Facility::Server {
                        connection.server();
                    }
                }
                Event::Applied(ok) => model.applied(ok),
            }
        }
        let mut requests = Vec::new();
        for (index, client) in model.clients.iter_mut().enumerate() {
            if fds.get(index + 3).is_some_and(|fd| fd.revents != 0) || !client.received {
                let mut bytes = [0; 4096];
                loop {
                    match client.stream.read(&mut bytes) {
                        Ok(0) => {
                            if client.subscribed || !client.received {
                                client.closed = true;
                            }
                            break;
                        }
                        Ok(n) => {
                            client.input.extend_from_slice(&bytes[..n]);
                            if client.input.len() > 4096 {
                                client.closed = true;
                                break;
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                        Err(_) => {
                            client.closed = true;
                            break;
                        }
                    }
                }
                if !client.received
                    && let Some(end) = client.input.iter().position(|b| *b == b'\n')
                {
                    match serde_json::from_slice::<Request>(&client.input[..end]) {
                        Ok(request) => requests.push((client.id, request)),
                        Err(_) => client.closed = true,
                    };
                    client.received = true;
                    client.input.clear();
                }
            }
        }
        for (id, request) in requests {
            match request {
                Request::Subscribe => {
                    let snapshot = model.snapshot();
                    if let Some(client) = model.clients.iter_mut().find(|c| c.id == id) {
                        client.subscribed = true;
                        client.queue(&json!({"audio":snapshot,"audio_revision":model.sequence,"audio_session":model.session}),None);
                    }
                }
                Request::Snapshot => model.reply(Some(id), json!({"audio":model.snapshot()})),
                Request::Step { .. } => {
                    model.commands.push_back(Command {
                        request,
                        client: None,
                    });
                    if let Some(client) = model.clients.iter_mut().find(|c| c.id == id) {
                        client.closed = true;
                    }
                }
                _ => model.commands.push_back(Command {
                    request,
                    client: Some(id),
                }),
            }
        }
        if let Some(connection) = &mut audio {
            model.start_next(connection);
        }
        for client in &mut model.clients {
            client.flush();
        }
        model.clients.retain(|client| !client.closed);
    }
    Ok(())
}
pub fn snapshot() -> Result<Value> {
    Ok(client::request(&json!({"op":"snapshot"}))?["audio"].clone())
}
pub fn action(args: &[String]) -> Result<()> {
    let value = match args {
        [op, kind, value] if op == "volume" => {
            json!({"op":"volume","kind":kind,"percent":value.parse::<u32>().map_err(|_|invalid("Invalid volume"))?})
        }
        [op, kind, value] if op == "mute" => {
            json!({"op":"mute","kind":kind,"enabled":match value.as_str(){"on"=>true,"off"=>false,_=>return Err(invalid("Expected on or off"))}})
        }
        [op, id, serial, value] if op == "stream-volume" => {
            json!({"op":"stream-volume","id":id.parse::<u32>().map_err(|_|invalid("Invalid stream"))?,"serial":serial,"percent":value.parse::<u32>().map_err(|_|invalid("Invalid volume"))?})
        }
        _ => return Err(invalid("Invalid audio action")),
    };
    client::request(&value)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn friendly_port_label_preserves_device_identity() {
        let device = Device::endpoint(
            1,
            Some("alsa_output.card"),
            Some("Hardware Digital Stereo"),
            Some("Digital Output (S/PDIF)"),
            ChannelVolumes::default(),
            false,
        );
        assert_eq!(device.data()["name"], "alsa_output.card");
        assert_eq!(device.data()["description"], "Hardware Digital Stereo");
        assert_eq!(device.data()["label"], "Digital Output (S/PDIF)");
        let fallback = Device::endpoint(
            1,
            Some("alsa_output.card"),
            Some("Hardware Digital Stereo"),
            None,
            ChannelVolumes::default(),
            false,
        );
        assert_eq!(fallback.data()["label"], "Hardware Digital Stereo");
    }
}
