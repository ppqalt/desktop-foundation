//! Volume keys enqueue one native adjustment without reading devices or waiting for the UI.
use crate::{Result, invalid};
use std::path::Path;

pub fn adjust(_root: &Path, direction: &str) -> Result<()> {
    let delta = match direction {
        "up" => 3,
        "down" => -3,
        _ => return Err(invalid("Expected volume up or down")),
    };
    crate::audio_service::client::send(&serde_json::json!({"op":"step","delta":delta}))
}

/// Rare compositor fallback waits for audio completion to preserve key ordering.
pub fn adjust_confirmed(direction: &str) -> Result<()> {
    let delta = match direction {
        "up" => 3,
        "down" => -3,
        _ => return Err(invalid("Expected volume up or down")),
    };
    crate::audio_service::client::request(
        &serde_json::json!({"op":"step-confirmed","delta":delta}),
    )?;
    Ok(())
}
