use std::net::SocketAddr;

use anyhow::Result;
use tauri::{AppHandle, Emitter, State};

use crate::artnet::{self, ReceiverConfig, SenderConfig};
use crate::settings::{self, SettingsFile};
use crate::state::{self, AppState};
use crate::wav::{self, WavRecordingData};
use crate::{discovery, rdm};

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct EventFilter {
    net: u8,
    subnet: u8,
    universe: u8,
}

async fn push_scaled_frame(state: &AppState) -> Result<(), String> {
    if !state.sender_stream_active() {
        return Ok(());
    }
    let cfg = state.get_sender_config();
    let sock = state.udp_for_send().await.map_err(|e| e.to_string())?;
    let (raw, seq) = state.snapshot_channels_tick_seq();
    let data = state::scale_output(&raw, state.get_master());
    artnet::send_artdmx(sock.as_ref(), &cfg, &data, seq)
        .await
        .map_err(|e| e.to_string())
}

fn validate_sender_target(cfg: &SenderConfig) -> Result<(), String> {
    let _: SocketAddr = format!("{}:{}", cfg.target_ip.trim(), cfg.port)
        .parse()
        .map_err(|_| format!("Invalid sender target {}:{}", cfg.target_ip, cfg.port))?;
    Ok(())
}

pub async fn spawn_sender(app: AppHandle, state: &AppState) -> Result<(), String> {
    state.stop_sender();
    let cfg = state.get_sender_config();
    validate_sender_target(&cfg)?;
    state.udp_for_send().await.map_err(|e| e.to_string())?;
    let st = state.clone();
    let app_h = app.clone();
    let handle = tokio::spawn(async move {
        if let Err(e) = state::run_sender_task(st).await {
            let _ = app_h.emit("sender:fault", e.to_string());
        }
    });
    state.set_sender_task(handle);
    Ok(())
}

fn spawn_playback<F>(state: &AppState, app: AppHandle, task: F)
where
    F: std::future::Future<Output = Result<()>> + Send + 'static,
{
    let generation = state.begin_playback();
    let watch = state.clone();
    let app_h = app;
    let handle = tokio::spawn(async move {
        let result = task.await;
        if !watch.playback_is_current(generation) {
            return;
        }
        if let Err(e) = result {
            let _ = app_h.emit("playback:fault", e.to_string());
        }
        let _ = app_h.emit("playback:finished", ());
    });
    state.set_play_task(handle);
}

#[tauri::command]
pub fn get_receiver_config(state: State<AppState>) -> ReceiverConfig {
    state.get_receiver_config()
}

#[tauri::command]
pub fn set_receiver_config(state: State<AppState>, cfg: ReceiverConfig) {
    state.set_receiver_config(cfg);
}

#[tauri::command]
pub async fn start_receiver(window: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    state.stop_receiver();
    let cfg = state.get_receiver_config();
    let sock = artnet::bind_receiver_socket(&cfg)
        .await
        .map_err(|e| e.to_string())?;
    let st = state.inner().clone();
    let app_h = window.clone();
    let handle = tokio::spawn(async move {
        if let Err(e) = state::run_receiver_task(sock, app_h.clone(), st).await {
            let _ = app_h.emit("receiver:fault", e.to_string());
        }
    });
    state.set_receiver_task(handle);
    Ok(())
}

#[tauri::command]
pub fn stop_receiver(state: State<AppState>) {
    state.stop_receiver();
}

#[tauri::command]
pub fn get_sender_config(state: State<AppState>) -> SenderConfig {
    state.get_sender_config()
}

#[tauri::command]
pub fn set_sender_config(state: State<AppState>, cfg: SenderConfig) {
    state.set_sender_config(cfg);
}

#[tauri::command]
pub async fn start_sender(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    spawn_sender(app, state.inner()).await
}

#[tauri::command]
pub fn stop_sender(state: State<AppState>) {
    state.stop_sender();
}

#[tauri::command]
pub async fn set_channels_and_push(
    state: State<'_, AppState>,
    values: Vec<u8>,
) -> Result<(), String> {
    if values.len() != 512 {
        return Err("Expected 512 channel values".to_string());
    }
    state.set_channels(&values);
    push_scaled_frame(state.inner()).await
}

#[tauri::command]
pub async fn set_master(state: State<'_, AppState>, value: u8) -> Result<(), String> {
    state.set_master(value);
    push_scaled_frame(state.inner()).await
}

#[tauri::command]
pub async fn send_dmx_values(
    state: State<'_, AppState>,
    values: Vec<u8>,
    net: Option<u8>,
    subnet: Option<u8>,
    universe: Option<u8>,
) -> Result<(), String> {
    if values.len() != 512 {
        return Err("Expected 512 channel values".to_string());
    }
    let mut data = [0u8; 512];
    data.copy_from_slice(&values);
    let mut cfg = state.get_sender_config();
    if let (Some(n), Some(s), Some(u)) = (net, subnet, universe) {
        cfg.net = n;
        cfg.subnet = s;
        cfg.universe = u;
    }
    validate_sender_target(&cfg)?;
    let sock = state.udp_for_send().await.map_err(|e| e.to_string())?;
    artnet::send_artdmx(sock.as_ref(), &cfg, &data, 0)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn save_settings(
    app: AppHandle,
    state: State<AppState>,
    discovery_interval_sec: Option<u64>,
) -> Result<(), String> {
    if let Some(sec) = discovery_interval_sec {
        state.set_discovery_interval_sec(sec);
    }
    let settings = SettingsFile {
        receiver: state.get_receiver_config(),
        sender: state.get_sender_config(),
        discovery_interval_sec: state.get_discovery_interval_sec(),
    };
    settings::write_settings(&app, &settings)
}

#[tauri::command]
pub fn load_settings(app: AppHandle, state: State<AppState>) -> Result<SettingsFile, String> {
    let cfg = settings::read_settings(&app);
    state.set_receiver_config(cfg.receiver.clone());
    state.set_sender_config(cfg.sender.clone());
    state.set_discovery_interval_sec(cfg.discovery_interval_sec);
    Ok(cfg)
}

#[tauri::command]
pub fn stop_playback(state: State<AppState>) {
    state.stop_playback();
}

#[tauri::command]
pub fn set_event_filter(state: State<AppState>, filter: Option<EventFilter>) {
    state.set_event_filter(filter.map(|f| (f.net, f.subnet, f.universe)));
}

#[tauri::command]
pub fn write_text_file(path: String, content: String) -> Result<(), String> {
    std::fs::write(path, content).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn read_text_file(path: String) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn read_binary_file(path: String) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn save_wav_recording(
    path: String,
    sample_rate: u32,
    data: WavRecordingData,
) -> Result<(), String> {
    wav::save_wav(&path, sample_rate, &data)
}

#[tauri::command]
pub fn load_wav_recording(path: String) -> Result<WavRecordingData, String> {
    wav::load_wav(&path)
}

#[tauri::command]
pub async fn play_file(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    start_ms: Option<u64>,
    loop_playback: Option<bool>,
) -> Result<(), String> {
    let st = state.inner().clone();
    let app_for_task = app.clone();
    let start_ms = start_ms.unwrap_or(0);
    let loop_playback = loop_playback.unwrap_or(false);
    spawn_playback(&state, app, async move {
        state::run_play_task(path, st, app_for_task, start_ms, loop_playback).await
    });
    Ok(())
}

#[tauri::command]
pub async fn play_wav_file(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    start_ms: Option<u64>,
    loop_playback: Option<bool>,
) -> Result<(), String> {
    let wav_data = wav::load_wav(&path)?;
    let st = state.inner().clone();
    let app_for_task = app.clone();
    let start_ms = start_ms.unwrap_or(0);
    let loop_playback = loop_playback.unwrap_or(false);
    spawn_playback(&state, app, async move {
        state::run_wav_play_task(wav_data, st, app_for_task, start_ms, loop_playback).await
    });
    Ok(())
}

#[tauri::command]
pub async fn start_animation(
    app: AppHandle,
    state: State<'_, AppState>,
    mode: String,
    frequency: f64,
    master_value: u8,
    chaser_from: Option<u16>,
    chaser_to: Option<u16>,
    channels: Option<Vec<u16>>,
    modes: Option<Vec<u8>>,
) -> Result<(), String> {
    state.stop_animation();
    let fq = if frequency.is_finite() {
        frequency.abs().max(1e-3)
    } else {
        1.0
    };
    let kind = state::anim_kind_from_cmd(&mode);
    let (cf, ct) = state::sanitize_chaser_ends(chaser_from.unwrap_or(1), chaser_to.unwrap_or(512));
    let targets = state::sanitize_animation_targets(channels);
    let animation_modes = state::sanitize_animation_modes(modes, kind, targets);
    state.set_animation_state(state::AnimationState {
        mode: kind,
        frequency: fq,
        master_value,
        is_running: true,
        chaser_from: cf,
        chaser_to: ct,
        animation_targets: targets,
        animation_modes,
    });

    let app_state = state.inner().clone();
    let app_h = app.clone();
    let handle = tokio::spawn(async move {
        if let Err(e) = state::run_animation_task(app_state, app_h).await {
            eprintln!("Animation task error: {e:?}");
        }
    });
    state.set_animation_task(handle);
    Ok(())
}

#[tauri::command]
pub fn patch_animation_params(
    state: State<AppState>,
    frequency: f64,
    master_value: u8,
    chaser_from: Option<u16>,
    chaser_to: Option<u16>,
    channels: Option<Vec<u16>>,
    modes: Option<Vec<u8>>,
) {
    let fq = if frequency.is_finite() {
        frequency.abs().max(1e-3)
    } else {
        1.0
    };
    state.patch_animation_live(fq, master_value, chaser_from, chaser_to, channels, modes);
}

#[tauri::command]
pub fn stop_animation(state: State<AppState>) {
    state.stop_animation();
}

#[tauri::command]
pub async fn rdm_scan(
    app: AppHandle,
    state: State<'_, AppState>,
    cfg: SenderConfig,
    port_index: u8,
    timeout_ms: Option<u64>,
) -> Result<Vec<rdm::RdmFixture>, String> {
    let timeout_ms = timeout_ms.unwrap_or(5000);
    let was_running = state.sender_stream_active();
    if was_running {
        state.stop_sender();
    }
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut relay = Some(rx);
    state.set_discovery_poll_reply_tx(Some(tx)).await;
    let out = rdm::scan_fixtures(&cfg, port_index, timeout_ms, &mut relay)
        .await
        .map_err(|e| e.to_string());
    state.set_discovery_poll_reply_tx(None).await;
    if was_running {
        if let Err(e) = spawn_sender(app.clone(), state.inner()).await {
            let _ = app.emit("sender:fault", e);
        }
    }
    out
}

#[tauri::command]
pub async fn rdm_set_dmx_address(
    state: State<'_, AppState>,
    cfg: SenderConfig,
    port_index: u8,
    uid: String,
    address: u16,
) -> Result<u16, String> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut relay = Some(rx);
    state.set_discovery_poll_reply_tx(Some(tx)).await;
    let out = rdm::set_dmx_address(&cfg, port_index, &uid, address, &mut relay)
        .await
        .map_err(|e| e.to_string());
    state.set_discovery_poll_reply_tx(None).await;
    out
}

#[tauri::command]
pub async fn rdm_identify(
    state: State<'_, AppState>,
    cfg: SenderConfig,
    port_index: u8,
    uid: String,
    on: bool,
) -> Result<(), String> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut relay = Some(rx);
    state.set_discovery_poll_reply_tx(Some(tx)).await;
    let out = rdm::set_identify(&cfg, port_index, &uid, on, &mut relay)
        .await
        .map_err(|e| e.to_string());
    state.set_discovery_poll_reply_tx(None).await;
    out
}

#[tauri::command]
pub async fn artnet_discover(
    state: State<'_, AppState>,
    cfg: SenderConfig,
    extra_broadcast_ips: Option<Vec<String>>,
    timeout_ms: Option<u64>,
) -> Result<Vec<discovery::ArtNetDiscoveredNode>, String> {
    let port = cfg.port;
    let timeout_ms = timeout_ms.unwrap_or(2000);
    let mut broadcast_hosts = discovery::subnet_broadcast_addrs();
    let t = cfg.target_ip.trim();
    if !t.is_empty() {
        broadcast_hosts.push(cfg.target_ip.clone());
    }
    broadcast_hosts.push("255.255.255.255".into());
    if let Some(extra) = extra_broadcast_ips {
        broadcast_hosts.extend(extra);
    }
    broadcast_hosts.retain(|s| !s.trim().is_empty());
    let mut uniq = std::collections::HashSet::new();
    broadcast_hosts.retain(|s| uniq.insert(s.clone()));

    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut relay_slot = Some(rx);
    state.set_discovery_poll_reply_tx(Some(tx)).await;
    let out = discovery::scan_artnet(&broadcast_hosts, port, timeout_ms, &mut relay_slot)
        .await
        .map_err(|e| e.to_string());
    state.set_discovery_poll_reply_tx(None).await;
    out
}
