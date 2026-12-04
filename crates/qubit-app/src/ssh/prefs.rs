//! Device-local SSH preferences (never synced): terminal font size, default keepalive, auto-lock,
//! host layout and last-connected times. Stored as JSON next to the vault data.

use chrono::{DateTime, Utc};
use qubit_model::ItemId;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SshPrefs {
    pub terminal_font_px: f32,
    pub default_keepalive_secs: u32,
    /// Minutes of inactivity before the vault locks; 0 = never.
    pub auto_lock_mins: u32,
    pub grid_layout: bool,
    pub last_connected: HashMap<ItemId, DateTime<Utc>>,
}

impl Default for SshPrefs {
    fn default() -> Self {
        Self {
            terminal_font_px: 12.0,
            default_keepalive_secs: 30,
            auto_lock_mins: 15,
            grid_layout: false,
            last_connected: HashMap::new(),
        }
    }
}

impl SshPrefs {
    pub fn load(path: &Option<PathBuf>) -> Self {
        path.as_ref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// Best effort: a failed write only loses device-local preferences.
    pub fn save(&self, path: &Option<PathBuf>) -> anyhow::Result<()> {
        let Some(p) = path else { return Ok(()) };
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(p, serde_json::to_vec_pretty(self)?)?;
        Ok(())
    }
}

pub const FONT_SIZES: [f32; 7] = [11.0, 12.0, 13.0, 14.0, 15.0, 16.0, 18.0];
pub const KEEPALIVES: [u32; 5] = [0, 15, 30, 60, 120];
pub const AUTO_LOCKS: [u32; 5] = [5, 15, 30, 60, 0];

pub fn keepalive_label(secs: u32) -> String {
    match secs {
        0 => "Off".into(),
        s if s % 60 == 0 => format!("{} min", s / 60),
        s => format!("{s} s"),
    }
}

pub fn auto_lock_label(mins: u32) -> String {
    match mins {
        0 => "Never".into(),
        60 => "1 hour".into(),
        m => format!("{m} min"),
    }
}
