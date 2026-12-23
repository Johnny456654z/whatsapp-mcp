//! App paths and the small JSON config file kept next to the data.

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// GitHub repo that publishes releases for the weekly self-update.
/// Leave either empty to turn updates off ("updates not configured").
pub const UPDATE_REPO_OWNER: &str = "Johnny456654z";
pub const UPDATE_REPO_NAME: &str = "whatsapp-mcp";

pub const DEFAULT_PORT: u16 = 8765;

pub const APP_NAME: &str = "WhatsApp MCP";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub port: u16,
    pub autostart: bool,
    /// The only number the MCP tools may send to, as international digits.
    /// Chosen in the window; `None` blocks all sending.
    pub recipient: Option<String>,
    pub last_update_check: Option<DateTime<Utc>>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            port: DEFAULT_PORT,
            autostart: false,
            recipient: None,
            last_update_check: None,
        }
    }
}

/// `%APPDATA%\WhatsAppMCP` on Windows. Absolute, so autostart (which runs
/// with System32 as the working directory) finds the same files.
pub fn data_dir() -> PathBuf {
    // WHATSAPP_MCP_DATA_DIR runs a separate copy (own session, history, port
    // from its own config.json) without touching the real one; used for testing.
    let dir = std::env::var_os("WHATSAPP_MCP_DATA_DIR")
        .map(PathBuf::from)
        .or_else(|| directories::BaseDirs::new().map(|d| d.config_dir().join("WhatsAppMCP")))
        .unwrap_or_else(|| PathBuf::from("WhatsAppMCP"));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn session_db_path() -> PathBuf {
    data_dir().join("session.db")
}

pub fn messages_db_path() -> PathBuf {
    data_dir().join("messages.db")
}

pub fn media_dir() -> PathBuf {
    let dir = data_dir().join("media");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn log_path() -> PathBuf {
    data_dir().join("whatsapp-mcp.log")
}

fn config_path() -> PathBuf {
    data_dir().join("config.json")
}

impl Config {
    pub fn load() -> Self {
        std::fs::read_to_string(config_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// Written to a side file first, so a crash can't leave half a config.
    pub fn save(&self) -> std::io::Result<()> {
        let path = config_path();
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(tmp, path)
    }
}

pub fn updates_configured() -> bool {
    !UPDATE_REPO_OWNER.is_empty() && !UPDATE_REPO_NAME.is_empty()
}

/// Delete the WhatsApp session database (and SQLite side files) so the
/// next start pairs a fresh device with a new QR code.
pub fn wipe_session() {
    let base = session_db_path();
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut p = base.clone().into_os_string();
        p.push(suffix);
        let _ = std::fs::remove_file(PathBuf::from(p));
    }
}
