//! Control-center read models and finite actions; device services own state.
use crate::{Result, apps, bluetooth, invalid, process};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
const QUERY: Duration = Duration::from_secs(3);
pub mod live;
mod snapshot_cache;

fn request(args: &[&str], timeout: Duration) -> Result<String> {
    let output = process::checked_c_locale(
        &args.iter().map(|s| (*s).into()).collect::<Vec<_>>(),
        timeout,
        1024 * 1024,
    )?;
    String::from_utf8(output.stdout).map_err(|_| invalid("Device service returned invalid UTF-8"))
}
fn pulse(kind: &str) -> Result<Value> {
    Ok(serde_json::from_str(&request(
        &["pactl", "--format=json", "list", kind],
        QUERY,
    )?)?)
}
fn audio() -> Result<Value> {
    crate::audio_service::snapshot()
}
// nmcli's escaped terse fields may contain colons and backslashes in names.
fn fields(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut escaped = false;
    for c in line.chars() {
        if escaped {
            out.last_mut().unwrap().push(c);
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == ':' {
            out.push(String::new());
        } else {
            out.last_mut().unwrap().push(c);
        }
    }
    if escaped {
        out.last_mut().unwrap().push('\\');
    }
    out
}
fn network() -> Result<Value> {
    let general = request(
        &[
            "nmcli",
            "--terse",
            "--escape",
            "yes",
            "--fields",
            "NETWORKING,WIFI,STATE,CONNECTIVITY",
            "general",
        ],
        QUERY,
    )?;
    let general = fields(general.trim());
    if general.len() != 4 {
        return Err(invalid("Invalid NetworkManager status"));
    }
    let devices = request(
        &[
            "nmcli",
            "--terse",
            "--escape",
            "yes",
            "--fields",
            "DEVICE,TYPE,STATE,CONNECTION",
            "device",
            "status",
        ],
        QUERY,
    )?;
    let devices: Vec<_> = devices
        .lines()
        .map(fields)
        .filter(|v| v.len() == 4 && ["ethernet", "wifi"].contains(&v[1].as_str()))
        .map(|v| json!({"name":v[0],"kind":v[1],"state":v[2],"connection":v[3]}))
        .collect();
    let connections = request(
        &[
            "nmcli",
            "--terse",
            "--escape",
            "yes",
            "--fields",
            "NAME,UUID,TYPE,DEVICE",
            "connection",
            "show",
        ],
        QUERY,
    )?;
    let connections: Vec<_> = connections.lines().map(fields).filter(|v| v.len() == 4 && uuid(&v[1]) && v[2] != "loopback")
        .map(|v| json!({"name":v[0],"uuid":v[1],"kind":v[2],"active":!v[3].is_empty() && v[3] != "--"})).collect();
    Ok(
        json!({"available":true,"editor":apps::executable("nmtui"),"enabled":general[0] == "enabled","wifi":general[1] == "enabled", "state":general[2],"connectivity":general[3],"devices":devices,"connections":connections}),
    )
}
fn uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}
fn device(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && !value.starts_with('-')
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}
fn on_off(value: &str) -> Result<bool> {
    match value {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err(invalid("Expected on or off")),
    }
}
fn audio_action(args: &[String]) -> Result<()> {
    if args.first().is_none_or(|action| action != "select") {
        return crate::audio_service::action(args);
    }
    match args {
        [action, kind, name]
            if action == "select" && ["output", "input"].contains(&kind.as_str()) =>
        {
            let output = kind == "output";
            let list = pulse(if output { "sinks" } else { "sources" })?;
            if name.starts_with('-')
                || !list
                    .as_array()
                    .is_some_and(|v| v.iter().any(|v| v["name"].as_str() == Some(name)))
            {
                return Err(invalid("The selected audio device is no longer available"));
            }
            request(
                &[
                    "pactl",
                    if output {
                        "set-default-sink"
                    } else {
                        "set-default-source"
                    },
                    name,
                ],
                QUERY,
            )?;
            // Re-route existing playback/capture as well as future streams.
            let streams = pulse(if output {
                "sink-inputs"
            } else {
                "source-outputs"
            })?;
            let streams = streams
                .as_array()
                .ok_or_else(|| invalid("Invalid audio stream list"))?;
            if streams.len() > 256 {
                return Err(invalid("Too many audio streams to route"));
            }
            let deadline = Instant::now() + Duration::from_secs(8);
            for stream in streams {
                let index = stream["index"]
                    .as_u64()
                    .ok_or_else(|| invalid("Invalid audio stream"))?;
                // Streams can end between enumeration and routing. Only suppress
                // failure after confirming that the stream has disappeared.
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(invalid(
                        "Audio routing timed out; some streams may still use the previous device",
                    ));
                }
                if let Err(error) = request(
                    &[
                        "pactl",
                        if output {
                            "move-sink-input"
                        } else {
                            "move-source-output"
                        },
                        &index.to_string(),
                        name,
                    ],
                    remaining.min(QUERY),
                ) {
                    let current = pulse(if output {
                        "sink-inputs"
                    } else {
                        "source-outputs"
                    })?;
                    if current
                        .as_array()
                        .is_some_and(|v| v.iter().any(|s| s["index"].as_u64() == Some(index)))
                    {
                        return Err(error);
                    }
                }
            }
        }
        _ => return Err(invalid("Expected volume|mute|select output|input VALUE")),
    }
    Ok(())
}

pub fn run(args: &[String]) -> Result<Value> {
    let parts: Vec<_> = args.iter().map(String::as_str).collect();
    match parts.as_slice() {
        ["snapshot-cache", "read"] => return snapshot_cache::read(),
        ["snapshot-cache", "write"] => return snapshot_cache::write(),
        ["check-updates"] => {
            request(&["arch-update", "--check"], Duration::from_secs(120))?;
            return Ok(json!({"success":true}));
        }
        ["snapshot"] => {
            let audio =
                audio().unwrap_or_else(|e| json!({"available":false,"error":e.to_string()}));
            let network =
                network().unwrap_or_else(|e| json!({"available":false,"error":e.to_string()}));
            return Ok(json!({"audio":audio,"network":network}));
        }
        ["volume" | "mute" | "select" | "stream-volume", ..] => {
            audio_action(args)?;
            let mut response = crate::audio_service::client::request(&json!({"op":"snapshot"}))?;
            response["success"] = true.into();
            return Ok(response);
        }
        ["networking", value] => {
            on_off(value)?;
            request(
                &["nmcli", "--wait", "10", "networking", value],
                Duration::from_secs(12),
            )?;
        }
        ["wifi", value] => {
            on_off(value)?;
            request(
                &["nmcli", "--wait", "10", "radio", "wifi", value],
                Duration::from_secs(12),
            )?;
        }
        ["connection", action @ ("up" | "down"), id] if uuid(id) => {
            request(
                &["nmcli", "--wait", "10", "connection", action, "uuid", id],
                Duration::from_secs(12),
            )?;
        }
        ["device", action @ ("connect" | "disconnect"), name] if device(name) => {
            request(
                &["nmcli", "--wait", "10", "device", action, name],
                Duration::from_secs(12),
            )?;
        }
        ["bluetooth", "power", value] => return bluetooth::power(on_off(value)?),
        ["bluetooth", action @ ("connect" | "disconnect"), path] => {
            return bluetooth::action(action, path, None);
        }
        _ => return Err(invalid("Invalid control-center action")),
    }
    Ok(json!({"success":true,"network":network()?}))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn escaped_network_fields() {
        assert_eq!(
            fields(r"Office\: WiFi:abc:802-11-wireless:wl\\an0"),
            ["Office: WiFi", "abc", "802-11-wireless", r"wl\an0"]
        );
    }
    #[test]
    fn strict_network_identifiers() {
        assert!(uuid("12345678-abcd-1234-abcd-123456789abc"));
        assert!(!uuid("--help"));
        assert!(!device("--help"));
        assert!(!device("eth0;reboot"));
        assert!(device("enp4s0"));
    }
}
