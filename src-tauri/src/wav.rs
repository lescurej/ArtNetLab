use std::io::{Read, Write};

use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
pub struct WavRecordingData {
    pub timestamps: Vec<u64>,
    pub channels: Vec<Vec<u8>>,
    #[serde(default)]
    pub dmx_channels: Option<Vec<u16>>,
    #[serde(default)]
    pub net: Option<u8>,
    #[serde(default)]
    pub subnet: Option<u8>,
    #[serde(default)]
    pub universe: Option<u8>,
}

pub fn save_wav(path: &str, sample_rate: u32, data: &WavRecordingData) -> Result<(), String> {
    if sample_rate == 0 {
        return Err("Invalid WAV sample rate".to_string());
    }
    let mut file = std::fs::File::create(path).map_err(|e| e.to_string())?;

    let num_channels = data.channels.len() as u16;
    if num_channels == 0 {
        return Err("WAV recording has no channels".to_string());
    }
    let bits_per_sample = 8u16;
    let bytes_per_sample = bits_per_sample / 8;
    let block_align = num_channels * bytes_per_sample;
    let byte_rate = sample_rate * block_align as u32;
    let data_size = (data.timestamps.len() as u32) * block_align as u32;
    let metadata = serde_json::json!({
        "dmx_channels": data.dmx_channels,
        "net": data.net,
        "subnet": data.subnet,
        "universe": data.universe,
    })
    .to_string()
    .into_bytes();
    let metadata_chunk_size = 8 + metadata.len() as u32 + (metadata.len() as u32 % 2);
    let file_size = 36 + metadata_chunk_size + data_size;

    file.write_all(b"RIFF").map_err(|e| e.to_string())?;
    file.write_all(&file_size.to_le_bytes())
        .map_err(|e| e.to_string())?;
    file.write_all(b"WAVE").map_err(|e| e.to_string())?;

    file.write_all(b"fmt ").map_err(|e| e.to_string())?;
    file.write_all(&16u32.to_le_bytes())
        .map_err(|e| e.to_string())?;
    file.write_all(&1u16.to_le_bytes())
        .map_err(|e| e.to_string())?;
    file.write_all(&num_channels.to_le_bytes())
        .map_err(|e| e.to_string())?;
    file.write_all(&sample_rate.to_le_bytes())
        .map_err(|e| e.to_string())?;
    file.write_all(&byte_rate.to_le_bytes())
        .map_err(|e| e.to_string())?;
    file.write_all(&block_align.to_le_bytes())
        .map_err(|e| e.to_string())?;
    file.write_all(&bits_per_sample.to_le_bytes())
        .map_err(|e| e.to_string())?;

    file.write_all(b"anlc").map_err(|e| e.to_string())?;
    file.write_all(&(metadata.len() as u32).to_le_bytes())
        .map_err(|e| e.to_string())?;
    file.write_all(&metadata).map_err(|e| e.to_string())?;
    if metadata.len() % 2 == 1 {
        file.write_all(&[0]).map_err(|e| e.to_string())?;
    }

    file.write_all(b"data").map_err(|e| e.to_string())?;
    file.write_all(&data_size.to_le_bytes())
        .map_err(|e| e.to_string())?;

    for frame_idx in 0..data.timestamps.len() {
        for ch in 0..num_channels as usize {
            let value = data
                .channels
                .get(ch)
                .and_then(|channel| channel.get(frame_idx).copied())
                .unwrap_or(0);
            file.write_all(&[value]).map_err(|e| e.to_string())?;
        }
    }

    Ok(())
}

fn wav_chunk_bounds(
    buffer_len: usize,
    data_start: usize,
    chunk_size: u32,
) -> Result<(usize, usize), String> {
    let size = usize::try_from(chunk_size).map_err(|_| "WAV chunk too large".to_string())?;
    let chunk_end = data_start
        .checked_add(size)
        .ok_or_else(|| "WAV chunk size overflow".to_string())?;
    if chunk_end > buffer_len {
        return Err("Truncated WAV chunk".to_string());
    }
    let next_pos = chunk_end
        .checked_add(size % 2)
        .ok_or_else(|| "WAV chunk padding overflow".to_string())?;
    if next_pos > buffer_len {
        return Err("Truncated WAV chunk padding".to_string());
    }
    Ok((chunk_end, next_pos))
}

fn json_u8(value: &serde_json::Value, key: &str) -> Option<u8> {
    value.get(key).and_then(|v| v.as_u64()).map(|n| n as u8)
}

pub fn load_wav(path: &str) -> Result<WavRecordingData, String> {
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut buffer = Vec::new();
    file.read_to_end(&mut buffer).map_err(|e| e.to_string())?;

    if buffer.len() < 44 {
        return Err("File too small to be a valid WAV file".to_string());
    }

    let mut pos = 0;
    if &buffer[pos..pos + 4] != b"RIFF" {
        return Err("Invalid RIFF header".to_string());
    }
    pos += 8;
    if &buffer[pos..pos + 4] != b"WAVE" {
        return Err("Invalid WAVE header".to_string());
    }
    pos += 4;

    let mut sample_rate = 0u32;
    let mut num_channels = 0u16;
    let mut dmx_channels: Option<Vec<u16>> = None;
    let mut net = None;
    let mut subnet = None;
    let mut universe = None;

    while pos + 8 <= buffer.len() {
        let chunk_id = &buffer[pos..pos + 4];
        let chunk_size = u32::from_le_bytes([
            buffer[pos + 4],
            buffer[pos + 5],
            buffer[pos + 6],
            buffer[pos + 7],
        ]);
        pos += 8;
        let (_, next_pos) = wav_chunk_bounds(buffer.len(), pos, chunk_size)?;

        if chunk_id == b"fmt " {
            if chunk_size < 16 {
                return Err("Invalid fmt chunk size".to_string());
            }
            num_channels = u16::from_le_bytes([buffer[pos + 2], buffer[pos + 3]]);
            sample_rate = u32::from_le_bytes([
                buffer[pos + 4],
                buffer[pos + 5],
                buffer[pos + 6],
                buffer[pos + 7],
            ]);
            let bits_per_sample = u16::from_le_bytes([buffer[pos + 14], buffer[pos + 15]]);
            if bits_per_sample != 8 {
                return Err(format!(
                    "Expected 8 bits per sample, got {}",
                    bits_per_sample
                ));
            }
            if num_channels == 0 {
                return Err("Invalid WAV channel count".to_string());
            }
            if sample_rate == 0 {
                return Err("Invalid WAV sample rate".to_string());
            }
        } else if chunk_id == b"anlc" {
            let (chunk_end, _) = wav_chunk_bounds(buffer.len(), pos, chunk_size)?;
            read_anlc(&buffer[pos..chunk_end], &mut dmx_channels, &mut net, &mut subnet, &mut universe);
        } else if chunk_id == b"data" {
            return read_wav_data(
                &buffer,
                pos,
                chunk_size,
                num_channels,
                sample_rate,
                dmx_channels,
                net,
                subnet,
                universe,
            );
        }
        pos = next_pos;
    }

    Err("No data chunk found in WAV file".to_string())
}

fn read_anlc(
    bytes: &[u8],
    dmx_channels: &mut Option<Vec<u16>>,
    net: &mut Option<u8>,
    subnet: &mut Option<u8>,
    universe: &mut Option<u8>,
) {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return;
    };
    *dmx_channels = value.get("dmx_channels").and_then(|v| v.as_array()).map(|channels| {
        channels
            .iter()
            .filter_map(|ch| ch.as_u64().map(|n| n as u16))
            .collect()
    });
    *net = json_u8(&value, "net");
    *subnet = json_u8(&value, "subnet");
    *universe = json_u8(&value, "universe");
}

fn read_wav_data(
    buffer: &[u8],
    mut pos: usize,
    chunk_size: u32,
    num_channels: u16,
    sample_rate: u32,
    dmx_channels: Option<Vec<u16>>,
    net: Option<u8>,
    subnet: Option<u8>,
    universe: Option<u8>,
) -> Result<WavRecordingData, String> {
    if num_channels == 0 {
        return Err("Missing valid fmt chunk before data".to_string());
    }
    if sample_rate == 0 {
        return Err("Invalid WAV sample rate".to_string());
    }
    let num_frames = chunk_size as usize / num_channels as usize;
    let mut timestamps = Vec::with_capacity(num_frames);
    let mut channels = vec![Vec::with_capacity(num_frames); num_channels as usize];
    for frame_idx in 0..num_frames {
        timestamps.push((frame_idx as u64 * 1000) / sample_rate as u64);
        for ch in 0..num_channels as usize {
            if pos < buffer.len() {
                channels[ch].push(buffer[pos]);
                pos += 1;
            } else {
                channels[ch].push(0);
            }
        }
    }
    Ok(WavRecordingData {
        timestamps,
        channels,
        dmx_channels,
        net,
        subnet,
        universe,
    })
}
