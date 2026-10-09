//! Finite BlueZ radio actions. Device state remains owned by Quickshell/BlueZ.
use crate::{Result, invalid, process};
use dbus::blocking::{
    Connection,
    stdintf::org_freedesktop_dbus::{ObjectManager, Properties},
};
use serde::Serialize;
use std::{
    thread,
    time::{Duration, Instant},
};

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const CALL_TIMEOUT: Duration = Duration::from_secs(2);
const POWER_TIMEOUT: Duration = Duration::from_secs(5);
const RETRY_DELAY: Duration = Duration::from_millis(150);
const REQUEST_FAILED: &str =
    "Bluetooth radio request failed. Check adapter availability and permissions.";

#[derive(Debug, Serialize)]
pub struct PowerState {
    pub success: bool,
    pub powered: bool,
}

fn adapter_path(path: &str) -> bool {
    path.strip_prefix("/org/bluez/hci")
        .is_some_and(|index| !index.is_empty() && index.bytes().all(|byte| byte.is_ascii_digit()))
}

fn power_failed(enabled: bool) -> crate::Error {
    invalid(if enabled {
        "Bluetooth could not be turned on. Check the hardware radio switch or airplane mode."
    } else {
        "Bluetooth could not be turned off. Try again."
    })
}

fn remaining(deadline: Instant) -> Option<Duration> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    (!remaining.is_zero()).then_some(remaining.min(CALL_TIMEOUT))
}

/// Change every discovered adapter, then confirm its actual Powered property.
/// Brief retries handle BlueZ recovery following an rfkill unblock; no helper
/// or event subscriber remains after this bounded user-initiated action.
pub fn power(enabled: bool) -> Result<PowerState> {
    let connection = Connection::new_system().map_err(|_| invalid(REQUEST_FAILED))?;
    let objects = connection
        .with_proxy(BLUEZ, "/", CALL_TIMEOUT)
        .get_managed_objects()
        .map_err(|_| invalid(REQUEST_FAILED))?;
    let mut pending: Vec<_> = objects
        .into_iter()
        .filter(|(path, interfaces)| {
            adapter_path(path.as_ref()) && interfaces.contains_key(ADAPTER)
        })
        .map(|(path, _)| path)
        .collect();
    pending.sort_by(|left, right| left.as_ref().cmp(right.as_ref()));
    if pending.is_empty() {
        return Err(invalid("No Bluetooth adapter is available."));
    }
    if enabled {
        process::checked(
            &["rfkill", "unblock", "bluetooth"].map(String::from),
            None,
            CALL_TIMEOUT,
            true,
        )
        .map_err(|_| invalid(REQUEST_FAILED))?;
    }
    let deadline = Instant::now() + POWER_TIMEOUT;
    while !pending.is_empty() {
        let mut index = 0;
        while index < pending.len() {
            let Some(timeout) = remaining(deadline) else {
                return Err(power_failed(enabled));
            };
            let proxy = connection.with_proxy(BLUEZ, pending[index].clone(), timeout);
            if proxy.set(ADAPTER, "Powered", enabled).is_ok() {
                let Some(timeout) = remaining(deadline) else {
                    return Err(power_failed(enabled));
                };
                let state = connection
                    .with_proxy(BLUEZ, pending[index].clone(), timeout)
                    .get::<bool>(ADAPTER, "Powered");
                if state.is_ok_and(|powered| powered == enabled) {
                    pending.remove(index);
                    continue;
                }
            }
            index += 1;
        }
        if !pending.is_empty() {
            let wait = deadline.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                return Err(power_failed(enabled));
            }
            thread::sleep(wait.min(RETRY_DELAY));
        }
    }
    Ok(PowerState {
        success: true,
        powered: enabled,
    })
}
