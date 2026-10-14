// SPDX-License-Identifier: AGPL-3.0-only
//! Per-device PC preferences. Observed device/phone state never becomes intent.
//!
//! Only a successful, verified user command may change this store. Restore reads
//! it, but never rewrites it, so reconnecting from a phone cannot replace the PC's
//! choices. The short-lived UI helper and reconnect helper share an atomic store.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fmt, fs,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

const VERSION: u32 = 1;
const MAX_BYTES: u64 = 65536;
const MAX_SETTINGS: usize = 40;
const SOUND: &[&str] = &["eq", "listening", "bass", "customEq", "personal", "spatial"];
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub enum PreferenceError {
    Io(io::Error),
    Invalid(&'static str),
}
impl fmt::Display for PreferenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "Could not access saved earbud settings: {error}"),
            Self::Invalid(reason) => write!(f, "Saved earbud settings rejected: {reason}"),
        }
    }
}
impl std::error::Error for PreferenceError {}
impl From<io::Error> for PreferenceError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
type Result<T> = std::result::Result<T, PreferenceError>;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SavedData {
    version: u32,
    address: String,
    model: String,
    // Last explicitly selected setting wins when modes interact with each other.
    settings: Vec<SavedSetting>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Bass {
    enabled: bool,
    level: u8,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Gesture {
    device: u8,
    common: u8,
    kind: u8,
    action: u8,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "setting", content = "value", deny_unknown_fields)]
enum SavedSetting {
    #[serde(rename = "anc")]
    Anc(u8),
    #[serde(rename = "eq")]
    Eq(u8),
    #[serde(rename = "listening")]
    Listening(u8),
    #[serde(rename = "inEar")]
    InEar(bool),
    #[serde(rename = "latency")]
    Latency(bool),
    #[serde(rename = "dual")]
    Dual(bool),
    #[serde(rename = "personal")]
    Personal(bool),
    #[serde(rename = "superMic")]
    SuperMic(bool),
    #[serde(rename = "autoTransparency")]
    AutoTransparency(bool),
    #[serde(rename = "spatial")]
    Spatial(u8),
    #[serde(rename = "bass")]
    Bass(Bass),
    #[serde(rename = "customEq")]
    CustomEq([f32; 3]),
    #[serde(rename = "gestures")]
    Gesture(Gesture),
}
impl SavedSetting {
    fn key(&self) -> &'static str {
        match self {
            Self::Anc(_) => "anc",
            Self::Eq(_) => "eq",
            Self::Listening(_) => "listening",
            Self::InEar(_) => "inEar",
            Self::Latency(_) => "latency",
            Self::Dual(_) => "dual",
            Self::Personal(_) => "personal",
            Self::SuperMic(_) => "superMic",
            Self::AutoTransparency(_) => "autoTransparency",
            Self::Spatial(_) => "spatial",
            Self::Bass(_) => "bass",
            Self::CustomEq(_) => "customEq",
            Self::Gesture(_) => "gestures",
        }
    }
    fn identity(&self) -> String {
        match self {
            Self::Gesture(g) => format!("gestures:{}:{}:{}", g.device, g.common, g.kind),
            _ => self.key().to_owned(),
        }
    }
    fn valid(&self) -> bool {
        match self {
            Self::Anc(n) => [1, 2, 3, 4, 5, 7].contains(n),
            Self::Eq(n) => [0, 1, 2, 3, 5].contains(n),
            Self::Listening(n) => *n <= 6,
            Self::Spatial(n) => *n <= 1,
            Self::Bass(b) => (1..=5).contains(&b.level),
            Self::CustomEq(bands) => bands
                .iter()
                .all(|n| n.is_finite() && (-6.0..=6.0).contains(n)),
            Self::Gesture(g) => {
                [2, 3].contains(&g.device)
                    && match g.kind {
                        2 | 3 => [8, 9, 11].contains(&g.action),
                        7 => [10, 11, 18, 19, 20, 21, 22].contains(&g.action),
                        9 => [1, 10, 11, 18, 19, 20, 21, 22].contains(&g.action),
                        _ => false,
                    }
            }
            _ => true,
        }
    }
    fn value(&self) -> Value {
        // All variants are serializable primitive values and small fixed objects.
        match self {
            Self::Anc(n) | Self::Eq(n) | Self::Listening(n) | Self::Spatial(n) => json!(n),
            Self::InEar(b)
            | Self::Latency(b)
            | Self::Dual(b)
            | Self::Personal(b)
            | Self::SuperMic(b)
            | Self::AutoTransparency(b) => json!(b),
            Self::Bass(b) => json!(b),
            Self::CustomEq(b) => json!(b),
            Self::Gesture(g) => json!(g.action),
        }
    }
    fn from_command(command: &Value, state: &Value) -> Result<Self> {
        let key = command["setting"]
            .as_str()
            .ok_or(PreferenceError::Invalid("missing setting"))?;
        if key == "gestures" {
            let slot = command["slot"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or(PreferenceError::Invalid("invalid gesture slot"))?;
            let gesture: Gesture = serde_json::from_value(state["gestures"][slot].clone())
                .map_err(|_| PreferenceError::Invalid("invalid confirmed gesture"))?;
            let saved = Self::Gesture(gesture);
            if !saved.valid() || saved.value() != command["value"] {
                return Err(PreferenceError::Invalid("gesture was not confirmed"));
            }
            return Ok(saved);
        }
        let saved: Self = serde_json::from_value(json!({"setting":key,"value":state[key]}))
            .map_err(|_| {
                PreferenceError::Invalid("setting is unavailable or cannot be safely restored")
            })?;
        // The wire stores three EQ bands as f32. Compare their normalized values,
        // rather than treating JSON's f64 spelling as a failed confirmation.
        let confirmed = if let Self::CustomEq(actual) = &saved {
            serde_json::from_value::<[f32; 3]>(command["value"].clone())
                .is_ok_and(|wanted| wanted == *actual)
        } else {
            saved.value() == command["value"]
        };
        if !saved.valid() || !confirmed {
            return Err(PreferenceError::Invalid(
                "setting was not confirmed by the earbuds",
            ));
        }
        Ok(saved)
    }
    fn restore_command(&self, state: &Value) -> Option<Value> {
        if let Self::Gesture(g) = self {
            let gestures = state["gestures"].as_array()?;
            let slot = gestures.iter().position(|current| {
                current["device"] == g.device
                    && current["common"] == g.common
                    && current["kind"] == g.kind
            })?;
            if gestures[slot]["action"] == g.action {
                return None;
            }
            return Some(json!({"setting":"gestures","slot":slot,"value":g.action}));
        }
        let actual = &state[self.key()];
        if actual.is_null() || *actual == self.value() {
            return None;
        }
        Some(json!({"setting":self.key(),"value":self.value()}))
    }
}

pub struct SavedPreferences {
    path: PathBuf,
    address: String,
    data: Option<SavedData>,
}
impl SavedPreferences {
    pub fn load(address: &str) -> Result<Self> {
        let state = std::env::var_os("XDG_STATE_HOME")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/state")))
            .ok_or(PreferenceError::Invalid("no state directory is configured"))?;
        if !state.is_absolute() {
            return Err(PreferenceError::Invalid("state directory must be absolute"));
        }
        Self::at(
            &state.join("desktop-foundation/nothing-preferences"),
            address,
        )
    }
    fn at(directory: &Path, address: &str) -> Result<Self> {
        let address = normalize_address(address)?;
        let path = directory.join(format!("{}.json", address.replace(':', "")));
        let data = read(&path, &address)?;
        Ok(Self {
            path,
            address,
            data,
        })
    }
    pub fn is_empty(&self) -> bool {
        self.data
            .as_ref()
            .is_none_or(|data| data.settings.is_empty())
    }
    /// Reconnect maintenance needs no battery, firmware or unrelated probes.
    /// Keys describe existing PC intent, rather than whatever the phone reports.
    pub fn required_settings(&self) -> Vec<&'static str> {
        let mut keys = vec![];
        if let Some(data) = &self.data {
            for setting in &data.settings {
                if !keys.contains(&setting.key()) {
                    keys.push(setting.key());
                }
            }
        }
        keys
    }
    pub fn restore_commands(&self, model: &str, state: &Value) -> Result<Vec<Value>> {
        let Some(data) = &self.data else {
            return Ok(vec![]);
        };
        if data.model != model {
            return Err(PreferenceError::Invalid(
                "saved settings belong to a different earbud model",
            ));
        }
        // Sound modes can modify each other. If one differs, replay the owned
        // sound choices in their original order, including a final EQ choice
        // which initially matched but could be changed by restoring Bass Enhance.
        let restore_sound = data.settings.iter().any(|setting| {
            SOUND.contains(&setting.key()) && setting.restore_command(state).is_some()
        });
        Ok(data
            .settings
            .iter()
            .filter_map(|setting| {
                if restore_sound
                    && SOUND.contains(&setting.key())
                    && !state[setting.key()].is_null()
                {
                    Some(json!({"setting":setting.key(),"value":setting.value()}))
                } else {
                    setting.restore_command(state)
                }
            })
            .collect())
    }
    pub fn remember_confirmed(
        &mut self,
        model: &str,
        command: &Value,
        state: &Value,
    ) -> Result<()> {
        let selected = SavedSetting::from_command(command, state)?;
        if !valid_model(model) {
            return Err(PreferenceError::Invalid("unknown earbud model"));
        }
        let directory = self
            .path
            .parent()
            .ok_or(PreferenceError::Invalid("missing state directory"))?;
        private_directory(directory)?;
        let _lock = Lock::acquire(&self.path.with_extension("lock"))?;
        let mut data = read(&self.path, &self.address)?.unwrap_or_else(|| SavedData {
            version: VERSION,
            address: self.address.clone(),
            model: model.to_owned(),
            settings: vec![],
        });
        if data.model != model {
            return Err(PreferenceError::Invalid(
                "saved settings belong to a different earbud model",
            ));
        }
        let identity = selected.identity();
        data.settings.retain(|old| old.identity() != identity);
        // A confirmed PC command may alter another previously selected sound mode.
        // Update only already-owned choices; never adopt newly observed phone data.
        if SOUND.contains(&selected.key()) {
            for old in &mut data.settings {
                if SOUND.contains(&old.key())
                    && !state[old.key()].is_null()
                    && let Ok(actual) = serde_json::from_value::<SavedSetting>(
                        json!({"setting":old.key(),"value":state[old.key()]}),
                    )
                    && actual.valid()
                {
                    *old = actual;
                }
            }
        }
        data.settings.push(selected);
        validate(&data, &self.address)?;
        publish(&self.path, &data)?;
        self.data = Some(data);
        Ok(())
    }
}

fn normalize_address(address: &str) -> Result<String> {
    if address.len() != 17
        || !address
            .split(':')
            .all(|part| part.len() == 2 && part.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(PreferenceError::Invalid("invalid Bluetooth address"));
    }
    Ok(address.to_ascii_uppercase())
}
fn valid_model(model: &str) -> bool {
    matches!(
        model,
        "B181"
            | "B157"
            | "B155"
            | "B163"
            | "B171"
            | "B162"
            | "B164"
            | "B168"
            | "B172"
            | "B173"
            | "B174"
            | "B179"
            | "B170"
    )
}
fn validate(data: &SavedData, address: &str) -> Result<()> {
    if data.version != VERSION {
        return Err(PreferenceError::Invalid("unsupported storage version"));
    }
    if data.address != address || !valid_model(&data.model) {
        return Err(PreferenceError::Invalid("device identity does not match"));
    }
    if data.settings.len() > MAX_SETTINGS {
        return Err(PreferenceError::Invalid("too many settings"));
    }
    let mut identities = HashSet::new();
    if data
        .settings
        .iter()
        .any(|s| !s.valid() || !identities.insert(s.identity()))
    {
        return Err(PreferenceError::Invalid("invalid or duplicate setting"));
    }
    Ok(())
}
fn private_directory(directory: &Path) -> Result<()> {
    if let Some(parent) = directory.parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::DirBuilder::new().mode(0o700).create(directory) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    let metadata = fs::symlink_metadata(directory)?;
    if !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
    {
        return Err(PreferenceError::Invalid(
            "state directory must be private and owned by this user",
        ));
    }
    Ok(())
}
fn private_file(file: &File) -> Result<()> {
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
        || metadata.nlink() != 1
    {
        return Err(PreferenceError::Invalid(
            "state file must be private, regular, and owned by this user",
        ));
    }
    Ok(())
}
fn read(path: &Path, address: &str) -> Result<Option<SavedData>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    private_file(&file)?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(PreferenceError::Invalid("storage exceeds size limit"));
    }
    let data: SavedData = serde_json::from_slice(&bytes).map_err(|_| {
        PreferenceError::Invalid("corrupt JSON; previous preferences left untouched")
    })?;
    validate(&data, address)?;
    Ok(Some(data))
}
struct Lock(File);
impl Lock {
    fn acquire(path: &Path) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?;
        private_file(&file)?;
        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return Ok(Self(file));
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::WouldBlock {
                return Err(error.into());
            }
            if Instant::now() >= deadline {
                return Err(PreferenceError::Invalid(
                    "another client is saving settings; retry the command",
                ));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
impl Drop for Lock {
    fn drop(&mut self) {
        unsafe {
            libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
        }
    }
}
fn publish(path: &Path, data: &SavedData) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(data)
        .map_err(|_| PreferenceError::Invalid("could not encode preferences"))?;
    let temporary = path.with_extension(format!(
        "{}.{}.tmp",
        std::process::id(),
        TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&temporary)?;
        file.write_all(&bytes)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        if let Some(parent) = path.parent() {
            File::open(parent)?.sync_all()?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    const ADDRESS: &str = "2C:BE:EE:6B:E7:E8";
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "foundation-preferences-{}-{}",
                std::process::id(),
                TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            Self(root)
        }
        fn store(&self) -> SavedPreferences {
            SavedPreferences::at(&self.0, ADDRESS).unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn phone_state_does_not_replace_pc_intent_and_no_unchanged_commands() {
        let fixture = Fixture::new();
        let mut store = fixture.store();
        assert!(store.is_empty());
        assert!(store.required_settings().is_empty());
        store
            .remember_confirmed(
                "B173",
                &json!({"setting":"latency","value":true}),
                &json!({"latency":true}),
            )
            .unwrap();
        let reloaded = fixture.store();
        assert_eq!(reloaded.required_settings(), vec!["latency"]);
        assert_eq!(
            reloaded
                .restore_commands("B173", &json!({"latency":false}))
                .unwrap(),
            vec![json!({"setting":"latency","value":true})]
        );
        assert!(
            reloaded
                .restore_commands("B173", &json!({"latency":true}))
                .unwrap()
                .is_empty()
        );
        assert!(
            reloaded
                .restore_commands("B173", &json!({"latency":null}))
                .unwrap()
                .is_empty()
        );
        assert!(
            reloaded
                .restore_commands("B179", &json!({"latency":false}))
                .is_err()
        );
        assert_eq!(fs::metadata(&store.path).unwrap().mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(&fixture.0).unwrap().mode() & 0o777, 0o700);
    }
    #[test]
    fn failed_or_unconfirmed_commands_cannot_overwrite_preferences() {
        let fixture = Fixture::new();
        let mut store = fixture.store();
        assert!(
            store
                .remember_confirmed(
                    "B173",
                    &json!({"setting":"latency","value":true}),
                    &json!({"latency":false})
                )
                .is_err()
        );
        assert!(
            store
                .remember_confirmed(
                    "B173",
                    &json!({"setting":"quality","value":2}),
                    &json!({"quality":null})
                )
                .is_err()
        );
        assert!(!fixture.0.exists());
    }
    #[test]
    fn gesture_restore_matches_identity_after_row_reordering() {
        let fixture = Fixture::new();
        let mut store = fixture.store();
        let gesture = json!({"device":2,"common":1,"kind":2,"action":8});
        store
            .remember_confirmed(
                "B173",
                &json!({"setting":"gestures","slot":0,"value":8}),
                &json!({"gestures":[gesture]}),
            )
            .unwrap();
        let state = json!({"gestures":[{"device":3,"common":1,"kind":2,"action":9},{"device":2,"common":1,"kind":2,"action":9}]});
        assert_eq!(
            store.restore_commands("B173", &state).unwrap(),
            vec![json!({"setting":"gestures","slot":1,"value":8})]
        );
        assert!(
            store
                .restore_commands("B173", &json!({"gestures":[]}))
                .unwrap()
                .is_empty()
        );
    }
    #[test]
    fn confirmed_sound_side_effects_update_only_existing_pc_choices() {
        let fixture = Fixture::new();
        let mut store = fixture.store();
        store
            .remember_confirmed("B173", &json!({"setting":"eq","value":0}), &json!({"eq":0}))
            .unwrap();
        store
            .remember_confirmed(
                "B173",
                &json!({"setting":"bass","value":{"enabled":true,"level":3}}),
                &json!({"eq":3,"bass":{"enabled":true,"level":3},"personal":true}),
            )
            .unwrap();
        let commands = store
            .restore_commands(
                "B173",
                &json!({"eq":0,"bass":{"enabled":false,"level":1},"personal":false}),
            )
            .unwrap();
        assert_eq!(
            commands,
            vec![
                json!({"setting":"eq","value":3}),
                json!({"setting":"bass","value":{"enabled":true,"level":3}})
            ]
        );
    }
    #[test]
    fn corrupt_or_future_storage_is_preserved_and_never_replaced() {
        for bytes in [
            b"not json".as_slice(),
            br#"{"version":2,"address":"2C:BE:EE:6B:E7:E8","model":"B173","settings":[]}"#,
        ] {
            let fixture = Fixture::new();
            let mut store = fixture.store();
            private_directory(&fixture.0).unwrap();
            fs::write(&store.path, bytes).unwrap();
            fs::set_permissions(
                &store.path,
                std::os::unix::fs::PermissionsExt::from_mode(0o600),
            )
            .unwrap();
            assert!(fixture.store_result().is_err());
            assert!(
                store
                    .remember_confirmed(
                        "B173",
                        &json!({"setting":"latency","value":true}),
                        &json!({"latency":true})
                    )
                    .is_err()
            );
            assert_eq!(fs::read(&store.path).unwrap(), bytes);
        }
    }
    impl Fixture {
        fn store_result(&self) -> Result<SavedPreferences> {
            SavedPreferences::at(&self.0, ADDRESS)
        }
    }
    #[test]
    fn unsafe_files_invalid_values_and_device_paths_are_rejected() {
        let fixture = Fixture::new();
        assert!(SavedPreferences::at(&fixture.0, "../../outside").is_err());
        let mut store = fixture.store();
        private_directory(&fixture.0).unwrap();
        std::os::unix::fs::symlink("/dev/null", &store.path).unwrap();
        assert!(fixture.store_result().is_err());
        assert!(
            store
                .remember_confirmed(
                    "B173",
                    &json!({"setting":"latency","value":true}),
                    &json!({"latency":true})
                )
                .is_err()
        );
        fs::remove_file(&store.path).unwrap();
        assert!(
            store
                .remember_confirmed(
                    "B173",
                    &json!({"setting":"anc","value":6}),
                    &json!({"anc":6})
                )
                .is_err()
        );
    }
    #[test]
    fn concurrent_writers_merge_different_choices_without_lost_updates() {
        let fixture = Fixture::new();
        let first = fixture.store();
        let second = fixture.store();
        let threads: Vec<_> = [(first, "latency"), (second, "dual")]
            .into_iter()
            .map(|(mut store, key)| {
                std::thread::spawn(move || {
                    let command = json!({"setting":key,"value":true});
                    let mut state = json!({});
                    state[key] = json!(true);
                    store.remember_confirmed("B173", &command, &state).unwrap();
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        let commands = fixture
            .store()
            .restore_commands("B173", &json!({"latency":false,"dual":false}))
            .unwrap();
        assert_eq!(commands.len(), 2);
    }
    #[test]
    fn false_values_and_every_restorable_setting_roundtrip() {
        let cases = [
            ("anc", json!(7), json!(5)),
            ("eq", json!(5), json!(0)),
            ("listening", json!(6), json!(0)),
            ("inEar", json!(false), json!(true)),
            ("latency", json!(false), json!(true)),
            ("dual", json!(false), json!(true)),
            ("personal", json!(false), json!(true)),
            ("superMic", json!(false), json!(true)),
            ("autoTransparency", json!(false), json!(true)),
            ("spatial", json!(0), json!(1)),
            (
                "bass",
                json!({"enabled":false,"level":1}),
                json!({"enabled":true,"level":5}),
            ),
            ("customEq", json!([-6.0, 0.1, 6.0]), json!([0.0, 0.0, 0.0])),
        ];
        for (key, wanted, phone) in cases {
            let fixture = Fixture::new();
            let mut store = fixture.store();
            let command = json!({"setting":key,"value":wanted});
            let mut confirmed = json!({});
            confirmed[key] = wanted;
            // Actual custom EQ readback uses the protocol's f32 representation.
            if key == "customEq" {
                confirmed[key] = json!([-6.0_f32, 0.1_f32, 6.0_f32]);
            }
            store
                .remember_confirmed("B173", &command, &confirmed)
                .unwrap();
            let mut state = json!({});
            state[key] = phone;
            let commands = fixture.store().restore_commands("B173", &state).unwrap();
            assert_eq!(commands.len(), 1, "{key}");
            assert_eq!(commands[0]["setting"], key);
            assert_eq!(commands[0]["value"], confirmed[key]);
        }
    }
    #[test]
    fn final_sound_choice_replays_even_when_initially_matching_phone_state() {
        let fixture = Fixture::new();
        let mut store = fixture.store();
        store
            .remember_confirmed(
                "B173",
                &json!({"setting":"bass","value":{"enabled":true,"level":2}}),
                &json!({"bass":{"enabled":true,"level":2}}),
            )
            .unwrap();
        store
            .remember_confirmed(
                "B173",
                &json!({"setting":"eq","value":5}),
                &json!({"eq":5,"bass":{"enabled":true,"level":2}}),
            )
            .unwrap();
        assert_eq!(
            store
                .restore_commands("B173", &json!({"eq":5,"bass":{"enabled":false,"level":1}}))
                .unwrap(),
            vec![
                json!({"setting":"bass","value":{"enabled":true,"level":2}}),
                json!({"setting":"eq","value":5})
            ]
        );
        assert!(
            store
                .restore_commands("B173", &json!({"eq":5,"bass":{"enabled":true,"level":2}}))
                .unwrap()
                .is_empty()
        );
    }
    #[test]
    fn duplicate_invalid_and_oversized_storage_are_rejected() {
        let fixture = Fixture::new();
        let store = fixture.store();
        private_directory(&fixture.0).unwrap();
        for settings in [
            json!([{"setting":"latency","value":true},{"setting":"latency","value":false}]),
            json!([{"setting":"customEq","value":[0,0,99]}]),
            json!([{"setting":"gestures","value":{"device":2,"common":1,"kind":2,"action":19}}]),
            json!([{"setting":"anc","value":6}]),
        ] {
            let value = json!({"version":1,"address":ADDRESS,"model":"B173","settings":settings});
            fs::write(&store.path, serde_json::to_vec(&value).unwrap()).unwrap();
            fs::set_permissions(
                &store.path,
                std::os::unix::fs::PermissionsExt::from_mode(0o600),
            )
            .unwrap();
            assert!(fixture.store_result().is_err());
        }
        fs::write(&store.path, vec![b' '; MAX_BYTES as usize + 1]).unwrap();
        assert!(fixture.store_result().is_err());
    }
    #[test]
    fn private_directory_and_file_permissions_are_required() {
        let fixture = Fixture::new();
        let mut store = fixture.store();
        store
            .remember_confirmed(
                "B173",
                &json!({"setting":"latency","value":true}),
                &json!({"latency":true}),
            )
            .unwrap();
        fs::set_permissions(
            &store.path,
            std::os::unix::fs::PermissionsExt::from_mode(0o644),
        )
        .unwrap();
        assert!(fixture.store_result().is_err());
        fs::set_permissions(
            &store.path,
            std::os::unix::fs::PermissionsExt::from_mode(0o600),
        )
        .unwrap();
        fs::set_permissions(
            &fixture.0,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        assert!(
            store
                .remember_confirmed(
                    "B173",
                    &json!({"setting":"latency","value":false}),
                    &json!({"latency":false})
                )
                .is_err()
        );
    }
    #[test]
    fn lock_contention_times_out_without_overwriting_saved_preferences() {
        let fixture = Fixture::new();
        let mut store = fixture.store();
        store
            .remember_confirmed(
                "B173",
                &json!({"setting":"latency","value":true}),
                &json!({"latency":true}),
            )
            .unwrap();
        let before = fs::read(&store.path).unwrap();
        let _lock = Lock::acquire(&store.path.with_extension("lock")).unwrap();
        let start = Instant::now();
        assert!(
            store
                .remember_confirmed(
                    "B173",
                    &json!({"setting":"latency","value":false}),
                    &json!({"latency":false})
                )
                .is_err()
        );
        assert!(start.elapsed() < Duration::from_secs(2));
        assert_eq!(fs::read(&store.path).unwrap(), before);
    }
}
