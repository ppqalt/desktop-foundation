// SPDX-License-Identifier: AGPL-3.0-only
mod input;
mod preferences;
mod protocol;
mod settings;
mod transport;
#[allow(dead_code)]
mod upstream {
    pub mod models;
}
use bluer::Address;
use futures::StreamExt;
use serde_json::{Value, json};
use std::{
    error::Error,
    future::Future,
    io::{self, Write},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    time::{Duration, Instant, timeout, timeout_at},
};
type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;
const UUID: &str = transport::UUID;
#[derive(Debug)]
enum UnsupportedControls {
    MissingService,
    UnknownModel,
}
impl std::fmt::Display for UnsupportedControls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::MissingService => "Device does not advertise Nothing controls",
            Self::UnknownModel => {
                "Unrecognized Nothing/CMF model; generic Bluetooth remains available"
            }
        })
    }
}
impl Error for UnsupportedControls {}
fn emit(value: Value) {
    println!("{value}");
    let _ = io::stdout().flush();
}
trait Transport: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Transport for T {}
struct Ear {
    socket: Box<dyn Transport>,
    buffer: Vec<u8>,
    id: u8,
    state: Value,
    battery_at: Option<Instant>,
}
impl Ear {
    fn update(&mut self, packet: &protocol::Packet) {
        if let Some((key, value)) = settings::decode(packet.command, &packet.payload) {
            if key == "battery" {
                self.battery_at = Some(Instant::now());
            }
            self.state[key] = value;
            emit(json!({"event":"state","state":self.state}));
        }
    }
    async fn send(&mut self, command: u16, payload: &[u8]) -> Result<u8> {
        self.id = self.id % 250 + 1;
        timeout(
            Duration::from_secs(3),
            self.socket
                .write_all(&protocol::encode(command, self.id, payload)),
        )
        .await
        .map_err(|_| {
            transport::Failure::new(
                "write_timeout",
                "Control socket did not accept a command within three seconds",
                true,
            )
        })?
        .map_err(|error| transport::Failure::new("channel_io", error.to_string(), true))?;
        Ok(self.id)
    }
    async fn next(&mut self) -> Result<protocol::Packet> {
        loop {
            if let Some(packet) = protocol::parse(&mut self.buffer) {
                return Ok(packet);
            }
            let mut bytes = [0; 4096];
            let n =
                self.socket.read(&mut bytes).await.map_err(|error| {
                    transport::Failure::new("channel_io", error.to_string(), true)
                })?;
            if n == 0 {
                return Err(transport::Failure::new(
                    "channel_eof",
                    "Earbuds closed the control socket",
                    true,
                )
                .into());
            }
            self.buffer.extend_from_slice(&bytes[..n]);
        }
    }
    async fn query(&mut self, command: u16, responses: &[u16]) -> Result<Vec<u8>> {
        let id = self.send(command, &[]).await?;
        let end = Instant::now() + Duration::from_secs(2);
        loop {
            let packet = timeout_at(end, self.next()).await.map_err(|_| {
                transport::Failure::new(
                    "command_timeout",
                    "Earbuds did not respond within two seconds",
                    false,
                )
            })??;
            let unsolicited = packet.command & 0xf000 == 0xe000;
            // A delayed response from an expired request must not overwrite
            // current settings or confirm a subsequent command.
            if !unsolicited && (packet.id != id || !responses.contains(&packet.command)) {
                continue;
            }
            let matching = responses.contains(&packet.command);
            if matching
                && packet.command != 0x4006
                && settings::decode(packet.command, &packet.payload).is_none()
            {
                return Err(transport::Failure::new(
                    "invalid_response",
                    format!(
                        "Device returned an invalid payload for command {:04x}",
                        packet.command
                    ),
                    false,
                )
                .into());
            }
            self.update(&packet);
            if matching {
                return Ok(packet.payload);
            }
        }
    }
    async fn change(
        &mut self,
        set: u16,
        payload: &[u8],
        get: u16,
        response: u16,
        key: &str,
        wanted: Value,
    ) -> Result<()> {
        self.send(set, payload).await?;
        let responses = if response == 0x401e {
            vec![0x401e, 0xe003]
        } else {
            vec![response]
        };
        let p = match self.query(get, &responses).await {
            Ok(p) => p,
            Err(error) => {
                self.state[key] = Value::Null;
                emit(json!({"event":"state","state":self.state}));
                return Err(error);
            }
        };
        let (_, actual) = settings::decode(response, &p).ok_or("Invalid setting readback")?;
        if actual != wanted {
            return Err(format!("Device did not confirm {key}; actual state retained").into());
        }
        Ok(())
    }
    async fn synchronize_sound(&mut self) -> Result<()> {
        for (get, response, key) in [
            (0xc01e, 0x401e, "anc"),
            (0xc01f, 0x401f, "eq"),
            (0xc050, 0x4050, "listening"),
            (0xc04e, 0x404e, "bass"),
            (0xc044, 0x4044, "customEq"),
            (0xc04c, 0x404c, "advanced"),
            (0xc04f, 0x404f, "spatial"),
            (0xc05a, 0x405a, "personal"),
        ] {
            if !self.state[key].is_null() {
                let replies = if get == 0xc01e {
                    vec![response, 0xe003]
                } else {
                    vec![response]
                };
                if let Err(error) = self.query(get, &replies).await {
                    if error
                        .downcast_ref::<transport::Failure>()
                        .is_some_and(|f| f.retryable)
                    {
                        return Err(error);
                    }
                    self.state[key] = Value::Null;
                    emit(json!({"event":"state","state":self.state}));
                }
            }
        }
        Ok(())
    }
    async fn action(&mut self, v: Value) -> Result<()> {
        let key = v["setting"].as_str().ok_or("Missing setting")?;
        if self.state[key].is_null() {
            return Err("Setting not available on this device".into());
        }
        match key {
            "anc" => {
                let mode = v["value"]
                    .as_u64()
                    .filter(|m| [1, 2, 3, 4, 5, 7].contains(m))
                    .ok_or("Invalid mode")? as u8;
                self.change(0xf00f, &[1, mode, 0], 0xc01e, 0x401e, key, json!(mode))
                    .await
            }
            "eq" => {
                let mode = v["value"]
                    .as_u64()
                    .filter(|m| [0, 1, 2, 3, 5].contains(m))
                    .ok_or("Invalid EQ")? as u8;
                self.change(0xf010, &[mode, 0], 0xc01f, 0x401f, key, json!(mode))
                    .await
            }
            "listening" => {
                let mode = v["value"]
                    .as_u64()
                    .filter(|m| *m <= 6)
                    .ok_or("Invalid preset")? as u8;
                self.change(0xf01d, &[mode, 0], 0xc050, 0x4050, key, json!(mode))
                    .await
            }
            "inEar" => {
                let value = v["value"].as_bool().ok_or("Invalid toggle")?;
                self.change(
                    0xf004,
                    &[1, 1, u8::from(value)],
                    0xc00e,
                    0x400e,
                    key,
                    json!(value),
                )
                .await
            }
            "latency" => {
                let value = v["value"].as_bool().ok_or("Invalid toggle")?;
                self.change(
                    0xf040,
                    &[if value { 1 } else { 2 }, 0],
                    0xc041,
                    0x4041,
                    key,
                    json!(value),
                )
                .await
            }
            "dual" | "personal" | "superMic" | "autoTransparency" => {
                let value = v["value"].as_bool().ok_or("Invalid toggle")?;
                let (set, get, response) = match key {
                    "dual" => (0xf01a, 0xc027, 0x4027),
                    "personal" => (0xf05c, 0xc05a, 0x405a),
                    "superMic" => (0xf05f, 0xc05e, 0x405e),
                    _ => (0xf060, 0xc05f, 0x405f),
                };
                self.change(set, &[u8::from(value)], get, response, key, json!(value))
                    .await
            }
            "spatial" => {
                let value = v["value"]
                    .as_u64()
                    .filter(|n| *n <= 1)
                    .ok_or("Invalid spatial mode")? as u8;
                self.change(0xf052, &[value, 0], 0xc04f, 0x404f, key, json!(value))
                    .await
            }
            "quality" => {
                let value = v["value"]
                    .as_u64()
                    .filter(|n| [0, 2].contains(n))
                    .ok_or("Invalid audio quality")? as u8;
                if self.state[key] == json!(value) {
                    return Ok(());
                }
                self.send(0xf01c, &[value]).await?;
                self.state[key] = Value::Null;
                emit(
                    json!({"event":"restart","message":"Earbuds restarting for audio quality. Reconnect, then reopen Bluetooth to verify the new setting."}),
                );
                Ok(())
            }
            "bass" => {
                let enabled = v["value"]["enabled"].as_bool().ok_or("Invalid toggle")?;
                let level = v["value"]["level"]
                    .as_u64()
                    .filter(|n| (1..=5).contains(n))
                    .ok_or("Invalid bass level")? as u8;
                self.change(
                    0xf051,
                    &[u8::from(enabled), level * 2],
                    0xc04e,
                    0x404e,
                    key,
                    json!({"enabled":enabled,"level":level}),
                )
                .await
            }
            "customEq" => {
                let values = v["value"]
                    .as_array()
                    .filter(|b| b.len() == 3)
                    .ok_or("Three bands required")?;
                let bands: Vec<f32> = values
                    .iter()
                    .map(|n| {
                        n.as_f64()
                            .filter(|n| (-6.0..=6.0).contains(n))
                            .map(|n| n as f32)
                            .ok_or("Invalid band")
                    })
                    .collect::<std::result::Result<_, _>>()?;
                self.change(
                    0xf041,
                    &settings::custom_eq(&bands),
                    0xc044,
                    0x4044,
                    key,
                    json!(bands),
                )
                .await
            }
            "gestures" => {
                let slot = v["slot"].as_u64().ok_or("Missing slot")? as usize;
                let old = self.state[key]
                    .get(slot)
                    .ok_or("Unknown gesture slot")?
                    .clone();
                let action = v["value"]
                    .as_u64()
                    .filter(|a| [1, 8, 9, 10, 11, 18, 19, 20, 21, 22].contains(a))
                    .ok_or("Unsupported gesture action")? as u8;
                let kind = old["kind"].as_u64().ok_or("Invalid gesture type")?;
                let device = old["device"]
                    .as_u64()
                    .filter(|d| [2, 3].contains(d))
                    .ok_or("Invalid gesture device")? as u8;
                let common = old["common"]
                    .as_u64()
                    .and_then(|n| u8::try_from(n).ok())
                    .ok_or("Invalid gesture metadata")?;
                let safe = match kind {
                    2 | 3 => [8, 9, 11].contains(&action),
                    7 => [10, 11, 18, 19, 20, 21, 22].contains(&action),
                    9 => [1, 10, 11, 18, 19, 20, 21, 22].contains(&action),
                    _ => false,
                };
                if !safe {
                    return Err("Unsupported gesture configuration".into());
                }
                let mut wanted = self.state[key].clone();
                wanted[slot]["action"] = json!(action);
                self.change(
                    0xf003,
                    &[1, device, common, kind as u8, action],
                    0xc018,
                    0x4018,
                    key,
                    wanted,
                )
                .await
            }
            _ => Err("Unknown setting".into()),
        }
    }
}
/// Commands remain serialized by the single Ear borrow, but disconnection and
/// shutdown still preempt a long probe/fit test. No detached worker can write a
/// stale command after the profile has been replaced.
async fn interruptible<F, T, E>(
    operation: F,
    terminate: &mut tokio::signal::unix::Signal,
    events: &mut E,
    closed: &mut transport::Closed,
) -> Result<T>
where
    F: Future<Output = Result<T>>,
    E: futures::Stream<Item = bluer::DeviceEvent> + Unpin,
{
    tokio::pin!(operation);
    loop {
        tokio::select! {
            biased;
            _ = terminate.recv() => return Err(transport::Failure::new("cancelled", "Control operation cancelled", false).into()),
            _ = &mut *closed => return Err(transport::Failure::new("profile_disconnected", "BlueZ released the control profile", true).into()),
            event = events.next() => match event {
                Some(bluer::DeviceEvent::PropertyChanged(bluer::DeviceProperty::Connected(false))) => return Err(transport::Failure::new("device_disconnected", "Bluetooth device disconnected; saved PC settings will be restored on reconnection", false).into()),
                None => return Err(transport::Failure::new("bluez_events_closed", "BlueZ device event stream closed", true).into()),
                _ => (),
            },
            result = &mut operation => return result,
        }
    }
}
async fn run() -> Result<()> {
    let battery_only = std::env::args().nth(1).as_deref() == Some("--battery");
    let restore_only = std::env::args().nth(1).as_deref() == Some("--restore");
    let path = std::env::args()
        .nth(if battery_only || restore_only { 2 } else { 1 })
        .ok_or("Usage: foundation-nothing [--battery|--restore] /org/bluez/hciN/dev_XX...")?;
    if path == "--discover" {
        let session = bluer::Session::new().await?;
        let uuid = uuid::Uuid::parse_str(UUID)?;
        let mut paths = vec![];
        let mut errors = vec![];
        for name in session.adapter_names().await? {
            let adapter = session.adapter(&name)?;
            for address in adapter.device_addresses().await? {
                let device = adapter.device(address)?;
                let path = format!(
                    "/org/bluez/{name}/dev_{}",
                    address.to_string().replace(':', "_")
                );
                // A disappearing unrelated device must not hide valid controls.
                let eligible: Result<bool> = async {
                    Ok((device.is_connected().await?
                        || device.is_paired().await?
                        || device.is_trusted().await?)
                        && device.uuids().await?.unwrap_or_default().contains(&uuid))
                }
                .await;
                match eligible {
                    Ok(true) => paths.push(path),
                    Ok(false) => {}
                    Err(error) => errors.push(json!({"path":path,"message":error.to_string()})),
                }
            }
        }
        emit(json!({"devices":paths,"errors":errors}));
        return Ok(());
    }
    let parts: Vec<_> = path.split('/').collect();
    if parts.len() != 5
        || parts[..3] != ["", "org", "bluez"]
        || !parts[3].starts_with("hci")
        || !parts[4].starts_with("dev_")
    {
        return Err("Invalid BlueZ device path".into());
    }
    let address: Address = parts[4][4..].replace('_', ":").parse()?;
    let mut saved = match preferences::SavedPreferences::load(&address.to_string()) {
        Ok(saved) => Some(saved),
        Err(error) => {
            if restore_only {
                return Err(error.into());
            }
            emit(
                json!({"event":"warning","code":"preferences_unavailable","message":error.to_string()}),
            );
            None
        }
    };
    if restore_only && saved.as_ref().is_none_or(|saved| saved.is_empty()) {
        emit(
            json!({"event":"restored","success":true,"changed":0,"message":"No PC earbud preferences have been saved"}),
        );
        return Ok(());
    }
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let _ownership = tokio::select! {
        _ = terminate.recv() => return Ok(()),
        result = transport::Ownership::acquire_bounded(&address) => result?,
    };
    // A popup may have saved a newer choice while this reconnect helper waited
    // for ownership. Re-read only after exclusion, before deciding what to apply.
    if saved.is_some() {
        saved = match preferences::SavedPreferences::load(&address.to_string()) {
            Ok(saved) => Some(saved),
            Err(error) => {
                if restore_only {
                    return Err(error.into());
                }
                emit(
                    json!({"event":"warning","code":"preferences_unavailable","message":error.to_string()}),
                );
                None
            }
        };
    }
    // One session lifetime owns the channel; at most two fresh registrations
    // follow transient transport failures. User commands are never replayed.
    for recovery in 0..=2 {
        let result = run_connected(
            parts[3],
            address,
            battery_only,
            restore_only,
            &mut saved,
            &mut terminate,
        )
        .await;
        match result {
            Ok(()) => return Ok(()),
            Err(error) => {
                let failure = error.downcast_ref::<transport::Failure>();
                if failure.is_some_and(|f| f.code == "cancelled") {
                    return Ok(());
                }
                if recovery == 2 || !failure.is_some_and(|f| f.retryable) {
                    return Err(error);
                }
                emit(
                    json!({"event":"recovering","attempt":recovery+1,"maximum":2,"code":failure.map(|f|f.code),"message":error.to_string(),"state":{}}),
                );
                tokio::select! {
                    _ = terminate.recv() => return Ok(()),
                    _ = tokio::time::sleep(Duration::from_millis(250 * (recovery+1))) => (),
                }
            }
        }
    }
    Err("Control channel recovery exhausted".into())
}

async fn run_connected(
    adapter_name: &str,
    address: Address,
    battery_only: bool,
    restore_only: bool,
    saved: &mut Option<preferences::SavedPreferences>,
    terminate: &mut tokio::signal::unix::Signal,
) -> Result<()> {
    let session = bluer::Session::new()
        .await
        .map_err(transport::Failure::from_bluez)?;
    let adapter = session.adapter(adapter_name)?;
    let device = adapter.device(address)?;
    if !device
        .is_connected()
        .await
        .map_err(transport::Failure::from_bluez)?
    {
        return Err(transport::Failure::new(
            "device_disconnected",
            "Connect the earbuds first; saved PC settings are retained for reconnection",
            false,
        )
        .into());
    }
    let uuid = uuid::Uuid::parse_str(UUID)?;
    if !device
        .uuids()
        .await
        .map_err(transport::Failure::from_bluez)?
        .unwrap_or_default()
        .contains(&uuid)
    {
        return Err(UnsupportedControls::MissingService.into());
    }
    let mut events = device
        .events()
        .await
        .map_err(transport::Failure::from_bluez)?;
    let channel = tokio::select! {
        _ = terminate.recv() => return Err(transport::Failure::new("cancelled", "Control operation cancelled", false).into()),
        result = transport::connect(&session, &device, address) => result?,
    };
    let transport::Channel {
        stream: socket,
        mut closed,
        attempts,
        _profile: profile,
    } = channel;
    emit(json!({"event":"channel","connected":true,"attempts":attempts}));
    let mut ear = Ear {
        socket: Box::new(socket),
        buffer: vec![],
        id: 0,
        state: json!({}),
        battery_at: None,
    };
    let serial = interruptible(
        ear.query(0xc006, &[0x4006]),
        terminate,
        &mut events,
        &mut closed,
    )
    .await
    .map_err(|error| {
        if error
            .downcast_ref::<transport::Failure>()
            .is_some_and(|f| f.code == "command_timeout")
        {
            Box::new(transport::Failure::new(
                "identification_timeout",
                "Control channel connected but earbuds did not identify themselves",
                true,
            )) as Box<dyn Error + Send + Sync>
        } else {
            error
        }
    })?;
    let model = settings::identify(&serial).ok_or(UnsupportedControls::UnknownModel)?;
    ear.state["model"] = json!(model.name);
    ear.state["modelCode"] = json!(model.base.as_str());
    emit(json!({"event":"identified","state":ear.state}));
    if battery_only {
        interruptible(
            ear.query(0xc007, &[0x4007, 0xe001]),
            terminate,
            &mut events,
            &mut closed,
        )
        .await?;
        emit(json!({"event":"battery","state":ear.state}));
        return Ok(());
    }
    let mut requests = vec![
        (0xc007, 0x4007),
        (0xc042, 0x4042),
        (0xc041, 0x4041),
        (0xc018, 0x4018),
    ];
    if model.anc_capable {
        requests.push((0xc01e, 0x401e));
    }
    requests.push(if model.base.supports_listening_modes() {
        (0xc050, 0x4050)
    } else {
        (0xc01f, 0x401f)
    });
    if model.base.supports_in_ear_detection() {
        requests.push((0xc00e, 0x400e));
    }
    if model.base.supports_enhanced_bass() {
        requests.push((0xc04e, 0x404e));
    }
    if model.base.supports_custom_eq() {
        requests.push((0xc044, 0x4044));
    }
    // Newer ear (web) read/write pairs, gated to the validated Ear (3) model.
    if model.base.as_str() == "B173" {
        requests.extend([
            (0xc027, 0x4027),
            (0xc029, 0x4029),
            (0xc05a, 0x405a),
            (0xc05e, 0x405e),
            (0xc05f, 0x405f),
            (0xc04f, 0x404f),
        ]);
        ear.state["fitAvailable"] = json!(true);
    }
    // The references only expose advanced-EQ enabled state, not a reliable band codec.
    requests.push((0xc04c, 0x404c));
    if restore_only {
        let required = saved
            .as_ref()
            .map(|saved| saved.required_settings())
            .unwrap_or_default();
        let sound = required.iter().any(|key| {
            ["eq", "listening", "bass", "customEq", "spatial", "personal"].contains(key)
        });
        // Reconnection maintenance reads owned settings and sound dependencies,
        // avoiding firmware/battery/gesture probes for a latency-only preference.
        requests.retain(|(_, response)| {
            let key = match response {
                0x4041 => "latency",
                0x4018 => "gestures",
                0x401e => "anc",
                0x4050 => "listening",
                0x401f => "eq",
                0x400e => "inEar",
                0x404e => "bass",
                0x4044 => "customEq",
                0x4027 => "dual",
                0x405a => "personal",
                0x405e => "superMic",
                0x405f => "autoTransparency",
                0x404f => "spatial",
                _ => "",
            };
            required.contains(&key)
                || sound
                    && ["eq", "listening", "bass", "customEq", "spatial", "personal"].contains(&key)
        });
    }
    // Optional feature probes share a total budget. Missing responses must not
    // outlive the UI startup deadline or discard controls already read correctly.
    interruptible(async { match timeout(Duration::from_secs(30), async {
        for (get, response) in requests {
            let responses = match get {
                0xc007 => vec![0x4007, 0xe001],
                0xc01e => vec![0x401e, 0xe003],
                _ => vec![response],
            };
            if let Err(e) = ear.query(get, &responses).await {
                if e.downcast_ref::<transport::Failure>().is_some_and(|f| f.retryable) { return Err(e); }
                emit(json!({"event":"unavailable","command":get,"reason":e.to_string()}));
            }
        }
        Ok(())
    })
    .await
    {
        Ok(result) => result,
        Err(_) => { emit(
            json!({"event":"unavailable","reason":"Some controls did not respond before the initialization deadline. Reopen Controls to retry."}),
        ); Ok(()) }
    } }, terminate, &mut events, &mut closed).await?;
    let mut restored = 0;
    let mut restore_errors = 0;
    if let Some(saved) = saved.as_ref() {
        for key in saved.required_settings() {
            if ear.state[key].is_null() {
                restore_errors += 1;
                emit(
                    json!({"event":"warning","code":"restore_readback_unavailable","setting":key,"message":"Saved PC setting was retained because the device did not provide a usable readback"}),
                );
            }
        }
        match saved.restore_commands(model.base.as_str(), &ear.state) {
            Ok(commands) => {
                let result = interruptible(async {
                    timeout(Duration::from_secs(25), async {
                        let mut sound_changed = false;
                        for command in commands {
                            let sound = ["eq","listening","bass","customEq","spatial","personal"].contains(&command["setting"].as_str().unwrap_or(""));
                            // Sound candidates are an ordered group: an earlier
                            // EQ command can change an initially matching bass
                            // setting. Read the group back once after replay.
                            if !sound && settings::command_matches(&command, &ear.state) { continue; }
                            match ear.action(command).await {
                                Ok(()) => { restored += 1; sound_changed |= sound; },
                                Err(error) => {
                                    if error.downcast_ref::<transport::Failure>().is_some_and(|f| f.retryable) { return Err(error); }
                                    restore_errors += 1;
                                    emit(json!({"event":"warning","code":"restore_setting_failed","message":error.to_string()}));
                                }
                            }
                        }
                        if sound_changed { ear.synchronize_sound().await?; }
                        Ok(())
                    }).await.map_err(|_| transport::Failure::new("restore_timeout", "Saved setting restoration reached its 25 second deadline; remaining preferences are retained for the next connection", false))?
                }, terminate, &mut events, &mut closed).await;
                if let Err(error) = result {
                    if error.downcast_ref::<transport::Failure>().is_some_and(|f| {
                        f.retryable || f.code == "cancelled" || f.code == "device_disconnected"
                    }) {
                        return Err(error);
                    }
                    restore_errors += 1;
                    emit(
                        json!({"event":"warning","code":"restore_incomplete","message":error.to_string()}),
                    );
                }
            }
            Err(error) => {
                restore_errors += 1;
                emit(
                    json!({"event":"warning","code":"restore_preferences_rejected","message":error.to_string()}),
                );
            }
        }
    }
    emit(
        json!({"event":"restored","success":restore_errors == 0,"changed":restored,"errors":restore_errors}),
    );
    if restore_only {
        return if restore_errors == 0 {
            Ok(())
        } else {
            Err("Some saved earbud settings could not be restored; preferences remain saved".into())
        };
    }
    ear.state["findAvailable"] = json!(!model.base.is_over_ear());
    emit(json!({"event":"ready","state":ear.state}));
    emit(json!({"event":"state","state":ear.state}));
    let mut ringing: Option<(u8, Instant)> = None;
    let mut lines = input::Lines::new(BufReader::new(tokio::io::stdin()));
    let outcome: Result<()> = async {
    loop {
        let stale = ear
            .battery_at
            .map(|t| t + Duration::from_secs(120))
            .unwrap_or_else(|| Instant::now() + Duration::from_secs(86400));
        let ring_end = ringing
            .map(|(_, end)| end)
            .unwrap_or_else(|| Instant::now() + Duration::from_secs(86400));
        tokio::select! {
            _=terminate.recv()=>break,
            _=&mut closed=>return Err(transport::Failure::new("profile_disconnected","BlueZ released the control profile",true).into()),
            _=tokio::time::sleep_until(ring_end), if ringing.is_some()=>{
                let Some((side,_))=ringing.take() else {continue;};
                let payload=if model.base.as_str()=="B181" {vec![0]} else {vec![side,0]};
                interruptible(async { ear.send(0xf002,&payload).await.map(|_| ()) },terminate,&mut events,&mut closed).await?;
                emit(json!({"event":"complete","success":true}));
            },
            line=lines.next_line()=>{
                let Some(line)=line? else {break;};
                let line = match line {
                    input::CommandLine::Text(line) => line,
                    input::CommandLine::TooLong => {emit(json!({"event":"error","message":"Command exceeds 8192 bytes"}));continue;},
                    input::CommandLine::InvalidUtf8 => {emit(json!({"event":"error","message":"Command is not UTF-8"}));continue;},
                };
                let value:Value=match serde_json::from_str(&line) {Ok(v)=>v,Err(_)=>{emit(json!({"event":"error","message":"Invalid command"}));continue;}};
                if value["action"]=="close" {break;}
                if ringing.is_some() {
                    // Do not let a second command delay the three-second ring
                    // stop. UI input is already disabled while ringing, but the
                    // JSON protocol must enforce that safety boundary too.
                    emit(json!({"event":"error","message":"Wait for the earbud ring to finish before another command"}));
                    continue;
                }
                if value["action"]=="ring" {
                    let Some(side)=value["side"].as_u64().filter(|s|[2,3].contains(s)) else {
                        emit(json!({"event":"error","message":"Invalid earbud"})); continue;
                    };
                    let side=side as u8;
                    if !model.base.is_over_ear() && ringing.is_none() {
                        let payload=if model.base.as_str()=="B181" {vec![1]} else {vec![side,1]};
                        interruptible(async { ear.send(0xf002,&payload).await.map(|_| ()) },terminate,&mut events,&mut closed).await?;
                        ringing=Some((side,Instant::now()+Duration::from_secs(3)));
                        emit(json!({"event":"ringing","side":side}));
                    }
                } else if value["action"]=="fit" {
                    ear.state["fit"]=Value::Null;
                    emit(json!({"event":"state","state":ear.state}));
                    let result: Result<()> = interruptible(async {
                        if model.base.as_str()!="B173" { return Err("Fit test unavailable for this model".into()); }
                        ear.send(0xf014,&[1]).await?;
                        let end=Instant::now()+Duration::from_secs(20);
                        loop {
                            let packet=timeout_at(end,ear.next()).await.map_err(|_| "Fit test timed out; check that both earbuds are worn")??;
                            ear.update(&packet);
                            if packet.command==0xe00d {
                                settings::decode(packet.command,&packet.payload).ok_or("Invalid fit result")?;
                                return Ok(());
                            }
                        }
                    },terminate,&mut events,&mut closed).await;
                    if let Err(error)=&result
                        && error.downcast_ref::<transport::Failure>().is_some_and(|f| f.retryable || f.code=="cancelled" || f.code=="device_disconnected") { return result; }
                    if result.is_ok() { interruptible(ear.synchronize_sound(),terminate,&mut events,&mut closed).await?; }
                    emit(match result {Ok(())=>json!({"event":"complete","success":true}),Err(e)=>json!({"event":"error","message":e.to_string()})});
                } else if value["action"]=="refresh" {
                    // User-requested refresh, not a polling timer.
                    let result=interruptible(ear.query(0xc007,&[0x4007,0xe001]),terminate,&mut events,&mut closed).await;
                    match result {
                        Ok(_)=>emit(json!({"event":"complete","success":true})),
                        Err(e)=>{
                            if e.downcast_ref::<transport::Failure>().is_some_and(|f| f.retryable || f.code=="cancelled" || f.code=="device_disconnected") { return Err(e); }
                            ear.state["battery"]=Value::Null;ear.battery_at=None;
                            emit(json!({"event":"state","state":ear.state}));
                            emit(json!({"event":"error","message":e.to_string()}));
                        }
                    }
                } else {
                    let setting=value["setting"].as_str().unwrap_or("").to_owned();
                    let command=value.clone();
                    let result=interruptible(async {timeout(Duration::from_secs(30), async {
                        let result=ear.action(value).await;
                        if result.is_ok() && ["eq","listening","bass","customEq","spatial","personal"].contains(&setting.as_str()) {
                            // EQ/bass modes can affect each other; resynchronize only on this user event.
                            ear.synchronize_sound().await?;
                        }
                        result
                    }).await.map_err(|_| Box::new(transport::Failure::new("operation_timeout","Control operation reached its thirty second deadline; actual state must be read before retrying",true)) as Box<dyn Error+Send+Sync>)?},terminate,&mut events,&mut closed).await;
                    if let Err(error)=&result
                        && error.downcast_ref::<transport::Failure>().is_some_and(|f| f.retryable || f.code=="cancelled" || f.code=="device_disconnected") { return result; }
                    if result.is_ok() && setting=="quality" && ear.state["quality"].is_null() { break; }
                    if result.is_ok() && setting!="quality"
                        && let Some(saved)=saved.as_mut()
                        && let Err(error)=saved.remember_confirmed(model.base.as_str(),&command,&ear.state) {
                        emit(json!({"event":"warning","code":"preference_save_failed","message":error.to_string()}));
                    }
                    emit(match result {Ok(())=>json!({"event":"complete","success":true}),Err(e)=>json!({"event":"error","message":e.to_string()})});
                }
            },
            packet=ear.next()=>{
                let packet=packet?;
                // Solicited replies only belong to their live query. Late
                // replies from expired operations cannot mutate idle state.
                if packet.command & 0xf000 == 0xe000 { ear.update(&packet); }
            },
            event=events.next()=>{
                match event {
                    Some(bluer::DeviceEvent::PropertyChanged(bluer::DeviceProperty::Connected(false)))=>return Err(transport::Failure::new("device_disconnected","Bluetooth device disconnected; saved PC settings will be restored on reconnection",false).into()),
                    None=>return Err(transport::Failure::new("bluez_events_closed","BlueZ device event stream closed",true).into()),_=>{}
                }
            },
            _=tokio::time::sleep_until(stale), if ear.battery_at.is_some()=>{
                ear.state["battery"]=Value::Null; ear.battery_at=None;
                emit(json!({"event":"state","state":ear.state}));
            }
        }
    }
    Ok(())
    }.await;
    if let Some((side, _)) = ringing {
        let payload = if model.base.as_str() == "B181" {
            vec![0]
        } else {
            vec![side, 0]
        };
        let _ = ear.send(0xf002, &payload).await;
    }
    drop(profile);
    outcome
}
#[tokio::main(flavor = "current_thread")]
async fn main() {
    let result = if std::env::args().nth(1).as_deref() == Some("--restore") {
        timeout(Duration::from_secs(75), run()).await
            .unwrap_or_else(|_| Err(transport::Failure::new("restore_deadline", "Saved settings restoration reached its seventy-five second deadline; preferences remain saved", false).into()))
    } else {
        run().await
    };
    if let Err(error) = result {
        let failure = error.downcast_ref::<transport::Failure>();
        emit(
            json!({"event":"error","fatal":true,"unsupported":matches!(error.downcast_ref::<UnsupportedControls>(), Some(UnsupportedControls::UnknownModel)),"code":failure.map(|f|f.code).unwrap_or("control_error"),"retryable":failure.is_some_and(|f|f.retryable),"attempts":failure.map(|f|f.attempts).unwrap_or(0),"message":error.to_string()}),
        );
        std::process::exit(1);
    }
    // Tokio stdin uses a blocking reader; do not wait for it at runtime shutdown.
    // run() has already closed the RFCOMM socket and dropped the profile handle.
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (Ear, tokio::io::DuplexStream) {
        let (client, server) = tokio::io::duplex(8192);
        (
            Ear {
                socket: Box::new(client),
                buffer: vec![],
                id: 0,
                state: json!({}),
                battery_at: None,
            },
            server,
        )
    }
    #[tokio::test]
    async fn malformed_gesture_metadata_is_an_error_before_any_device_write() {
        for metadata in [
            json!({"device":2,"kind":2}),
            json!({"device":2,"kind":2,"common":256}),
            json!({"device":0,"kind":2,"common":1}),
        ] {
            let (mut ear, _server) = fixture();
            ear.state["gestures"] = json!([metadata]);
            assert!(
                ear.action(json!({"setting":"gestures","slot":0,"value":8}))
                    .await
                    .is_err()
            );
            assert_eq!(ear.id, 0);
        }
    }
    #[tokio::test]
    async fn correlation_and_unsolicited_battery() {
        let (mut ear, mut server) = fixture();
        tokio::spawn(async move {
            let mut request = [0; 10];
            server.read_exact(&mut request).await.unwrap();
            server
                .write_all(&protocol::encode(0x401f, 99, &[3]))
                .await
                .unwrap();
            server
                .write_all(&protocol::encode(0xe001, 0, &[1, 2, 85]))
                .await
                .unwrap();
            server
                .write_all(&protocol::encode(0x401f, request[7], &[0]))
                .await
                .unwrap();
        });
        assert_eq!(ear.query(0xc01f, &[0x401f]).await.unwrap(), vec![0]);
        assert_eq!(ear.state["battery"]["left"]["percent"], 85);
        assert!(ear.state["battery"]["right"].is_null());
    }
    #[tokio::test]
    async fn stale_reply_cannot_mutate_current_state() {
        let (mut ear, mut server) = fixture();
        ear.state["anc"] = json!(3);
        tokio::spawn(async move {
            let mut request = [0; 10];
            server.read_exact(&mut request).await.unwrap();
            server
                .write_all(&protocol::encode(0x401e, 99, &[1, 5]))
                .await
                .unwrap();
            server
                .write_all(&protocol::encode(0x401f, request[7], &[0]))
                .await
                .unwrap();
        });
        ear.query(0xc01f, &[0x401f]).await.unwrap();
        assert_eq!(ear.state["anc"], 3);
    }
    #[tokio::test]
    async fn malformed_matching_reply_is_not_success() {
        let (mut ear, mut server) = fixture();
        tokio::spawn(async move {
            let mut request = [0; 10];
            server.read_exact(&mut request).await.unwrap();
            server
                .write_all(&protocol::encode(0x4041, request[7], &[255]))
                .await
                .unwrap();
        });
        let error = ear.query(0xc041, &[0x4041]).await.unwrap_err();
        assert_eq!(
            error.downcast_ref::<transport::Failure>().unwrap().code,
            "invalid_response"
        );
        assert!(ear.state["latency"].is_null());
    }
    #[tokio::test]
    async fn eof_is_immediate_retryable_and_does_not_replay_a_write() {
        let (mut ear, mut server) = fixture();
        let task = tokio::spawn(async move {
            let mut request = [0; 10];
            server.read_exact(&mut request).await.unwrap();
            assert_eq!(request[7], 1);
        });
        let start = Instant::now();
        let error = ear.query(0xc041, &[0x4041]).await.unwrap_err();
        assert!(start.elapsed() < Duration::from_millis(100));
        assert!(
            error
                .downcast_ref::<transport::Failure>()
                .unwrap()
                .retryable
        );
        assert_eq!(ear.id, 1);
        task.await.unwrap();
    }
    #[tokio::test]
    async fn profile_release_and_device_disconnect_cancel_pending_operations() {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).unwrap();
        let mut events = futures::stream::pending();
        let mut closed: transport::Closed = Box::pin(async {
            tokio::time::sleep(Duration::from_millis(10)).await;
        });
        let start = Instant::now();
        let error = interruptible::<_, (), _>(
            std::future::pending(),
            &mut terminate,
            &mut events,
            &mut closed,
        )
        .await
        .unwrap_err();
        assert_eq!(
            error.downcast_ref::<transport::Failure>().unwrap().code,
            "profile_disconnected"
        );
        assert!(start.elapsed() < Duration::from_millis(100));
        let mut events = futures::stream::iter([bluer::DeviceEvent::PropertyChanged(
            bluer::DeviceProperty::Connected(false),
        )]);
        let mut closed: transport::Closed = Box::pin(std::future::pending());
        let error = interruptible::<_, (), _>(
            std::future::pending(),
            &mut terminate,
            &mut events,
            &mut closed,
        )
        .await
        .unwrap_err();
        assert_eq!(
            error.downcast_ref::<transport::Failure>().unwrap().code,
            "device_disconnected"
        );
    }
    #[tokio::test]
    async fn repeated_sessions_release_their_socket_and_serialize_requests() {
        for _ in 0..100 {
            let (mut ear, mut server) = fixture();
            let task = tokio::spawn(async move {
                for id in 1..=3 {
                    let mut request = [0; 10];
                    server.read_exact(&mut request).await.unwrap();
                    assert_eq!(request[7], id);
                    server
                        .write_all(&protocol::encode(0x4041, id, &[1, 0]))
                        .await
                        .unwrap();
                }
                let mut byte = [0; 1];
                assert_eq!(server.read(&mut byte).await.unwrap(), 0);
            });
            for _ in 0..3 {
                ear.query(0xc041, &[0x4041]).await.unwrap();
            }
            drop(ear);
            task.await.unwrap();
        }
    }
    #[tokio::test]
    async fn events_cannot_extend_deadline() {
        let (mut ear, mut server) = fixture();
        let task = tokio::spawn(async move {
            let mut request = [0; 10];
            server.read_exact(&mut request).await.unwrap();
            loop {
                server
                    .write_all(&protocol::encode(0xe001, 0, &[1, 2, 85]))
                    .await
                    .unwrap();
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        });
        let start = Instant::now();
        assert!(ear.query(0xc01f, &[0x401f]).await.is_err());
        assert!(start.elapsed() < Duration::from_secs(3));
        task.abort();
    }
    #[tokio::test]
    async fn changed_setting_requires_actual_readback() {
        let (mut ear, mut server) = fixture();
        tokio::spawn(async move {
            let mut set = [0; 12];
            server.read_exact(&mut set).await.unwrap();
            let mut request = [0; 10];
            server.read_exact(&mut request).await.unwrap();
            server
                .write_all(&protocol::encode(0x401f, request[7], &[0]))
                .await
                .unwrap();
        });
        assert!(
            ear.change(0xf010, &[3, 0], 0xc01f, 0x401f, "eq", json!(3))
                .await
                .is_err()
        );
        assert_eq!(ear.state["eq"], 0);
    }
}
