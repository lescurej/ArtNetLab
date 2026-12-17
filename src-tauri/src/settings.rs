use std::{fs, path::PathBuf};

use serde::{Deserialize, Serialize};
use tauri::Manager;

use crate::artnet;

fn default_discovery_interval_sec() -> u64 {
    10
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SettingsFile {
    pub receiver: artnet::ReceiverConfig,
    pub sender: artnet::SenderConfig,
    #[serde(default = "default_discovery_interval_sec")]
    pub discovery_interval_sec: u64,
}

impl Default for SettingsFile {
    fn default() -> Self {
        Self {
            receiver: artnet::ReceiverConfig::default(),
            sender: artnet::SenderConfig::default(),
            discovery_interval_sec: default_discovery_interval_sec(),
        }
    }
}

pub fn settings_path(app: &tauri::AppHandle) -> PathBuf {
    let mut dir = app
        .path()
        .app_config_dir()
        .unwrap_or_else(|_| app.path().app_data_dir().expect("app data dir"));
    fs::create_dir_all(&dir).ok();
    dir.push("settings.json");
    dir
}

pub fn read_settings(app: &tauri::AppHandle) -> SettingsFile {
    let path = settings_path(app);
    fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<SettingsFile>(&bytes).ok())
        .unwrap_or_default()
}

pub fn write_settings(app: &tauri::AppHandle, settings: &SettingsFile) -> Result<(), String> {
    let path = settings_path(app);
    let body = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    fs::write(path, body).map_err(|e| e.to_string())
}
