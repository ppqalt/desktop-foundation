pub mod actions;
pub mod app_mods;
pub mod application_roles;
pub mod apps;
pub mod audio_service;
pub mod authentication_ui;
pub mod backdrop;
pub mod bluetooth;
pub mod boot_report;
pub mod browser_policy;
pub mod cache;
pub mod clipboard;
pub mod clipboard_transport;
pub mod config_layers;
pub mod control_center;
pub mod deploy;
pub mod deploy_units;
pub mod diagnostics;
pub mod dns;
mod dns_proxy;
pub mod dns_transaction;
pub mod doctor;
pub mod failure;
pub mod geode;
pub mod input_config;
pub mod install;
mod install_host;
pub mod keyring;
pub mod local_ai;
pub mod maintenance;
pub mod media;
pub mod monitor;
pub mod monitor_config;
pub mod monitor_shader;
pub mod niri_features;
pub mod niri_package;
pub mod packages;
pub mod performance;
pub mod preferences;
pub mod preflight;
pub mod process;
pub mod profiler;
pub mod qt_theme;
pub mod recording;
pub mod refresh_rate;
pub mod screenshot;
pub mod session;
pub mod shell;
pub mod shortcut_transport;
pub mod spotify_theme;
pub mod startup_report;
pub mod state;
pub mod steam;
pub mod system_setup;
pub mod theme;
pub mod theme_render;
pub mod theme_runtime;
pub mod trace;
pub mod transparency;
pub mod ui_preferences;
pub mod update;
pub mod volume;
pub mod wallpapers;
pub mod widget_performance;

use std::{fmt, io};

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Database(rusqlite::Error),
    Json(serde_json::Error),
    Invalid(String),
    Process { command: String, detail: String },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Database(e) => write!(f, "Clipboard database: {e}; history was not reset"),
            Self::Json(e) => write!(f, "Invalid state JSON: {e}"),
            Self::Invalid(message) => f.write_str(message),
            Self::Process { command, detail } => write!(f, "{command}: {detail}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Database(e) => Some(e),
            Self::Json(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Self::Database(e)
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::Json(e)
    }
}

pub mod baseline;
pub mod benchmark;
pub type Result<T> = std::result::Result<T, Error>;
pub fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

pub mod locking;

pub mod authentication;

pub mod screensaver;

pub mod scheduler;
