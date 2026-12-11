//! Shell-owned network subscription and a read-only native audio subscription.
//! Audio mutations and the persistent PulseAudio connection belong to audio_service.
use crate::{
    Result, invalid,
    process::{StreamRead, Subscription},
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    sync::atomic::{AtomicBool, Ordering},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn stop(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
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
        self.subscription = None; // Reap only this owned process group.
        self.buffer.clear();
        self.due = None;
        self.retry = Some(Instant::now() + Duration::from_secs(self.backoff));
        self.backoff = (self.backoff * 2).min(8);
        self.emit(json!({"available":false,"error":"Event connection unavailable"}))
    }
    fn connect(&mut self) -> Result<()> {
        let args = ["nmcli", "monitor"];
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
                    if line.iter().any(|b| !b.is_ascii_whitespace()) {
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
        let worker = thread::Builder::new()
            .name(format!("control-{key}"))
            .spawn(move || {
                let value = super::network()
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
            let delay = Duration::from_secs(self.backoff);
            self.due.get_or_insert(Instant::now() + delay);
            self.backoff = (self.backoff * 2).min(8);
        }
        Ok(())
    }
}

fn controls(buffer: &mut Vec<u8>, network: &mut Source, audio_epoch: &mut u64) -> Result<bool> {
    let mut bytes = [0; 8192];
    loop {
        match std::io::stdin().read(&mut bytes) {
            Ok(0) => return Ok(false),
            Ok(n) => buffer.extend_from_slice(&bytes[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };
        if buffer.len() > 65536 {
            return Err(invalid("Control Center watch input is too large"));
        }
        while let Some(end) = buffer.iter().position(|b| *b == b'\n') {
            let line: Vec<_> = buffer.drain(..=end).collect();
            let Ok(value) = serde_json::from_slice::<Value>(&line) else {
                continue;
            };
            if let Some(epoch) = value["audio_epoch"].as_u64() {
                *audio_epoch = (*audio_epoch).max(epoch);
            }
            if let Some(epoch) = value["network_epoch"].as_u64()
                && epoch > network.epoch
            {
                network.epoch = epoch;
                network.dirty();
            }
            if value["refresh"] == "network" || value["refresh"] == "all" {
                network.dirty();
            }
        }
    }
    Ok(true)
}
fn emit_audio(mut value: Value, epoch: u64) -> Result<()> {
    value["audio_epoch"] = epoch.into();
    let mut output = std::io::stdout().lock();
    serde_json::to_writer(&mut output, &value)?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}
pub fn run() -> Result<()> {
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
    let shortcuts = crate::shortcut_transport::Receiver::bind(crate::shortcut_transport::UI)?;
    let mut network = Source::new("network");
    let mut input = Vec::new();
    let mut audio_epoch = 0;
    let mut audio: Option<UnixStream> = None;
    let mut audio_buffer = Vec::new();
    let mut audio_retry = Instant::now();
    let mut audio_backoff = 1;
    while !STOP.load(Ordering::Relaxed) {
        if !controls(&mut input, &mut network, &mut audio_epoch)? {
            break;
        }
        if network.retry.is_some_and(|at| at <= Instant::now()) {
            network.connect()?;
        }
        if audio.is_none() && audio_retry <= Instant::now() {
            match crate::audio_service::client::subscribe() {
                Ok(stream) => {
                    stream.set_nonblocking(true)?;
                    audio = Some(stream);
                    audio_backoff = 1;
                }
                Err(_) => {
                    emit_audio(
                        json!({"audio":{"available":false,"error":"Audio connection unavailable"}}),
                        audio_epoch,
                    )?;
                    audio_retry = Instant::now() + Duration::from_secs(audio_backoff);
                    audio_backoff = (audio_backoff * 2).min(8);
                }
            }
        }
        let next = [
            network.due.filter(|_| network.query.is_none()),
            network.retry,
            audio.is_none().then_some(audio_retry),
        ]
        .into_iter()
        .flatten()
        .min();
        let timeout = next.map_or(-1, |at| {
            at.saturating_duration_since(Instant::now())
                .as_millis()
                .min(i32::MAX as u128) as i32
        });
        let fds = [
            libc::pollfd {
                fd: 0,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: network.subscription.as_ref().map_or(-1, AsRawFd::as_raw_fd),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: network
                    .query
                    .as_ref()
                    .map_or(-1, |q| q.completion.as_raw_fd()),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: audio.as_ref().map_or(-1, AsRawFd::as_raw_fd),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let mut fds = fds.to_vec();
        fds.push(libc::pollfd {
            fd: shortcuts.fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout) } < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e.into());
        }
        if !controls(&mut input, &mut network, &mut audio_epoch)? {
            break;
        }
        if fds[4].revents != 0 {
            for _ in 0..256 {
                let Some(bytes) = shortcuts.receive()? else {
                    break;
                };
                if let Ok(request) =
                    serde_json::from_slice::<crate::shortcut_transport::UiRequest>(&bytes)
                    && crate::shortcut_transport::ui_action(&request.action)
                {
                    let mut output = std::io::stdout().lock();
                    serde_json::to_writer(&mut output, &json!({"shortcutAction":request.action}))?;
                    output.write_all(b"\n")?;
                    output.flush()?;
                }
            }
        }
        if fds[1].revents != 0 && network.subscription.is_some() {
            network.events()?;
        }
        if fds[2].revents != 0 && network.query.is_some() {
            network.finish_query()?;
        }
        if network.query.is_none() && network.due.is_some_and(|at| at <= Instant::now()) {
            network.start_query()?;
        }
        if fds[3].revents != 0 {
            let mut disconnected = false;
            let mut bytes = [0; 16384];
            if let Some(stream) = &mut audio {
                loop {
                    match stream.read(&mut bytes) {
                        Ok(0) => {
                            disconnected = true;
                            break;
                        }
                        Ok(n) => {
                            audio_buffer.extend_from_slice(&bytes[..n]);
                            if audio_buffer.len() > 1024 * 1024 {
                                disconnected = true;
                                break;
                            }
                            while let Some(end) = audio_buffer.iter().position(|b| *b == b'\n') {
                                let line: Vec<_> = audio_buffer.drain(..=end).collect();
                                if let Ok(value) = serde_json::from_slice(&line) {
                                    emit_audio(value, audio_epoch)?;
                                }
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                        Err(_) => {
                            disconnected = true;
                            break;
                        }
                    }
                }
            }
            if disconnected {
                audio = None;
                audio_buffer.clear();
                audio_retry = Instant::now() + Duration::from_secs(1);
                emit_audio(
                    json!({"audio":{"available":false,"error":"Audio connection unavailable"}}),
                    audio_epoch,
                )?;
            }
        }
    }
    Ok(())
}
