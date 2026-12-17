use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use tokio::{
    net::UdpSocket,
    sync::mpsc,
    task::JoinHandle,
    time::{sleep, Duration, Instant},
};

use crate::artnet::{self, ReceiverConfig, SenderConfig};
use crate::wav::WavRecordingData;
use tauri::{AppHandle, Emitter};

#[derive(Clone, Copy, Default, PartialEq)]
pub enum AnimKind {
    #[default]
    Off,
    Sinusoid,
    Ramp,
    Square,
    Chaser,
    Noise,
}

pub fn anim_kind_from_code(code: u8) -> AnimKind {
    match code {
        1 => AnimKind::Sinusoid,
        2 => AnimKind::Ramp,
        3 => AnimKind::Square,
        4 => AnimKind::Chaser,
        5 => AnimKind::Noise,
        _ => AnimKind::Off,
    }
}

pub fn anim_kind_from_cmd(s: &str) -> AnimKind {
    match s.as_ref() {
        "sinusoid" => AnimKind::Sinusoid,
        "ramp" => AnimKind::Ramp,
        "square" => AnimKind::Square,
        "chaser" => AnimKind::Chaser,
        "noise" => AnimKind::Noise,
        _ => AnimKind::Off,
    }
}

#[derive(Clone, Copy)]
pub struct AnimationState {
    pub mode: AnimKind,
    pub frequency: f64,
    pub master_value: u8,
    pub is_running: bool,
    pub chaser_from: u16,
    pub chaser_to: u16,
    pub animation_targets: [bool; 512],
    pub animation_modes: [AnimKind; 512],
}

impl Default for AnimationState {
    fn default() -> Self {
        Self {
            mode: AnimKind::Off,
            frequency: 1.0,
            master_value: 255,
            is_running: false,
            chaser_from: 1,
            chaser_to: 512,
            animation_targets: [true; 512],
            animation_modes: [AnimKind::Off; 512],
        }
    }
}

pub fn sanitize_chaser_ends(mut a: u16, mut b: u16) -> (u16, u16) {
    a = a.clamp(1, 512);
    b = b.clamp(1, 512);
    if a > b {
        std::mem::swap(&mut a, &mut b);
    }
    (a, b)
}

pub fn sanitize_animation_targets(channels: Option<Vec<u16>>) -> [bool; 512] {
    let mut targets = [false; 512];
    if let Some(list) = channels {
        for ch in list {
            let idx = ch.saturating_sub(1) as usize;
            if idx < 512 {
                targets[idx] = true;
            }
        }
    }
    if targets.iter().any(|&x| x) {
        targets
    } else {
        [true; 512]
    }
}

pub fn sanitize_animation_modes(
    modes: Option<Vec<u8>>,
    fallback_mode: AnimKind,
    targets: [bool; 512],
) -> [AnimKind; 512] {
    let mut out = [AnimKind::Off; 512];
    if let Some(list) = modes {
        for (idx, code) in list.into_iter().take(512).enumerate() {
            out[idx] = anim_kind_from_code(code);
        }
        return out;
    }
    for idx in 0..512 {
        if targets[idx] {
            out[idx] = fallback_mode;
        }
    }
    out
}

#[derive(Clone)]
pub struct AppState {
    inner: Arc<Mutex<Inner>>,
    shared_udp: Arc<tokio::sync::Mutex<Option<Arc<UdpSocket>>>>,
    discovery_poll_tx: Arc<tokio::sync::Mutex<Option<mpsc::UnboundedSender<(SocketAddr, Vec<u8>)>>>>,
}

struct Inner {
    recv_cfg: ReceiverConfig,
    recv_task: Option<JoinHandle<()>>,
    send_cfg: SenderConfig,
    send_task: Option<JoinHandle<()>>,
    discovery_interval_sec: u64,
    channels: [u8; 512],
    sequence: u8,
    master: u8,
    play_generation: u64,
    play_task: Option<JoinHandle<()>>,
    animation_state: AnimationState,
    animation_task: Option<JoinHandle<()>>,
    event_filter: Option<(u8, u8, u8)>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                recv_cfg: ReceiverConfig::default(),
                recv_task: None,
                send_cfg: SenderConfig::default(),
                send_task: None,
                discovery_interval_sec: 10,
                channels: [0; 512],
                sequence: 0,
                master: 255,
                play_generation: 0,
                play_task: None,
                animation_state: AnimationState::default(),
                animation_task: None,
                event_filter: None,
            })),
            shared_udp: Arc::new(tokio::sync::Mutex::new(None)),
            discovery_poll_tx: Arc::new(tokio::sync::Mutex::new(None)),
        }
    }
}

impl AppState {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn set_discovery_poll_reply_tx(
        &self,
        tx: Option<mpsc::UnboundedSender<(SocketAddr, Vec<u8>)>>,
    ) {
        *self.discovery_poll_tx.lock().await = tx;
    }

    pub async fn udp_for_send(&self) -> Result<Arc<UdpSocket>> {
        let mut g = self.shared_udp.lock().await;
        if g.is_none() {
            *g = Some(Arc::new(artnet::sender_socket().await?));
        }
        Ok(g.as_ref().unwrap().clone())
    }

    pub fn snapshot_channels_tick_seq(&self) -> ([u8; 512], u8) {
        let mut g = self.inner.lock().unwrap();
        let data = g.channels;
        g.sequence = g.sequence.wrapping_add(1);
        (data, g.sequence)
    }

    pub fn get_receiver_config(&self) -> ReceiverConfig {
        self.inner.lock().unwrap().recv_cfg.clone()
    }

    pub fn set_receiver_config(&self, cfg: ReceiverConfig) {
        self.inner.lock().unwrap().recv_cfg = cfg;
    }

    pub fn get_sender_config(&self) -> SenderConfig {
        self.inner.lock().unwrap().send_cfg.clone()
    }

    pub fn set_sender_config(&self, cfg: SenderConfig) {
        self.inner.lock().unwrap().send_cfg = cfg;
    }

    pub fn get_discovery_interval_sec(&self) -> u64 {
        self.inner.lock().unwrap().discovery_interval_sec
    }

    pub fn set_discovery_interval_sec(&self, sec: u64) {
        self.inner.lock().unwrap().discovery_interval_sec = sec.min(86400);
    }

    pub fn get_master(&self) -> u8 {
        self.inner.lock().unwrap().master
    }

    pub fn set_master(&self, value: u8) {
        let mut g = self.inner.lock().unwrap();
        g.master = value;
        g.animation_state.master_value = value;
    }

    pub fn snapshot_channels(&self) -> [u8; 512] {
        self.inner.lock().unwrap().channels
    }

    pub fn set_channels(&self, values: &[u8]) {
        self.inner.lock().unwrap().channels.copy_from_slice(values);
    }

    pub fn stop_receiver(&self) {
        if let Some(handle) = self.inner.lock().unwrap().recv_task.take() {
            handle.abort();
        }
    }

    pub fn stop_sender(&self) {
        if let Some(handle) = self.inner.lock().unwrap().send_task.take() {
            handle.abort();
        }
    }

    pub fn sender_stream_active(&self) -> bool {
        self.inner
            .lock()
            .unwrap()
            .send_task
            .as_ref()
            .is_some_and(|h| !h.is_finished())
    }

    pub fn set_receiver_task(&self, task: JoinHandle<()>) {
        self.inner.lock().unwrap().recv_task = Some(task);
    }

    pub fn set_sender_task(&self, task: JoinHandle<()>) {
        self.inner.lock().unwrap().send_task = Some(task);
    }

    pub fn set_play_task(&self, task: JoinHandle<()>) {
        self.inner.lock().unwrap().play_task = Some(task);
    }

    pub fn begin_playback(&self) -> u64 {
        let mut g = self.inner.lock().unwrap();
        g.play_generation = g.play_generation.wrapping_add(1);
        if let Some(h) = g.play_task.take() {
            h.abort();
        }
        g.play_generation
    }

    pub fn playback_is_current(&self, generation: u64) -> bool {
        self.inner.lock().unwrap().play_generation == generation
    }

    pub fn stop_playback(&self) {
        let mut g = self.inner.lock().unwrap();
        g.play_generation = g.play_generation.wrapping_add(1);
        if let Some(h) = g.play_task.take() {
            h.abort();
        }
    }

    pub fn set_event_filter(&self, filter: Option<(u8, u8, u8)>) {
        self.inner.lock().unwrap().event_filter = filter;
    }

    pub fn set_animation_task(&self, task: JoinHandle<()>) {
        self.inner.lock().unwrap().animation_task = Some(task);
    }

    pub fn stop_animation(&self) {
        if let Some(handle) = self.inner.lock().unwrap().animation_task.take() {
            handle.abort();
        }
        self.inner.lock().unwrap().animation_state.is_running = false;
    }

    pub fn set_animation_state(&self, state: AnimationState) {
        let mut g = self.inner.lock().unwrap();
        g.master = state.master_value;
        g.animation_state = state;
    }

    pub fn patch_animation_live(
        &self,
        frequency: f64,
        master_value: u8,
        chaser_from: Option<u16>,
        chaser_to: Option<u16>,
        channels: Option<Vec<u16>>,
        modes: Option<Vec<u8>>,
    ) {
        let mut g = self.inner.lock().unwrap();
        g.master = master_value;
        let a = &mut g.animation_state;
        if !a.is_running {
            return;
        }
        a.frequency = frequency.abs().max(1e-3);
        a.master_value = master_value;
        a.animation_targets = sanitize_animation_targets(channels);
        a.animation_modes = sanitize_animation_modes(modes, a.mode, a.animation_targets);
        if a.animation_modes.iter().any(|m| *m == AnimKind::Chaser) {
            if let (Some(cf), Some(ct)) = (chaser_from, chaser_to) {
                let (f, t) = sanitize_chaser_ends(cf, ct);
                a.chaser_from = f;
                a.chaser_to = t;
            }
        }
    }
}

pub fn scale_output(values: &[u8; 512], master: u8) -> [u8; 512] {
    let mut out = [0u8; 512];
    let master = master as u16;
    for i in 0..512 {
        out[i] = ((values[i] as u16 * master) / 255) as u8;
    }
    out
}

#[inline(always)]
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E3779B97F4A7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D049BB133111EB);
    x ^ (x >> 31)
}

#[inline(always)]
fn noise_unit(channel: usize, step: u64) -> f64 {
    let seed = ((channel as u64 + 1) << 32) ^ step;
    let n = splitmix64(seed);
    (n as f64) / (u64::MAX as f64)
}

#[inline(always)]
fn animation_has_active_modes(animation: &AnimationState) -> bool {
    animation
        .animation_modes
        .iter()
        .any(|mode| *mode != AnimKind::Off)
}

fn generate_animation_frame(
    time_ms: u64,
    animation: AnimationState,
    mut values: [u8; 512],
) -> [u8; 512] {
    if !animation_has_active_modes(&animation) {
        return values;
    }
    let fq = animation.frequency.abs().max(1e-3);
    let period_ms = (1000.0 / fq).max(1.0) as u64;
    let t_frac = ((time_ms % period_ms) as f64 / period_ms as f64).clamp(0.0, 1.0);
    let sinusoid_v = {
        let shape = ((2.0 * std::f64::consts::PI * t_frac).sin() + 1.0) / 2.0;
        (shape * 255.0).round().clamp(0.0, 255.0) as u8
    };
    let ramp_v = (t_frac * 255.0).round().clamp(0.0, 255.0) as u8;
    let square_v = if (2.0 * std::f64::consts::PI * t_frac).sin() > 0.0 {
        255
    } else {
        0
    };
    let period_non_zero = period_ms.max(1);
    let step = time_ms / period_non_zero;
    let frac = ((time_ms % period_non_zero) as f64 / period_non_zero as f64).clamp(0.0, 1.0);
    let (chase_lo, chase_hi) = sanitize_chaser_ends(animation.chaser_from, animation.chaser_to);
    let mut chaser_targets: Vec<usize> = Vec::new();

    for idx in 0..512 {
        if !animation.animation_targets[idx] {
            continue;
        }
        match animation.animation_modes[idx] {
            AnimKind::Off | AnimKind::Chaser => {}
            AnimKind::Sinusoid => values[idx] = sinusoid_v,
            AnimKind::Ramp => values[idx] = ramp_v,
            AnimKind::Square => values[idx] = square_v,
            AnimKind::Noise => {
                let a = noise_unit(idx, step);
                let b = noise_unit(idx, step + 1);
                values[idx] = ((a + (b - a) * frac) * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    for idx in (chase_lo as usize - 1)..=(chase_hi as usize - 1) {
        if animation.animation_targets[idx] && animation.animation_modes[idx] == AnimKind::Chaser {
            chaser_targets.push(idx);
        }
    }

    if !chaser_targets.is_empty() {
        for idx in &chaser_targets {
            values[*idx] = 0;
        }
        let span = chaser_targets.len().max(1);
        let cycle_ms = period_non_zero.saturating_mul(span as u64).max(1);
        let phase = time_ms % cycle_ms;
        let idx = (phase / period_non_zero).min(span as u64 - 1) as usize;
        values[chaser_targets[idx]] = 255;
    }

    values
}

pub async fn run_animation_task(app_state: AppState, app: AppHandle) -> Result<()> {
    let mut interval = tokio::time::interval(Duration::from_millis(16));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let t0 = Instant::now();
    let mut prev_frame: Option<[u8; 512]> = None;

    loop {
        interval.tick().await;

        let animation = {
            let inner = app_state.inner.lock().unwrap();
            inner.animation_state
        };

        if !animation.is_running || !animation_has_active_modes(&animation) {
            prev_frame = None;
            continue;
        }

        let time_ms = t0.elapsed().as_millis() as u64;
        let base = app_state.snapshot_channels();
        let frame = generate_animation_frame(time_ms, animation, base);
        if prev_frame.as_ref() == Some(&frame) {
            continue;
        }

        prev_frame = Some(frame);
        app_state.set_channels(&frame);
        let _ = app.emit("sender:preview", frame.as_slice());
    }
}

pub async fn run_receiver_task(
    sock: UdpSocket,
    window: tauri::AppHandle,
    app_state: AppState,
) -> Result<()> {
    let mut buf = [0u8; 2048];

    loop {
        let (n, from) = sock.recv_from(&mut buf).await?;

        if let Ok(frame) = artnet::parse_artdmx(&buf[..n]) {
            let _ = window.emit("artnet:dmx", &frame);
            let pass = {
                let g = app_state.inner.lock().unwrap();
                match g.event_filter {
                    Some((net, sub, uni)) => {
                        frame.net == net && frame.subnet == sub && frame.universe == uni
                    }
                    None => true,
                }
            };
            if pass {
                let _ = window.emit("artnet:dmx_filtered", &frame);
            }
        } else if n >= 10 && &buf[..8] == b"Art-Net\0" {
            let op = u16::from_le_bytes([buf[8], buf[9]]);
            if matches!(op, 0x2100 | 0x8100 | 0x8300) {
                let gate = app_state.discovery_poll_tx.lock().await;
                if let Some(ref tx) = *gate {
                    let _ = tx.send((from, buf[..n].to_vec()));
                }
            }
        }
    }
}

pub async fn run_sender_task(app_state: AppState) -> Result<()> {
    let sock = app_state.udp_for_send().await?;
    let mut pkt = Vec::with_capacity(530);
    loop {
        let cfg = app_state.get_sender_config();
        let (raw, seq) = app_state.snapshot_channels_tick_seq();
        let data = scale_output(&raw, app_state.get_master());
        artnet::send_artdmx_with_buffer(sock.as_ref(), &cfg, &data, seq, &mut pkt).await?;
        let period_ms = ((1000.0f32 / cfg.fps.max(1) as f32).round() as u64).max(1);
        sleep(Duration::from_millis(period_ms)).await;
    }
}

fn emit_playback_position(app: &AppHandle, last_emit: &mut Instant, t_ms: u64) {
    if last_emit.elapsed() >= Duration::from_millis(200) {
        let _ = app.emit("playback:position", t_ms);
        *last_emit = Instant::now();
    }
}

pub async fn run_play_task(
    path: String,
    app_state: AppState,
    app: AppHandle,
    start_ms: u64,
    loop_playback: bool,
) -> Result<()> {
    use std::io::{BufRead, BufReader};
    let sock = app_state.udp_for_send().await?;
    let mut active_start_ms = start_ms;
    loop {
        let file = std::fs::File::open(&path)?;
        let mut lines = BufReader::new(file).lines();
        let mut first = true;
        let mut channels: Vec<usize> = (1..=512).collect();
        let mut last_t: Option<u64> = None;
        let mut last_emit = Instant::now() - Duration::from_secs(1);
        while let Some(line) = lines.next() {
            let line = line?;
            if first {
                first = false;
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&line) {
                    if val.get("format").is_some() {
                        if let Some(arr) = val.get("channels").and_then(|v| v.as_array()) {
                            let parsed_channels: Vec<usize> = arr
                                .iter()
                                .filter_map(|n| n.as_u64())
                                .filter(|x| (1..=512).contains(x))
                                .map(|x| x as usize)
                                .collect();
                            if !parsed_channels.is_empty() {
                                channels = parsed_channels;
                            }
                        }
                        continue;
                    }
                }
            }
            #[derive(serde::Deserialize)]
            struct Line {
                t_ms: u64,
                net: u8,
                subnet: u8,
                universe: u8,
                values: Vec<u8>,
            }
            let rec: Line = serde_json::from_str(&line)?;
            if rec.t_ms < active_start_ms {
                continue;
            }
            if let Some(prev) = last_t {
                let delta = rec.t_ms.saturating_sub(prev);
                if delta > 0 {
                    sleep(Duration::from_millis(delta)).await;
                }
            }
            last_t = Some(rec.t_ms);
            let mut send_cfg = app_state.get_sender_config();
            send_cfg.net = rec.net;
            send_cfg.subnet = rec.subnet;
            send_cfg.universe = rec.universe;
            let mut arr = [0u8; 512];
            for (idx, ch) in channels.iter().enumerate() {
                if idx < rec.values.len() && *ch >= 1 && *ch <= 512 {
                    arr[*ch - 1] = rec.values[idx];
                }
            }
            crate::artnet::send_artdmx(sock.as_ref(), &send_cfg, &arr, 0).await?;
            emit_playback_position(&app, &mut last_emit, rec.t_ms);
        }
        if !loop_playback {
            break;
        }
        active_start_ms = 0;
    }
    Ok(())
}

pub async fn run_wav_play_task(
    wav_data: WavRecordingData,
    app_state: AppState,
    app: AppHandle,
    start_ms: u64,
    loop_playback: bool,
) -> Result<()> {
    let sock = app_state.udp_for_send().await?;
    let dmx_channels: Vec<Option<usize>> = wav_data
        .dmx_channels
        .as_ref()
        .filter(|channels| channels.len() == wav_data.channels.len())
        .map(|channels| {
            channels
                .iter()
                .map(|ch| {
                    if (1..=512).contains(ch) {
                        Some((ch - 1) as usize)
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_else(|| (0..wav_data.channels.len()).map(Some).collect());
    let mut active_start_ms = start_ms;
    loop {
        let mut last_t: Option<u64> = None;
        let mut last_emit = Instant::now() - Duration::from_secs(1);
        for frame_idx in 0..wav_data.timestamps.len() {
            let t_ms = wav_data.timestamps[frame_idx];
            if t_ms < active_start_ms {
                continue;
            }

            if let Some(prev) = last_t {
                let delta = t_ms.saturating_sub(prev);
                if delta > 0 {
                    sleep(Duration::from_millis(delta)).await;
                }
            }
            last_t = Some(t_ms);

            let mut arr = [0u8; 512];
            for (source_idx, target_idx) in dmx_channels.iter().enumerate() {
                if let Some(target_idx) = target_idx {
                    if *target_idx < 512 && frame_idx < wav_data.channels[source_idx].len() {
                        arr[*target_idx] = wav_data.channels[source_idx][frame_idx];
                    }
                }
            }

            let mut send_cfg = app_state.get_sender_config();
            if let (Some(net), Some(subnet), Some(universe)) =
                (wav_data.net, wav_data.subnet, wav_data.universe)
            {
                send_cfg.net = net;
                send_cfg.subnet = subnet;
                send_cfg.universe = universe;
            }
            artnet::send_artdmx(sock.as_ref(), &send_cfg, &arr, 0).await?;
            emit_playback_position(&app, &mut last_emit, t_ms);
        }
        if !loop_playback {
            break;
        }
        active_start_ms = 0;
    }
    Ok(())
}
