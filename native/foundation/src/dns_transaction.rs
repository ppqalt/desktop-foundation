//! Reversible, explicitly targeted NetworkManager DNS changes.
use crate::{Result, dns_proxy, invalid, process, state};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    net::IpAddr,
    path::{Path, PathBuf},
    time::Duration,
};

const PROPERTIES: [&str; 5] = [
    "connection.dns-over-tls",
    "ipv4.dns",
    "ipv4.ignore-auto-dns",
    "ipv6.dns",
    "ipv6.ignore-auto-dns",
];
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Settings {
    tls: String,
    dns4: String,
    auto4: String,
    dns6: String,
    auto6: String,
}
impl Settings {
    fn values(&self) -> [&str; 5] {
        [&self.tls, &self.dns4, &self.auto4, &self.dns6, &self.auto6]
    }
}
#[derive(Debug, Serialize, Deserialize)]
struct Journal {
    version: u8,
    uuid: String,
    original: Settings,
    desired: Settings,
    device: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending: Option<Settings>,
}
trait Backend {
    fn uses_quic(&self) -> bool {
        false
    }
    fn prepare(&self) -> Result<()> {
        Ok(())
    }
    fn settings(&self, uuid: &str) -> Result<Settings>;
    fn change(&self, uuid: &str, s: &Settings) -> Result<()>;
    fn reapply(&self, uuid: &str, device: &str) -> Result<String>;
    fn verify(&self, device: &str, desired: &Settings) -> Result<()>;
}
struct NetworkManager {
    quic: bool,
    setup: dns_proxy::Setup,
}
fn command(args: &[String]) -> Result<String> {
    let output = process::run(args, None, Duration::from_secs(20), true)?;
    if !output.status.success() {
        return Err(invalid(format!(
            "{} failed: {}",
            args[0],
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}
fn nm(args: &[&str]) -> Result<String> {
    let mut cmd = vec!["nmcli".to_owned(), "--wait".into(), "10".into()];
    cmd.extend(args.iter().map(|s| (*s).to_owned()));
    command(&cmd)
}
impl Backend for NetworkManager {
    fn uses_quic(&self) -> bool {
        self.quic
    }

    fn prepare(&self) -> Result<()> {
        if self.quic {
            dns_proxy::ensure(self.setup)?;
        }
        Ok(())
    }

    fn settings(&self, uuid: &str) -> Result<Settings> {
        let get = |field| {
            nm(&[
                "--escape",
                "no",
                "--get-values",
                field,
                "connection",
                "show",
                "uuid",
                uuid,
            ])
        };
        Ok(Settings {
            tls: get(PROPERTIES[0])?,
            dns4: get(PROPERTIES[1])?,
            auto4: get(PROPERTIES[2])?,
            dns6: get(PROPERTIES[3])?,
            auto6: get(PROPERTIES[4])?,
        })
    }
    fn change(&self, uuid: &str, s: &Settings) -> Result<()> {
        let mut args = vec!["connection", "modify", "uuid", uuid];
        for (key, value) in PROPERTIES.iter().zip(s.values()) {
            args.extend([*key, value]);
        }
        nm(&args)?;
        Ok(())
    }
    fn reapply(&self, uuid: &str, _device: &str) -> Result<String> {
        let device = active_device(uuid)?;
        nm(&["device", "reapply", &device])?;
        Ok(device)
    }
    fn verify(&self, device: &str, desired: &Settings) -> Result<()> {
        if self.quic {
            return verify_quic_link(device);
        }
        let status = command(&["resolvectl".into(), "status".into(), device.into()])?;
        if desired.tls == "2" && !status.split_whitespace().any(|s| s == "+DNSOverTLS") {
            return Err(invalid("The active connection did not report DNS-over-TLS"));
        }
        command(&verification_query(device))?;
        Ok(())
    }
}
fn verification_query(device: &str) -> Vec<String> {
    [
        "resolvectl",
        "query",
        "--cache=no",
        "--protocol=dns",
        "--interface",
        device,
        "example.com",
    ]
    .iter()
    .map(|value| (*value).to_owned())
    .collect()
}
fn verify_quic_link(device: &str) -> Result<()> {
    let output = command(&crate::install::words(&["resolvectl", "dns", device]))?;
    let servers = output
        .lines()
        .next()
        .and_then(|line| line.split_once(':'))
        .map_or("", |(_, servers)| servers);
    if servers.trim().is_empty()
        || !servers
            .split_whitespace()
            .all(|server| dns_proxy::LOOPBACK.contains(&server))
    {
        return Err(invalid(
            "The active link did not report only local Blocky DNS listeners",
        ));
    }
    let mut query = verification_query(device);
    query.pop();
    query.extend(crate::install::words(&[
        "--type=TXT",
        "--legend=no",
        dns_proxy::PROTOCOL_QUERY,
    ]));
    if !dns_proxy::quad9_quic_answer(&command(&query)?) {
        return Err(invalid(
            "The active link did not report DNS-over-QUIC to Quad9",
        ));
    }
    Ok(())
}

pub(crate) fn verify_quic(uuid: &str) -> Result<Value> {
    if !valid_uuid(uuid) {
        return Err(invalid("A NetworkManager connection UUID is required"));
    }
    let device = active_device(uuid)?;
    verify_quic_link(&device)?;
    Ok(json!({"connection":uuid,"device":device,"provider":"quad9","transport":"quic"}))
}
fn valid_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, c)| {
            if [8, 13, 18, 23].contains(&i) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}
fn directory() -> Result<PathBuf> {
    Ok(state::xdg("XDG_STATE_HOME", ".local/state")?.join("desktop-foundation/dns"))
}

fn journal_path(dir: &Path, uuid: &str) -> PathBuf {
    dir.join(format!("{uuid}.json"))
}
pub fn journals() -> Result<Vec<String>> {
    let dir = directory()?;
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut uuids = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "json")
            && let Some(uuid) = path
                .file_stem()
                .and_then(|name| name.to_str())
                .filter(|s| valid_uuid(s))
        {
            uuids.push(uuid.to_owned());
        }
    }
    uuids.sort();
    Ok(uuids)
}
fn save(dir: &Path, j: &Journal) -> Result<()> {
    state::atomic(&journal_path(dir, &j.uuid), &serde_json::to_vec(j)?, 0o600)
}
fn load(dir: &Path, uuid: &str) -> Result<Journal> {
    let data = fs::read(journal_path(dir, uuid))?;
    if data.len() > 65536 {
        return Err(invalid("DNS journal is too large"));
    }
    let j: Journal = serde_json::from_slice(&data)?;
    if j.version != 1 || j.uuid != uuid {
        return Err(invalid("Invalid DNS journal"));
    }
    Ok(j)
}
fn equal(a: &Settings, b: &Settings) -> bool {
    fn tls(s: &str) -> &str {
        match s {
            "yes" | "2" => "2",
            "no" | "0" => "0",
            "opportunistic" | "1" => "1",
            "default" | "-1" => "-1",
            _ => s,
        }
    }
    fn list(s: &str) -> Vec<&str> {
        s.split([',', '\n'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect()
    }
    tls(&a.tls) == tls(&b.tls)
        && list(&a.dns4) == list(&b.dns4)
        && a.auto4 == b.auto4
        && list(&a.dns6) == list(&b.dns6)
        && a.auto6 == b.auto6
}
fn restore<B: Backend>(backend: &B, dir: &Path, uuid: &str) -> Result<()> {
    let journal = load(dir, uuid)?;
    let current = backend.settings(uuid)?;
    if equal(&current, &journal.original) {
        if !journal.device.is_empty() {
            backend.reapply(uuid, &journal.device)?;
        }
        fs::remove_file(journal_path(dir, uuid))?;
        return Ok(());
    }
    if !equal(&current, &journal.desired)
        && !journal
            .pending
            .as_ref()
            .is_some_and(|pending| equal(&current, pending))
    {
        return Err(invalid(
            "DNS settings changed outside Foundation; refusing to overwrite them. The original settings remain in the journal.",
        ));
    }
    backend.change(uuid, &journal.original)?;
    if !journal.device.is_empty() {
        backend.reapply(uuid, &journal.device)?;
    }
    if !equal(&backend.settings(uuid)?, &journal.original) {
        return Err(invalid(
            "DNS restoration could not be verified; journal retained",
        ));
    }
    fs::remove_file(journal_path(dir, uuid))?;
    Ok(())
}
fn write_and_verify<B: Backend>(
    backend: &B,
    uuid: &str,
    device: &str,
    target: &Settings,
) -> Result<()> {
    backend.change(uuid, target)?;
    if !equal(&backend.settings(uuid)?, target) {
        return Err(invalid(
            "NetworkManager did not retain the requested DNS settings",
        ));
    }
    let active_device = backend.reapply(uuid, device)?;
    backend.verify(&active_device, target)
}

fn legacy_default_migration(previous: &Settings, target: &Settings, quic: bool) -> bool {
    let settings = |addresses: &[&str], tls_name| {
        let servers = addresses
            .iter()
            .map(|ip| ip.parse().unwrap())
            .collect::<Vec<_>>();
        desired(&servers, tls_name, "tls").expect("built-in TLS settings")
    };
    use crate::dns::{ADGUARD_SERVERS, ADGUARD_TLS, QUAD9_SERVERS, QUAD9_TLS};
    let adguard = settings(&ADGUARD_SERVERS, ADGUARD_TLS);
    let quad9_ipv4 = settings(&QUAD9_SERVERS[..2], QUAD9_TLS);
    let quad9 = settings(&QUAD9_SERVERS, QUAD9_TLS);
    let older_default = equal(previous, &adguard) || equal(previous, &quad9_ipv4);
    (older_default && equal(target, &quad9))
        || (quic && (older_default || equal(previous, &quad9)) && is_quic_profile(target))
}

fn prepare_connection<B: Backend>(backend: &B, uuid: &str, expected: &Settings) -> Result<()> {
    backend.prepare()?;
    if !equal(&backend.settings(uuid)?, expected) {
        return Err(invalid(
            "DNS settings changed during preparation; preserving the connection",
        ));
    }
    Ok(())
}

fn apply<B: Backend>(
    backend: &B,
    dir: &Path,
    uuid: &str,
    device: &str,
    desired: Settings,
) -> Result<()> {
    let path = journal_path(dir, uuid);
    if path.try_exists()? {
        let mut existing = load(dir, uuid)?;
        let current = backend.settings(uuid)?;
        if existing.pending.is_none()
            && equal(&current, &existing.desired)
            && equal(&desired, &existing.desired)
        {
            prepare_connection(backend, uuid, &current)?;
            backend.verify(device, &existing.desired)?;
            return Ok(());
        }
        if legacy_default_migration(&existing.desired, &desired, backend.uses_quic())
            && existing
                .pending
                .as_ref()
                .is_none_or(|pending| equal(pending, &desired))
        {
            let operation = if equal(&current, &desired) {
                if existing.pending.is_some() {
                    // Resume our own interrupted handoff, including a failed
                    // proxy activation or an unapplied NetworkManager change.
                    prepare_connection(backend, uuid, &current).and_then(|()| {
                        let active_device = backend.reapply(uuid, device)?;
                        backend.verify(&active_device, &desired)
                    })
                } else {
                    // An already working Hello setup can be adopted in place.
                    prepare_connection(backend, uuid, &current)?;
                    backend.verify(device, &desired)?;
                    Ok(())
                }
            } else if equal(&current, &existing.desired) {
                prepare_connection(backend, uuid, &current)?;
                existing.pending = Some(desired.clone());
                save(dir, &existing)?;
                write_and_verify(backend, uuid, device, &desired)
            } else {
                return Err(invalid(
                    "DNS settings changed outside Foundation; preserving the connection and journal",
                ));
            };
            if let Err(error) = operation {
                let current = backend.settings(uuid)?;
                if !equal(&current, &desired) && !equal(&current, &existing.desired) {
                    return Err(invalid(format!(
                        "DNS migration failed: {error}; settings changed, journal retained"
                    )));
                }
                backend.change(uuid, &existing.desired)?;
                backend.reapply(uuid, device)?;
                if !equal(&backend.settings(uuid)?, &existing.desired) {
                    return Err(invalid(
                        "DNS migration rollback could not be verified; journal retained",
                    ));
                }
                existing.pending = None;
                save(dir, &existing)?;
                return Err(invalid(format!(
                    "DNS migration failed and prior settings were restored: {error}"
                )));
            }
            existing.desired = desired;
            existing.pending = None;
            existing.device = device.into();
            return save(dir, &existing);
        }
        return Err(invalid(
            "This connection already has a DNS journal; restore it before applying another configuration",
        ));
    }
    let original = backend.settings(uuid)?;
    prepare_connection(backend, uuid, &original)?;
    let already_set = equal(&original, &desired);
    if already_set {
        backend.verify(device, &desired)?;
    }
    let journal = Journal {
        version: 1,
        uuid: uuid.into(),
        original,
        desired,
        device: device.into(),
        pending: None,
    };
    save(dir, &journal)?;
    if already_set {
        return Ok(());
    }
    let operation = write_and_verify(backend, uuid, device, &journal.desired);
    if let Err(error) = operation {
        return match restore(backend, dir, uuid) {
            Ok(()) => Err(invalid(format!(
                "DNS application failed and settings were restored: {error}"
            ))),
            Err(restore_error) => Err(invalid(format!(
                "DNS application failed: {error}; recovery required: {restore_error}"
            ))),
        };
    }
    Ok(())
}
fn desired(servers: &[IpAddr], tls_name: &str, transport: &str) -> Result<Settings> {
    if !matches!(transport, "tls" | "plaintext") {
        return Err(invalid(
            "The direct NetworkManager backend supports TLS and plaintext DNS",
        ));
    }
    let encode = |v: &IpAddr| {
        if transport == "tls" {
            format!("{v}#{tls_name}")
        } else {
            v.to_string()
        }
    };
    Ok(Settings {
        tls: if transport == "tls" { "2" } else { "0" }.into(),
        dns4: servers
            .iter()
            .filter(|v| v.is_ipv4())
            .map(encode)
            .collect::<Vec<_>>()
            .join(","),
        auto4: "yes".into(),
        dns6: servers
            .iter()
            .filter(|v| v.is_ipv6())
            .map(encode)
            .collect::<Vec<_>>()
            .join(","),
        auto6: "yes".into(),
    })
}
fn quic_profile(ipv4: bool, ipv6: bool) -> Settings {
    Settings {
        tls: "0".into(),
        dns4: if ipv4 { dns_proxy::LOOPBACK[0] } else { "" }.into(),
        auto4: "yes".into(),
        dns6: if ipv6 { dns_proxy::LOOPBACK[1] } else { "" }.into(),
        auto6: "yes".into(),
    }
}

fn is_quic_profile(settings: &Settings) -> bool {
    let ipv4 = !settings.dns4.is_empty();
    let ipv6 = !settings.dns6.is_empty();
    (ipv4 || ipv6) && equal(settings, &quic_profile(ipv4, ipv6))
}

fn quic_target(uuid: &str) -> Result<Settings> {
    let enabled = |field| {
        let method = nm(&["-g", field, "connection", "show", "uuid", uuid])?;
        Ok::<_, crate::Error>(!matches!(method.as_str(), "disabled" | "ignore" | ""))
    };
    let ipv4 = enabled("ipv4.method")?;
    let ipv6 = enabled("ipv6.method")?;
    if !ipv4 && !ipv6 {
        return Err(invalid("This connection has neither IPv4 nor IPv6 enabled"));
    }
    Ok(quic_profile(ipv4, ipv6))
}

fn ensure_backend() -> Result<()> {
    let active = |service: &str| {
        command(&["systemctl".into(), "is-active".into(), service.into()])
            .is_ok_and(|v| v == "active")
    };
    if !active("NetworkManager.service") || !active("systemd-resolved.service") {
        return Err(invalid(
            "DNS management requires active NetworkManager and systemd-resolved",
        ));
    }
    if !resolved_plugin_configured()? {
        return Err(invalid(
            "NetworkManager is not explicitly using systemd-resolved; refusing to apply DNS",
        ));
    }
    let resolv = fs::read_to_string("/etc/resolv.conf")?;
    let servers: Vec<_> = resolv
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            if fields.next() == Some("nameserver") {
                fields.next()
            } else {
                None
            }
        })
        .collect();
    if servers.is_empty()
        || servers
            .iter()
            .any(|s| !matches!(*s, "127.0.0.53" | "127.0.0.54"))
    {
        return Err(invalid(
            "System resolver is not exclusively using the systemd-resolved stub",
        ));
    }
    Ok(())
}

pub(crate) fn resolved_plugin_configured() -> Result<bool> {
    let config = command(&["NetworkManager".into(), "--print-config".into()])?;
    let mut in_main = false;
    let mut resolved_plugin = false;
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') && line.ends_with(']') {
            in_main = line == "[main]";
        } else if in_main && line.starts_with("dns=") {
            resolved_plugin = line == "dns=systemd-resolved";
        }
    }
    Ok(resolved_plugin)
}
fn active_device(uuid: &str) -> Result<String> {
    let kind = nm(&["-g", "connection.type", "connection", "show", "uuid", uuid])?;
    if kind == "wireguard" || kind == "vpn" {
        return Err(invalid("Refusing to modify a VPN connection"));
    }
    let vpn = nm(&[
        "-g",
        "GENERAL.VPN",
        "connection",
        "show",
        "--active",
        "uuid",
        uuid,
    ])?;
    if vpn != "no" {
        return Err(invalid("Refusing to modify a VPN connection"));
    }
    let device = nm(&[
        "-g",
        "GENERAL.DEVICES",
        "connection",
        "show",
        "--active",
        "uuid",
        uuid,
    ])?;
    if device.is_empty() || device.contains([',', '\n']) {
        return Err(invalid("Connection must have exactly one active device"));
    }
    Ok(device)
}
pub fn default_connection() -> Result<String> {
    let active = nm(&["-t", "-f", "UUID,TYPE", "connection", "show", "--active"])?;
    let mut candidates = Vec::new();
    for line in active.lines().take(256) {
        let Some((uuid, kind)) = line.split_once(':') else {
            continue;
        };
        if !valid_uuid(uuid) || kind == "vpn" || kind == "wireguard" {
            continue;
        }
        if active_device(uuid).is_err() {
            continue;
        }
        let default4 = nm(&[
            "-g",
            "GENERAL.DEFAULT",
            "connection",
            "show",
            "--active",
            "uuid",
            uuid,
        ])?;
        let default6 = nm(&[
            "-g",
            "GENERAL.DEFAULT6",
            "connection",
            "show",
            "--active",
            "uuid",
            uuid,
        ])?;
        if default4 == "yes" || default6 == "yes" {
            candidates.push(uuid.to_owned());
        }
    }
    match candidates.as_slice() {
        [uuid] => Ok(uuid.clone()),
        [] => Err(invalid(
            "No active non-VPN default connection found; select a connection UUID explicitly",
        )),
        _ => Err(invalid(
            "Multiple default connections found; select a connection UUID explicitly",
        )),
    }
}
fn connection_device(uuid: &str) -> Result<String> {
    if !valid_uuid(uuid) {
        return Err(invalid("A NetworkManager connection UUID is required"));
    }
    ensure_backend()?;
    active_device(uuid)
}

pub(crate) fn apply_connection(
    uuid: &str,
    servers: &[IpAddr],
    tls_name: &str,
    transport: &str,
) -> Result<Value> {
    let quic = transport == "quic";
    let device = connection_device(uuid)?;
    let target = if quic {
        quic_target(uuid)?
    } else {
        desired(servers, tls_name, transport)?
    };
    let dir = directory()?;
    state::private_directory(&dir)?;
    let _lock = state::lock(&dir.join("lock"), Duration::from_secs(5))?;
    apply(
        &NetworkManager {
            quic,
            setup: dns_proxy::Setup::Terminal,
        },
        &dir,
        uuid,
        &device,
        target,
    )?;
    Ok(
        json!({"applied":true,"connection":uuid,"device":device,"transport":transport,
        "scope":"selected connection only; VPN and other connections retain their own DNS"}),
    )
}

pub(crate) fn restore_connection(uuid: &str) -> Result<Value> {
    if !valid_uuid(uuid) {
        return Err(invalid("A NetworkManager connection UUID is required"));
    }
    let dir = directory()?;
    state::private_directory(&dir)?;
    let _lock = state::lock(&dir.join("lock"), Duration::from_secs(5))?;
    let backend = NetworkManager {
        quic: false,
        setup: dns_proxy::Setup::Terminal,
    };
    restore(&backend, &dir, uuid)?;
    Ok(json!({"restored":true,"connection":uuid}))
}

fn migration_candidate(journal: &Journal, current: &Settings, target: &Settings) -> bool {
    (equal(&journal.desired, target) || legacy_default_migration(&journal.desired, target, true))
        && (equal(current, &journal.desired) || equal(current, target))
}

/// Reconcile enrolled connections that are currently active.
pub(crate) fn reconcile_quic(setup: dns_proxy::Setup) -> Result<()> {
    let dir = directory()?;
    let backend = NetworkManager { quic: true, setup };
    for uuid in journals()? {
        let Ok(device) = active_device(&uuid) else {
            continue;
        };
        let _guard = state::lock(&dir.join("lock"), Duration::from_secs(5))?;
        if !journal_path(&dir, &uuid).try_exists()? {
            continue;
        }
        let target = quic_target(&uuid)?;
        let journal = load(&dir, &uuid)?;
        if !migration_candidate(&journal, &backend.settings(&uuid)?, &target) {
            continue;
        }
        ensure_backend()?;
        apply(&backend, &dir, &uuid, &device, target)?;
        println!("Quad9 over QUIC verified for {device}.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::{Cell, RefCell},
        sync::atomic::{AtomicU64, Ordering},
    };
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    const UUID: &str = "00000000-0000-0000-0000-000000000001";
    struct Fake {
        current: RefCell<Settings>,
        fail_prepare: Cell<bool>,
        fail_verify: Cell<bool>,
        quic: Cell<bool>,
        writes: Cell<u32>,
        active_device: RefCell<Option<String>>,
        verified_device: RefCell<String>,
    }
    impl Backend for Fake {
        fn uses_quic(&self) -> bool {
            self.quic.get()
        }
        fn prepare(&self) -> Result<()> {
            if self.fail_prepare.get() {
                return Err(invalid("fixture proxy unavailable"));
            }
            Ok(())
        }
        fn settings(&self, _: &str) -> Result<Settings> {
            Ok(self.current.borrow().clone())
        }
        fn change(&self, _: &str, s: &Settings) -> Result<()> {
            *self.current.borrow_mut() = s.clone();
            self.writes.set(self.writes.get() + 1);
            Ok(())
        }
        fn reapply(&self, _: &str, device: &str) -> Result<String> {
            Ok(self
                .active_device
                .borrow()
                .clone()
                .unwrap_or_else(|| device.into()))
        }
        fn verify(&self, device: &str, _: &Settings) -> Result<()> {
            *self.verified_device.borrow_mut() = device.into();
            if self.fail_verify.get() {
                Err(invalid("offline"))
            } else {
                Ok(())
            }
        }
    }
    fn fixture() -> (PathBuf, Fake, Settings) {
        let dir = std::env::temp_dir().join(format!(
            "df-dns-test-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        let original = Settings {
            tls: "-1".into(),
            dns4: "192.0.2.1".into(),
            auto4: "no".into(),
            dns6: String::new(),
            auto6: "no".into(),
        };
        let backend = Fake {
            current: RefCell::new(original.clone()),
            fail_prepare: Cell::new(false),
            fail_verify: Cell::new(false),
            quic: Cell::new(false),
            writes: Cell::new(0),
            active_device: RefCell::new(None),
            verified_device: RefCell::new(String::new()),
        };
        (dir, backend, original)
    }
    fn target() -> Settings {
        desired(&["9.9.9.9".parse().unwrap()], "dns.quad9.net", "tls").unwrap()
    }
    #[test]
    fn applies_idempotently_and_restores_original() {
        let (dir, backend, original) = fixture();
        apply(&backend, &dir, UUID, "test0", target()).unwrap();
        apply(&backend, &dir, UUID, "test0", target()).unwrap();
        assert_eq!(backend.writes.get(), 1);
        assert!(journal_path(&dir, UUID).exists());
        restore(&backend, &dir, UUID).unwrap();
        assert_eq!(*backend.current.borrow(), original);
        assert!(!journal_path(&dir, UUID).exists());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn failure_rolls_back_and_external_edits_are_preserved() {
        let (dir, backend, original) = fixture();
        backend.fail_verify.set(true);
        assert!(apply(&backend, &dir, UUID, "test0", target()).is_err());
        assert_eq!(*backend.current.borrow(), original);
        assert!(!journal_path(&dir, UUID).exists());
        backend.fail_verify.set(false);
        apply(&backend, &dir, UUID, "test0", target()).unwrap();
        backend.current.borrow_mut().dns4 = "198.51.100.1".into();
        assert!(restore(&backend, &dir, UUID).is_err());
        assert_eq!(backend.current.borrow().dns4, "198.51.100.1");
        assert!(journal_path(&dir, UUID).exists());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn moves_the_old_default_to_dual_stack_quad9_and_keeps_the_original_backup() {
        let adguard = desired(
            &[
                "94.140.14.14".parse().unwrap(),
                "94.140.15.15".parse().unwrap(),
            ],
            "dns.adguard-dns.com",
            "tls",
        )
        .unwrap();
        let quad9 = desired(
            &["9.9.9.9", "149.112.112.112", "2620:fe::fe", "2620:fe::9"]
                .map(|ip| ip.parse().unwrap()),
            "dns.quad9.net",
            "tls",
        )
        .unwrap();
        for current_already_quad9 in [false, true] {
            let (dir, backend, original) = fixture();
            apply(&backend, &dir, UUID, "test0", adguard.clone()).unwrap();
            if current_already_quad9 {
                backend.change(UUID, &quad9).unwrap();
            } else {
                backend.fail_verify.set(true);
                assert!(apply(&backend, &dir, UUID, "test0", quad9.clone()).is_err());
                assert_eq!(*backend.current.borrow(), adguard);
                assert_eq!(load(&dir, UUID).unwrap().original, original);
                backend.fail_verify.set(false);
            }
            let writes = backend.writes.get();
            apply(&backend, &dir, UUID, "test0", quad9.clone()).unwrap();
            assert_eq!(
                backend.writes.get(),
                writes + u32::from(!current_already_quad9)
            );
            assert_eq!(*backend.current.borrow(), quad9);
            assert_eq!(load(&dir, UUID).unwrap().original, original);
            restore(&backend, &dir, UUID).unwrap();
            assert_eq!(*backend.current.borrow(), original);
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn migrates_quad9_tls_to_quic_without_losing_restore_or_overwriting_external_dns() {
        let (dir, backend, original) = fixture();
        let official = crate::dns::QUAD9_SERVERS.map(|ip| ip.parse().unwrap());
        let dot = desired(&official, crate::dns::QUAD9_TLS, "tls").unwrap();
        let doq = quic_profile(true, true);
        apply(&backend, &dir, UUID, "test0", dot.clone()).unwrap();
        let writes = backend.writes.get();
        // A plaintext override pointing to localhost is not a QUIC migration.
        assert!(apply(&backend, &dir, UUID, "test0", doq.clone()).is_err());
        backend.quic.set(true);
        backend.fail_prepare.set(true);
        assert!(apply(&backend, &dir, UUID, "test0", doq.clone()).is_err());
        assert_eq!(backend.writes.get(), writes);
        assert_eq!(*backend.current.borrow(), dot);

        backend.fail_prepare.set(false);
        backend.fail_verify.set(true);
        assert!(apply(&backend, &dir, UUID, "test0", doq.clone()).is_err());
        assert_eq!(*backend.current.borrow(), dot);
        assert_eq!(load(&dir, UUID).unwrap().original, original);

        backend.fail_verify.set(false);
        backend.current.borrow_mut().dns4 = "192.0.2.9".into();
        let external = backend.current.borrow().clone();
        assert!(!migration_candidate(
            &load(&dir, UUID).unwrap(),
            &external,
            &doq
        ));
        assert!(apply(&backend, &dir, UUID, "test0", doq.clone()).is_err());
        assert_eq!(*backend.current.borrow(), external);

        *backend.current.borrow_mut() = dot;
        apply(&backend, &dir, UUID, "test0", doq.clone()).unwrap();
        let writes = backend.writes.get();
        apply(&backend, &dir, UUID, "test0", doq.clone()).unwrap();
        assert_eq!(backend.writes.get(), writes);
        assert_eq!(*backend.current.borrow(), doq);
        assert_eq!(load(&dir, UUID).unwrap().original, original);
        restore(&backend, &dir, UUID).unwrap();
        assert_eq!(*backend.current.borrow(), original);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reuses_an_existing_hello_connection_without_rewriting_it() {
        let (dir, backend, _) = fixture();
        let doq = quic_profile(true, true);
        *backend.current.borrow_mut() = doq.clone();
        backend.quic.set(true);
        apply(&backend, &dir, UUID, "test0", doq.clone()).unwrap();
        assert_eq!(backend.writes.get(), 0);
        restore(&backend, &dir, UUID).unwrap();
        assert_eq!(backend.writes.get(), 0);
        assert_eq!(*backend.current.borrow(), doq);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn interrupted_quic_migration_recovers_prior_dns_if_the_proxy_cannot_start() {
        let (dir, backend, original) = fixture();
        let dot = desired(
            &crate::dns::QUAD9_SERVERS.map(|ip| ip.parse().unwrap()),
            crate::dns::QUAD9_TLS,
            "tls",
        )
        .unwrap();
        let doq = quic_profile(true, false);
        apply(&backend, &dir, UUID, "test0", dot.clone()).unwrap();

        let mut interrupted = load(&dir, UUID).unwrap();
        interrupted.pending = Some(doq.clone());
        save(&dir, &interrupted).unwrap();
        backend.change(UUID, &doq).unwrap();
        backend.quic.set(true);
        backend.fail_prepare.set(true);

        assert!(apply(&backend, &dir, UUID, "test0", doq.clone()).is_err());
        assert_eq!(*backend.current.borrow(), dot);
        let saved = load(&dir, UUID).unwrap();
        assert_eq!(saved.original, original);
        assert!(saved.pending.is_none());

        backend.fail_prepare.set(false);
        apply(&backend, &dir, UUID, "test0", doq).unwrap();
        restore(&backend, &dir, UUID).unwrap();
        assert_eq!(*backend.current.borrow(), original);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn interrupted_change_can_be_recovered() {
        let (dir, backend, original) = fixture();
        let j = Journal {
            version: 1,
            uuid: UUID.into(),
            original: original.clone(),
            desired: target(),
            device: "test0".into(),
            pending: None,
        };
        save(&dir, &j).unwrap();
        backend.change(UUID, &j.desired).unwrap();
        restore(&backend, &dir, UUID).unwrap();
        assert_eq!(*backend.current.borrow(), original);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn verification_follows_connection_to_new_interface() {
        let (dir, backend, _) = fixture();
        *backend.active_device.borrow_mut() = Some("new-device".into());
        apply(&backend, &dir, UUID, "old-device", target()).unwrap();
        assert_eq!(*backend.verified_device.borrow(), "new-device");
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn https_never_silently_downgrades() {
        assert!(desired(&["9.9.9.9".parse().unwrap()], "dns.quad9.net", "https").is_err());
        assert_eq!(target().tls, "2");
        assert_eq!(target().auto4, "yes");
    }
    #[test]
    fn verification_requires_an_uncached_unicast_lookup_on_the_selected_link() {
        let query = verification_query("test0");
        assert!(query.contains(&"--cache=no".to_owned()));
        assert!(query.contains(&"--protocol=dns".to_owned()));
        assert_eq!(query[5], "test0");
    }
}
