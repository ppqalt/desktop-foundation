//! Finite journal-based authentication timeline, with no background collector.
use crate::{Result, process};
use serde::Serialize;
use serde_json::Value;
use std::{collections::BTreeMap, time::Duration};

const FILTER: &str = "DF_AUTH_EVENT|starting version|loaded config from|using as the render node:|listening on Wayland socket:|session opened for user ";
const EVENTS: &[&str] = &[
    "greeter_start",
    "greeter_compositor_start",
    "greeter_shell_start",
    "authentication_ready",
    "session_launch_requested",
    "session_launch_accepted",
    "greeter_shell_exit",
    "greeter_compositor_exit",
    "niri_tty_start",
    "niri_seat_ready",
    "niri_udev_ready",
    "niri_input_ready",
    "niri_gpu_manager_start",
    "niri_gpu_manager_ready",
    "niri_render_node_ready",
    "niri_first_presentation",
];
#[derive(Serialize)]
pub(super) struct Report {
    schema: u32,
    events_boot_seconds: BTreeMap<String, f64>,
    durations_ms: BTreeMap<String, Option<f64>>,
    limitations: [&'static str; 4],
}
fn event(message: &str) -> Option<&str> {
    let name = message
        .split("DF_AUTH_EVENT event=")
        .nth(1)?
        .split_whitespace()
        .next()?;
    if EVENTS.contains(&name) {
        Some(name)
    } else if name == "wallpaper_frame_rendered" && message.ends_with("stage=login") {
        Some("greeter_wallpaper_frame_rendered")
    } else {
        None
    }
}
fn parse(lines: &str, user: &str, uid: u32) -> Report {
    let mut rows: Vec<_> = lines
        .lines()
        .filter_map(|line| {
            let value: Value = serde_json::from_str(line).ok()?;
            let stamp = value["__MONOTONIC_TIMESTAMP"]
                .as_str()?
                .parse::<u64>()
                .ok()?;
            let message = crate::startup_report::decode_message(&value["MESSAGE"]);
            Some((stamp, value, message))
        })
        .collect();
    rows.sort_by_key(|row| row.0);
    let user_uid = uid.to_string();
    let niri_start = rows
        .iter()
        .rev()
        .find(|(_, value, message)| {
            value["_SYSTEMD_USER_UNIT"] == "niri.service"
                && value["_UID"] == user_uid
                && message.contains("starting version")
        })
        .map(|(stamp, value, _)| (*stamp, value["_PID"].clone()));
    let session = rows
        .iter()
        .rev()
        .find(|(stamp, value, message)| {
            value["_SYSTEMD_UNIT"] == "greetd.service"
                && niri_start.as_ref().is_none_or(|(start, _)| stamp <= start)
                && !user.is_empty()
                && message.contains(&format!("session opened for user {user}("))
        })
        .map(|(stamp, _, _)| *stamp);
    let mut events = BTreeMap::new();
    if let Some(stamp) = session {
        events.insert("pam_session_open".into(), stamp as f64 / 1e6);
    }
    if let Some((stamp, _)) = &niri_start {
        events.insert("niri_start".into(), *stamp as f64 / 1e6);
    }
    // A login attempt can leave greeter shutdown markers after Niri starts.
    // Use the greeter attempt containing PAM open, rather than clipping at Niri start.
    let greeter_attempt = session.and_then(|session| {
        let start = rows
            .iter()
            .rev()
            .find(|(stamp, value, message)| {
                *stamp <= session
                    && value["_SYSTEMD_UNIT"] == "greetd.service"
                    && event(message) == Some("greeter_start")
            })?
            .0;
        let next = rows
            .iter()
            .find(|(stamp, value, message)| {
                *stamp > start
                    && value["_SYSTEMD_UNIT"] == "greetd.service"
                    && event(message) == Some("greeter_start")
            })
            .map(|row| row.0);
        Some((start, next))
    });
    for (stamp, value, message) in rows {
        let is_user_niri = value["_SYSTEMD_USER_UNIT"] == "niri.service"
            && value["_UID"] == user_uid
            && niri_start
                .as_ref()
                .is_some_and(|(_, pid)| value["_PID"] == *pid);
        if is_user_niri {
            let name = event(&message).or_else(|| {
                if message.contains("loaded config from") && !message.contains("reloaded") {
                    Some("niri_config_loaded")
                } else if message.contains("using as the render node:") {
                    Some("niri_render_node_ready")
                } else if message.contains("listening on Wayland socket:") {
                    Some("niri_wayland_ready")
                } else {
                    None
                }
            });
            if let Some(name) = name {
                if name == "niri_first_presentation" {
                    let presentation = message
                        .split_whitespace()
                        .find_map(|field| field.strip_prefix("presentation_ns="))
                        .and_then(|value| value.parse::<u64>().ok());
                    if let Some(ns) = presentation.filter(|ns| {
                        niri_start
                            .as_ref()
                            .is_some_and(|(start, _)| ns / 1000 >= *start)
                            && ns / 1000 <= stamp
                    }) {
                        let time = ns as f64 / 1e9;
                        events
                            .entry(name.into())
                            .and_modify(|previous| {
                                *previous = f64::min(*previous, time);
                            })
                            .or_insert(time);
                    }
                } else {
                    events.entry(name.into()).or_insert(stamp as f64 / 1e6);
                }
            }
        } else if value["_SYSTEMD_UNIT"] == "greetd.service"
            && greeter_attempt
                .is_some_and(|(start, next)| stamp >= start && next.is_none_or(|next| stamp < next))
            && let Some(name) = event(&message)
        {
            events.insert(name.into(), stamp as f64 / 1e6);
        }
    }
    let mut durations = BTreeMap::new();
    for (name, start, end) in [
        ("pam_to_niri_start", "pam_session_open", "niri_start"),
        (
            "authentication_exit",
            "authentication_ready",
            "session_launch_requested",
        ),
        (
            "greetd_launch_reply",
            "session_launch_requested",
            "session_launch_accepted",
        ),
        (
            "greeter_shell_shutdown",
            "session_launch_accepted",
            "greeter_shell_exit",
        ),
        (
            "greeter_compositor_shutdown",
            "greeter_shell_exit",
            "greeter_compositor_exit",
        ),
        ("seat_initialization", "niri_tty_start", "niri_seat_ready"),
        (
            "input_initialization",
            "niri_udev_ready",
            "niri_input_ready",
        ),
        (
            "gpu_manager_initialization",
            "niri_gpu_manager_start",
            "niri_gpu_manager_ready",
        ),
        (
            "niri_to_render_node",
            "niri_start",
            "niri_render_node_ready",
        ),
        ("niri_config_load", "niri_start", "niri_config_loaded"),
        (
            "niri_config_to_render_node",
            "niri_config_loaded",
            "niri_render_node_ready",
        ),
        (
            "niri_render_node_to_wayland",
            "niri_render_node_ready",
            "niri_wayland_ready",
        ),
        ("niri_to_wayland", "niri_start", "niri_wayland_ready"),
        (
            "niri_to_first_presentation",
            "niri_start",
            "niri_first_presentation",
        ),
    ] {
        let delta = events
            .get(start)
            .zip(events.get(end))
            .and_then(|(start, end)| (*end >= *start).then_some((end - start) * 1000.));
        durations.insert(name.into(), delta);
    }
    Report {
        schema: 1,
        events_boot_seconds: events,
        durations_ms: durations,
        limitations: [
            "Only the latest matching account's Niri process in this boot is included.",
            "Missing instrumentation or inaccessible system journal produces missing events/null durations.",
            "wallpaper_frame_rendered means libmpv render completion, not physical scanout.",
            "First presentation uses the earliest reported monotonic DRM page-flip timestamp. Wallpaper content requires separate verification.",
        ],
    }
}
pub(super) fn collect() -> Result<Report> {
    let output = process::checked_capture(
        &[
            "journalctl".into(),
            "-b".into(),
            "-o".into(),
            "json".into(),
            "--no-pager".into(),
            "-n".into(),
            "2000".into(),
            "--grep".into(),
            FILTER.into(),
        ],
        Duration::from_secs(10),
        2 * 1024 * 1024,
    )?;
    Ok(parse(
        &String::from_utf8_lossy(&output.stdout),
        &std::env::var("USER").unwrap_or_default(),
        unsafe { libc::getuid() },
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn row(time: u64, pid: &str, user: bool, message: &str) -> String {
        let mut row =
            json!({"__MONOTONIC_TIMESTAMP":time.to_string(), "_PID":pid, "MESSAGE":message});
        if user {
            row["_UID"] = json!("1000");
            row["_SYSTEMD_USER_UNIT"] = json!("niri.service");
        } else {
            row["_SYSTEMD_UNIT"] = json!("greetd.service");
        }
        row.to_string()
    }
    #[test]
    fn ignores_previous_compositors_and_unknown_or_negative_timings() {
        let rows = [
            row(100, "10", true, "starting version old"),
            row(150, "10", true, "listening on Wayland socket: old"),
            row(200, "1", false, "session opened for user tester(uid=1000)"),
            row(
                250,
                "2",
                false,
                "DF_AUTH_EVENT event=session_launch_accepted",
            ),
            row(300, "20", true, "starting version new"),
            row(
                350,
                "20",
                true,
                "DF_AUTH_EVENT event=niri_gpu_manager_start",
            ),
            row(
                400,
                "20",
                true,
                "DF_AUTH_EVENT event=niri_gpu_manager_ready",
            ),
            row(450, "20", true, "listening on Wayland socket: new"),
            row(500, "2", false, "DF_AUTH_EVENT event=greeter_start"),
        ]
        .join("\n");
        let r = parse(&rows, "tester", 1000);
        assert_eq!(r.events_boot_seconds["niri_wayland_ready"], 450. / 1e6);
        assert!((r.durations_ms["gpu_manager_initialization"].unwrap() - 0.05).abs() < 1e-8);
        assert!(r.durations_ms["niri_to_first_presentation"].is_none());
        assert!(!r.events_boot_seconds.contains_key("greeter_start"));
        assert!(event("DF_AUTH_EVENT event=some_password").is_none());
    }
    #[test]
    fn presentation_uses_earliest_valid_drm_time_across_outputs() {
        let rows = [
            row(100, "20", true, "starting version"),
            row(
                200,
                "20",
                true,
                "DF_AUTH_EVENT event=niri_first_presentation presentation_ns=0",
            ),
            row(
                300,
                "20",
                true,
                "DF_AUTH_EVENT event=niri_first_presentation presentation_ns=250000",
            ),
            row(
                400,
                "20",
                true,
                "DF_AUTH_EVENT event=niri_first_presentation presentation_ns=220000",
            ),
        ]
        .join("\n");
        let report = parse(&rows, "tester", 1000);
        let duration = report.durations_ms["niri_to_first_presentation"].unwrap();
        assert!((duration - 0.12).abs() < 1e-8);
    }

    #[test]
    fn keeps_overlapping_greeter_exit_and_excludes_the_next_attempt() {
        let rows = [
            row(10, "1", false, "DF_AUTH_EVENT event=greeter_start"),
            row(
                20,
                "2",
                false,
                "DF_AUTH_EVENT event=session_launch_accepted",
            ),
            row(30, "3", false, "session opened for user tester(uid=1000)"),
            row(40, "20", true, "starting version"),
            row(
                50,
                "2",
                false,
                "DF_AUTH_EVENT event=greeter_shell_exit launched=true",
            ),
            row(
                60,
                "1",
                false,
                "DF_AUTH_EVENT event=greeter_compositor_exit",
            ),
            row(100, "4", false, "DF_AUTH_EVENT event=greeter_start"),
            row(
                110,
                "5",
                false,
                "DF_AUTH_EVENT event=greeter_shell_exit launched=false",
            ),
        ]
        .join("\n");
        let report = parse(&rows, "tester", 1000);
        assert_eq!(report.events_boot_seconds["greeter_shell_exit"], 50. / 1e6);
        assert_eq!(
            report.events_boot_seconds["greeter_compositor_exit"],
            60. / 1e6
        );
    }

    #[test]
    fn no_evidence_does_not_invent_zero_latency() {
        let r = parse("not json\n", "tester", 1000);
        assert!(r.events_boot_seconds.is_empty());
        assert!(r.durations_ms.values().all(Option::is_none));
    }
}
