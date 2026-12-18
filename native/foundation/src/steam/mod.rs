//! Native Steam client only. Never read loginusers, cookies or game data.
mod proton;
mod vdf;
use crate::{Result, invalid, state};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
const ID: &str = "proton-cachyos-latest";
const GLOBAL: &str = "InstallConfigStore/Software/Valve/Steam";
const LOCAL: &str = "UserLocalConfigStore";
const SETTINGS: &[(&str, &[&str])] = &[
    (
        GLOBAL,
        &[
            "AutoUpdateWindowEnabled",
            "ShaderCacheManager/EnableShaderBackgroundProcessing",
            "CellIDServerOverride",
            "Rate",
            "AllowDownloadsDuringGameplay",
            "MaxServerBrowserPingsPerMin",
        ],
    ),
    (
        "InstallConfigStore/Music",
        &["DownloadHighQualityAudioSoundtracks"],
    ),
    (
        LOCAL,
        &[
            "system/InGameOverlayRestoreBrowserTabs",
            "streaming_v2/EnableStreaming",
            "compatibility/ShowAllTools",
            "LibraryLowBandwidthMode",
            "LibraryLowPerfMode",
            "LibraryDisableCommunityContent",
            "ReadyToPlayIncludesStreaming",
            "news/NotifyAvailableGames",
            "Accessibility/ReduceMotion",
            "friends/Notifications_ShowIngame",
            "friends/Notifications_ShowOnline",
            "friends/Notifications_ShowMessage",
            "friends/Notifications_EventsAndAnnouncements",
            "friends/Sounds_PlayIngame",
            "friends/Sounds_PlayOnline",
            "friends/Sounds_PlayMessage",
            "friends/Sounds_EventsAndAnnouncements",
            "friends/ChatFlashMode",
            "friends/SignIntoFriends",
        ],
    ),
];
fn stamp() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}
fn closed() -> Result<()> {
    check_processes(Path::new("/proc"))
}
fn check_processes(proc: &Path) -> Result<()> {
    for e in fs::read_dir(proc)?.flatten() {
        if e.file_name().to_string_lossy().parse::<u32>().is_ok()
            && fs::read_to_string(e.path().join("comm")).is_ok_and(|s| {
                matches!(
                    s.trim(),
                    "steam" | "steamwebhelper" | "steam.sh" | "steam-runtime-l" | "steam-runtime-s"
                )
            })
        {
            return Err(invalid(
                "Steam is running. Exit Steam before applying DF settings.",
            ));
        }
    }
    Ok(())
}
fn paths() -> Result<(PathBuf, PathBuf)> {
    // SAFETY: reads only the current effective UID.
    if unsafe { libc::geteuid() } == 0 {
        return Err(invalid("Steam requires a desktop user"));
    }
    let home = state::home()?;
    let fallback = state::xdg("XDG_DATA_HOME", ".local/share")?.join("Steam");
    let steam = [
        home.join(".steam/root"),
        home.join(".steam/steam"),
        fallback.clone(),
        home.join("Steam"),
    ]
    .into_iter()
    .find(|p| p.is_dir())
    .unwrap_or(fallback);
    let steam = if steam.exists() {
        steam.canonicalize()?
    } else {
        steam
    };
    Ok((
        steam,
        state::xdg("XDG_STATE_HOME", ".local/state")?.join("desktop-foundation/steam"),
    ))
}
fn locals(steam: &Path) -> Result<Vec<PathBuf>> {
    let user = steam.join("userdata");
    let mut list = vec![];
    if user.is_dir() {
        for entry in fs::read_dir(user)? {
            let e = entry?;
            if e.file_type()?.is_dir() && e.file_name().to_string_lossy().parse::<u32>().is_ok() {
                let p = e.path().join("config/localconfig.vdf");
                if p.is_file() {
                    list.push(p)
                }
            }
        }
    }
    list.sort();
    Ok(list)
}
fn allowed(key: &str, value: &str) -> bool {
    if matches!(
        key,
        "CellIDServerOverride" | "Rate" | "MaxServerBrowserPingsPerMin" | "friends/ChatFlashMode"
    ) {
        !value.is_empty() && value.len() <= 6 && value.bytes().all(|c| c.is_ascii_digit())
    } else {
        matches!(value, "0" | "1")
    }
}
fn export(steam: &Path) -> Result<Value> {
    let global = fs::read_to_string(steam.join("config/config.vdf"))?;
    let accounts = locals(steam)?
        .into_iter()
        .map(fs::read_to_string)
        .collect::<std::io::Result<Vec<_>>>()?;
    let mut profile = json!({});
    for &(prefix, keys) in SETTINGS {
        let docs = if prefix == LOCAL {
            accounts.as_slice()
        } else {
            std::slice::from_ref(&global)
        };
        for &key in keys {
            let path = format!("{prefix}/{key}");
            let values = docs
                .iter()
                .map(|d| vdf::get(d, &path))
                .collect::<Result<Vec<_>>>()?;
            if let Some(Some(v)) = values.first()
                && allowed(key, v)
                && values.iter().all(|x| x == &Some(*v))
            {
                profile[path] = json!(v);
            }
        }
    }
    // Normalize the installed, versioned Windows default. Never export
    // account-specific mappings or an arbitrary client branch string.
    if vdf::get(&global, &format!("{GLOBAL}/CompatToolMapping/0/name"))?
        .is_some_and(|s| s.starts_with("proton-cachyos-"))
    {
        profile["windowsTool"] = json!(ID);
    }
    if fs::read(steam.join("package/beta")).is_ok_and(|s| s == b"publicbeta") {
        profile["beta"] = json!("publicbeta");
    }
    if steam.join("steamrt64/steam").is_file()
        && !steam.join(".steam-disable-steamrt64-client").exists()
    {
        profile["client"] = json!("steamrt3c");
    }
    Ok(profile)
}
fn merge(mut s: String, local: bool, profile: &Value) -> Result<String> {
    for &(prefix, keys) in SETTINGS {
        if (prefix == LOCAL) != local {
            continue;
        }
        for &key in keys {
            let path = format!("{prefix}/{key}");
            if let Some(value) = profile[&path].as_str() {
                if !allowed(key, value) {
                    return Err(invalid("Invalid Steam profile value"));
                }
                vdf::set(&mut s, &path, value)?;
            }
        }
    }
    if !local {
        for (key, value) in [("name", ID), ("priority", "75"), ("config", "")] {
            vdf::set(
                &mut s,
                &format!("{GLOBAL}/CompatToolMapping/0/{key}"),
                value,
            )?;
        }
    }
    Ok(s)
}
struct Change {
    path: PathBuf,
    old: Option<Vec<u8>>,
    new: Vec<u8>,
}
fn plan(steam: &Path, profile: &Value) -> Result<Vec<Change>> {
    let mut changes = vec![];
    let global = steam.join("config/config.vdf");
    let beta = steam.join("package/beta");
    for p in [global.clone(), beta.clone()]
        .into_iter()
        .chain(locals(steam)?)
    {
        if p.is_symlink() || p.parent().unwrap().is_symlink() {
            return Err(invalid("Unsafe Steam configuration path"));
        }
        let exists = p.try_exists()?;
        let original = if exists { fs::read(&p)? } else { vec![] };
        let next = if p == beta {
            b"publicbeta".to_vec()
        } else {
            merge(
                String::from_utf8(original.clone())
                    .map_err(|_| invalid("Steam VDF is not UTF-8"))?,
                p != global,
                profile,
            )?
            .into_bytes()
        };
        if original != next {
            changes.push(Change {
                path: p,
                old: exists.then_some(original),
                new: next,
            })
        }
    }
    Ok(changes)
}
fn apply(root: &Path, steam: &Path, dir: &Path, op: &str) -> Result<()> {
    closed()?;
    let _lock = if op != "check" {
        state::private_directory(dir)?;
        Some(state::lock(&dir.join("lock"), Duration::from_secs(3))?)
    } else {
        None
    };
    if matches!(op, "rollback" | "update" | "scheduled") {
        return proton::manage(root, steam, dir, op);
    }
    let profile: Value = serde_json::from_slice(&fs::read(root.join("config/steam.json"))?)?;
    if profile["windowsTool"] != ID
        || profile["beta"] != "publicbeta"
        || profile["client"] != "steamrt3c"
    {
        return Err(invalid(
            "Expected the DF SteamRT3 public beta and Proton-CachyOS profile",
        ));
    }
    let changes = plan(steam, &profile)?;
    let sentinel = steam.join(".steam-disable-steamrt64-client");
    if sentinel.is_symlink() {
        return Err(invalid("Unsafe Steam runtime sentinel"));
    }
    if op == "check" {
        let link = steam.join("compatibilitytools.d").join(ID);
        if link.try_exists()? {
            proton::verify(&link.canonicalize()?)?;
            println!("Stable Windows compatibility manifest verified");
        } else {
            println!("Stable Proton tool pending installation")
        }
        println!(
            "{} configuration changes pending. SteamRT3 opt-out: {}",
            changes.len(),
            sentinel.exists()
        );
        return Ok(());
    }

    proton::manage(root, steam, dir, op)?;
    let backup = dir.join("backups").join(stamp().to_string());
    for Change { path, old, new } in changes {
        closed()?;
        if path.is_symlink() {
            return Err(invalid("Steam configuration replaced by symlink"));
        }
        if let Some(old) = old {
            if fs::read(&path)? != old {
                return Err(invalid("Steam configuration changed during preparation"));
            }
            let dest = backup.join(path.strip_prefix(steam).unwrap());
            state::private_directory(dest.parent().unwrap())?;
            state::atomic(&dest, &old, 0o600)?;
        } else if path.try_exists()? {
            return Err(invalid("Steam configuration appeared during preparation"));
        }
        fs::create_dir_all(path.parent().unwrap())?;
        closed()?;
        state::atomic(&path, &new, 0o600)?;
    }
    if sentinel.is_file() {
        closed()?;
        state::private_directory(&backup)?;
        state::atomic(
            &backup.join("steamrt-opt-out"),
            &fs::read(&sentinel)?,
            0o600,
        )?;
        fs::remove_file(sentinel)?;
    }
    state::atomic(
        &dir.join("accounts"),
        locals(steam)?.len().to_string().as_bytes(),
        0o600,
    )?;
    Ok(())
}
pub fn run(root: &Path, args: &[String]) -> Result<()> {
    let (steam, dir) = paths()?;
    match args.first().map(String::as_str).filter(|_| args.len() == 1) {
        Some("enroll") => enroll(root),
        Some("export") => {
            closed()?;
            println!("{}", serde_json::to_string_pretty(&export(&steam)?)?);
            Ok(())
        }
        Some("history") => {
            println!(
                "{}",
                if dir.join("history.json").exists() {
                    fs::read_to_string(dir.join("history.json"))?
                } else {
                    "[]".into()
                }
            );
            Ok(())
        }
        Some(op @ ("apply" | "update" | "rollback" | "check")) => apply(root, &steam, &dir, op),
        _ => Err(invalid(
            "Usage: foundation steam export|check|apply|enroll|update|rollback|history",
        )),
    }
}

pub(crate) fn enroll(root: &Path) -> Result<()> {
    let (steam, dir) = paths()?;
    state::private_directory(&dir)?;
    state::atomic(&dir.join("enabled"), b"1", 0o600)?;
    state::atomic(&dir.join("pending"), b"1", 0o600)?;
    if closed().is_err() {
        println!("Steam setup deferred until the client exits.");
        return Ok(());
    }
    apply(root, &steam, &dir, "apply")?;
    fs::remove_file(dir.join("pending"))?;
    Ok(())
}

// Run without privileges in the session. A client running during a maintenance
// transaction leaves the report pending for the next timer tick.
pub(crate) fn maintain(root: &Path, completed: Option<u64>) -> Result<()> {
    let (steam, dir) = paths()?;
    if !dir.join("enabled").is_file() || closed().is_err() {
        return Ok(());
    }
    let pending = dir.join("pending");
    let count = locals(&steam)?.len().to_string();
    if pending.exists() || fs::read_to_string(dir.join("accounts")).ok().as_ref() != Some(&count) {
        apply(root, &steam, &dir, "apply")?;
        if pending.exists() {
            fs::remove_file(pending)?
        }
    }
    let marker = dir.join("last-maintenance");
    let last = fs::read_to_string(&marker)
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or_default();
    if let Some(at) = completed.filter(|t| *t > last) {
        apply(root, &steam, &dir, "scheduled")?;
        state::atomic(&marker, at.to_string().as_bytes(), 0o600)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn scratch(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("df-steam-{}-{label}", std::process::id()));
        fs::create_dir(&path).unwrap();
        path
    }
    #[test]
    fn export_is_allowlisted_and_excludes_account_state() {
        let root = scratch("export");
        fs::create_dir(root.join("config")).unwrap();
        fs::write(root.join("config/config.vdf"),r#""InstallConfigStore" { "Software" { "Valve" { "Steam" { "Rate" "30000" "Token" "private" "CellIDServerOverride" "/home/secret" "CompatToolMapping" {"444" {"name" "custom"}} } } } }"#).unwrap();
        for (id, motion) in [("123", "1"), ("456", "0")] {
            let dir = root.join("userdata").join(id).join("config");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("localconfig.vdf"),format!(r#""UserLocalConfigStore" {{ "LibraryLowPerfMode" "1" "Accessibility" {{ "ReduceMotion" "{motion}" }} "AccountName" "private" }}"#)).unwrap();
        }
        assert_eq!(
            export(&root).unwrap(),
            json!({"InstallConfigStore/Software/Valve/Steam/Rate":"30000","UserLocalConfigStore/LibraryLowPerfMode":"1"})
        );
        fs::remove_dir_all(root).unwrap()
    }
    #[test]
    fn profile_merges_only_global_mapping() {
        let profile: Value =
            serde_json::from_str(include_str!("../../../../config/steam.json")).unwrap();
        let game = r#""730" { "name" "native" "config" "" "priority" "250" }"#;
        let input = format!(
            r#""InstallConfigStore" {{ "Software" {{ "Valve" {{ "Steam" {{ "CompatToolMapping" {{ {game} "0" {{ "name" "old" }} }} }} }} }} }}"#
        );
        let out = merge(input, false, &profile).unwrap();
        assert!(out.contains(game));
        assert_eq!(
            vdf::get(&out, &format!("{GLOBAL}/CompatToolMapping/0/name")).unwrap(),
            Some(ID)
        );
        assert_eq!(merge(out.clone(), false, &profile).unwrap(), out);
        let opts = r#""Apps" { "99" { "LaunchOptions" "env TEST=1 %command%" } }"#;
        let local = merge(
            format!(r#""UserLocalConfigStore" {{ {opts} }}"#),
            true,
            &profile,
        )
        .unwrap();
        assert!(local.contains(opts));
        assert!(!local.contains(ID));
        assert_eq!(merge(local.clone(), true, &profile).unwrap(), local);
    }
    #[test]
    fn refuses_active_client_and_malformed_vdf() {
        let root = scratch("guard");
        fs::create_dir(root.join("42")).unwrap();
        fs::write(root.join("42/comm"), "steamwebhelper\n").unwrap();
        assert!(check_processes(&root).is_err());
        fs::write(root.join("42/comm"), "other\n").unwrap();
        check_processes(&root).unwrap();
        fs::create_dir(root.join("config")).unwrap();
        let file = root.join("config/config.vdf");
        fs::write(&file, b"\"broken\" {").unwrap();
        assert!(plan(&root, &json!({})).is_err());
        assert_eq!(fs::read(file).unwrap(), b"\"broken\" {");
        fs::remove_dir_all(root).unwrap()
    }
    #[test]
    fn fresh_client_seeds_beta_without_creating_accounts() {
        let root = scratch("fresh");
        let edits = plan(&root, &json!({})).unwrap();
        assert_eq!(edits.len(), 2);
        assert_eq!(edits[1].new, b"publicbeta");
        assert!(!root.join("userdata").exists());
        fs::remove_dir_all(root).unwrap()
    }
}
