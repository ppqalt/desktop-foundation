//! DNS settings and entry points shared by installation and updates.
use crate::{Result, dns_proxy, dns_transaction, invalid, process, state};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    net::IpAddr,
    path::{Path, PathBuf},
    time::Duration,
};

pub(crate) const ADGUARD_SERVERS: [&str; 2] = ["94.140.14.14", "94.140.15.15"];
pub(crate) const ADGUARD_TLS: &str = "dns.adguard-dns.com";
pub(crate) const QUAD9_SERVERS: [&str; 4] =
    ["9.9.9.9", "149.112.112.112", "2620:fe::fe", "2620:fe::9"];
pub(crate) const QUAD9_TLS: &str = "dns.quad9.net";

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct Config {
    provider: String,
    transport: String,
    servers: Vec<IpAddr>,
    tls_name: String,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            provider: "quad9".into(),
            transport: "auto".into(),
            servers: Vec::new(),
            tls_name: String::new(),
        }
    }
}
#[derive(Debug, Serialize)]
struct Plan {
    provider: String,
    transport: String,
    servers: Vec<IpAddr>,
    tls_name: String,
    sources: Vec<PathBuf>,
}
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && name.split('.').all(|part| {
            !part.is_empty()
                && part.len() <= 63
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}
fn overlay(config: &mut Config, path: &Path, sources: &mut Vec<PathBuf>) -> Result<()> {
    let contents = match fs::read(path) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    if contents.len() > 65536 {
        return Err(invalid(format!(
            "DNS settings too large: {}",
            path.display()
        )));
    }
    let contents = std::str::from_utf8(&contents)
        .map_err(|e| invalid(format!("Invalid DNS settings {}: {e}", path.display())))?;
    let overlay: toml::Value = toml::from_str(contents)
        .map_err(|e| invalid(format!("Invalid DNS settings {}: {e}", path.display())))?;
    let mut base = toml::Value::try_from(&*config)
        .map_err(|e| invalid(format!("Cannot merge DNS settings: {e}")))?;
    let target = base
        .as_table_mut()
        .ok_or_else(|| invalid("Invalid DNS defaults"))?;
    let additions = overlay
        .as_table()
        .ok_or_else(|| invalid("DNS configuration must be a table"))?;
    for (key, value) in additions {
        target.insert(key.clone(), value.clone());
    }
    *config = base
        .try_into()
        .map_err(|e| invalid(format!("Invalid DNS settings {}: {e}", path.display())))?;
    sources.push(path.to_owned());
    Ok(())
}
fn plan(root: &Path, user: &Path) -> Result<Plan> {
    let mut config = Config::default();
    let mut sources = Vec::new();
    overlay(&mut config, &root.join("config/dns.toml"), &mut sources)?;
    let fragments = user.join("desktop-foundation/dns.d");
    match fs::read_dir(&fragments) {
        Ok(entries) => {
            let mut paths = entries
                .map(|e| e.map(|v| v.path()))
                .collect::<std::io::Result<Vec<_>>>()?;
            paths.retain(|p| p.extension().is_some_and(|e| e == "toml"));
            paths.sort();
            for path in paths {
                overlay(&mut config, &path, &mut sources)?;
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    overlay(
        &mut config,
        &user.join("desktop-foundation/dns.toml"),
        &mut sources,
    )?;
    let preset = |addresses: &[&str], tls: &str| {
        (
            addresses
                .iter()
                .map(|address| address.parse().unwrap())
                .collect(),
            tls.to_owned(),
        )
    };
    let (servers, tls_name) = match config.provider.as_str() {
        "adguard" => preset(&ADGUARD_SERVERS, ADGUARD_TLS),
        "quad9" => preset(&QUAD9_SERVERS, QUAD9_TLS),
        "custom" => (config.servers.clone(), config.tls_name.clone()),
        _ => return Err(invalid("DNS provider must be adguard, quad9, or custom")),
    };
    let transport = match config.transport.as_str() {
        "auto" if config.provider == "quad9" => "quic",
        "auto" => "tls",
        "quic" if config.provider != "quad9" => {
            return Err(invalid(
                "DF's Blocky QUIC preset requires the Quad9 provider",
            ));
        }
        value @ ("quic" | "tls" | "https" | "plaintext") => value,
        _ => {
            return Err(invalid(
                "DNS transport must be auto, quic, tls, https, or plaintext",
            ));
        }
    };
    if servers.is_empty()
        || servers
            .iter()
            .any(|s| s.is_unspecified() || s.is_multicast())
    {
        return Err(invalid("DNS requires usable unicast server addresses"));
    }
    if matches!(transport, "tls" | "quic") && !valid_name(&tls_name) {
        return Err(invalid(
            "Encrypted DNS requires a valid authentication hostname",
        ));
    }
    Ok(Plan {
        provider: config.provider,
        transport: transport.into(),
        servers,
        tls_name,
        sources,
    })
}
fn command(args: &[&str]) -> Option<String> {
    let args: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    let out = process::run(&args, None, Duration::from_secs(5), true).ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
fn inspect() -> Value {
    let nm = command(&["systemctl", "is-active", "NetworkManager.service"])
        .is_some_and(|s| s == "active");
    let resolved = command(&["systemctl", "is-active", "systemd-resolved.service"])
        .is_some_and(|s| s == "active");
    let nm_config = command(&["NetworkManager", "--print-config"]);
    let nm_dns = nm_config
        .as_deref()
        .and_then(|s| {
            s.lines()
                .map(str::trim)
                .filter_map(|line| line.strip_prefix("dns="))
                .next_back()
        })
        .map(str::to_owned);
    let resolver = fs::read_to_string("/etc/resolv.conf").ok();
    let uses_stub = resolver.as_deref().is_some_and(|s| {
        s.lines().any(|line| {
            let mut fields = line.split_whitespace();
            fields.next() == Some("nameserver")
                && matches!(fields.next(), Some("127.0.0.53" | "127.0.0.54"))
        })
    });
    let blocky =
        |service| command(&["systemctl", "is-active", service]).as_deref() == Some("active");
    json!({
        "network_manager_active": nm,
        "resolved_active": resolved,
        "network_manager_dns": nm_dns,
        "resolver_uses_systemd_stub": uses_stub,
        "resolved_status": if resolved { command(&["resolvectl", "status"]) } else { None },
        "blocky_active": blocky("blocky.service"),
        "df_blocky_active": blocky("desktop-foundation-blocky.service"),
    })
}
fn user_plan(root: &Path) -> Result<Plan> {
    plan(root, &state::xdg("XDG_CONFIG_HOME", ".config")?)
}

fn apply(plan: &Plan, uuid: &str) -> Result<Value> {
    dns_transaction::apply_connection(uuid, &plan.servers, &plan.tls_name, &plan.transport)
}

// A DNS journal is the enrollment record. Restoring it also opts that
// connection out of future automatic application.
fn managed_quic(root: &Path) -> Result<bool> {
    if ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
        .iter()
        .any(|name| std::env::var_os(name).is_some())
        || dns_transaction::journals()?.is_empty()
    {
        return Ok(false);
    }
    let directory = state::xdg("XDG_STATE_HOME", ".local/state")?.join("desktop-foundation");
    if let Some(text) = state::optional_text(&directory.join("installation.toml"), 16384)? {
        let selection: toml::Table = toml::from_str(&text)
            .map_err(|error| invalid(format!("Invalid saved installation selection: {error}")))?;
        if selection
            .get("host_defaults")
            .and_then(toml::Value::as_bool)
            == Some(false)
        {
            return Ok(false);
        }
    }
    Ok(user_plan(root)?.transport == "quic")
}

pub(crate) fn update(root: &Path, setup: dns_proxy::Setup) -> Result<()> {
    if managed_quic(root)? {
        dns_transaction::reconcile_quic(setup)?;
    }
    Ok(())
}

pub fn reconcile(root: &Path) -> Result<()> {
    update(root, dns_proxy::Setup::Terminal)
}

pub fn run(root: &Path, args: &[String]) -> Result<Value> {
    match args {
        [action] if action == "plan" => Ok(serde_json::to_value(user_plan(root)?)?),
        [action] if action == "status" => Ok(inspect()),
        [action] if action == "journals" => {
            Ok(json!({"connections": dns_transaction::journals()?}))
        }
        [action] if action == "install-proxy" => {
            dns_proxy::install()?;
            Ok(json!({"blocky_ready":true}))
        }
        [action] if action == "apply" => {
            let plan = user_plan(root)?;
            let uuid = dns_transaction::default_connection()?;
            apply(&plan, &uuid)
        }
        [action] if action == "verify" && user_plan(root)?.transport == "quic" => {
            dns_transaction::verify_quic(&dns_transaction::default_connection()?)
        }
        [action] if action == "verify" => {
            let result = command(&["resolvectl", "query", "example.com"]);
            if let Some(output) = result {
                Ok(
                    json!({"lookup_succeeded":true,"result":output,"note":"A successful lookup does not prove encryption or provider selection."}),
                )
            } else {
                Err(invalid(
                    "DNS lookup failed or systemd-resolved is unavailable",
                ))
            }
        }
        [action, flag, uuid] if action == "verify" && flag == "--connection" => {
            dns_transaction::verify_quic(uuid)
        }
        [action, flag, uuid] if action == "restore" && flag == "--connection" => {
            dns_transaction::restore_connection(uuid)
        }
        [action, flag, uuid] if action == "apply" && flag == "--connection" => {
            apply(&user_plan(root)?, uuid)
        }
        _ => Err(invalid(
            "usage: dns plan|status|journals|apply [--connection UUID]|verify [--connection UUID]|restore --connection UUID",
        )),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn valid_tls_names() {
        assert!(valid_name("dns.quad9.net"));
        assert!(!valid_name("-bad.example"));
        assert!(!valid_name("bad..example"));
    }
    #[test]
    fn presets_and_invalid_settings() {
        let dir = std::env::temp_dir().join(format!("foundation-dns-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("user/desktop-foundation")).unwrap();
        let p = plan(&dir, &dir.join("user")).unwrap();
        assert_eq!(p.provider, "quad9");
        assert_eq!(p.transport, "quic");
        assert_eq!(p.tls_name, "dns.quad9.net");
        assert_eq!(
            p.servers
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            ["9.9.9.9", "149.112.112.112", "2620:fe::fe", "2620:fe::9"]
        );
        let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let p = plan(&repository, &dir.join("user")).unwrap();
        assert_eq!(p.provider, "quad9");
        assert_eq!(p.servers.len(), 4);
        assert_eq!(p.transport, "quic");
        let user_config = dir.join("user/desktop-foundation/dns.toml");
        fs::write(&user_config, "transport = 'tls'\n").unwrap();
        assert_eq!(
            plan(&repository, &dir.join("user")).unwrap().transport,
            "tls"
        );
        fs::remove_file(user_config).unwrap();
        let fragments = dir.join("user/desktop-foundation/dns.d");
        fs::create_dir(&fragments).unwrap();
        fs::write(
            fragments.join("01-custom.toml"),
            "provider = 'custom'\nservers = ['192.0.2.53']\ntls_name = 'dns.example.org'\n",
        )
        .unwrap();
        let p = plan(&repository, &dir.join("user")).unwrap();
        assert_eq!(p.provider, "custom");
        assert_eq!(p.transport, "tls");
        assert_eq!(p.tls_name, "dns.example.org");
        fs::write(
            dir.join("user/desktop-foundation/dns.toml"),
            "provider = 'adguard'\n",
        )
        .unwrap();
        assert_eq!(
            plan(&dir, &dir.join("user")).unwrap().tls_name,
            "dns.adguard-dns.com"
        );
        fs::write(
            dir.join("user/desktop-foundation/dns.toml"),
            "provider = 'custom'\nservers = ['9.9.9.9']\ntls_name = ''\n",
        )
        .unwrap();
        assert!(plan(&dir, &dir.join("user")).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
