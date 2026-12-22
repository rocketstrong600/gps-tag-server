//! Server-hosted WAV voice-call sound packs (`/api/box/audio` and `/api/box/audio/{name}`).
//!
//! Piezo buzzer RTTTL tunes live inside `box_logic.wasm`, while larger PCM `.wav`
//! clips played over VoLTE calls (`ec21d` `call.play`) are served here and cached
//! by SHA-256 on the box's `/data/gps-tag-box/audio/` directory.

use std::path::{Path, PathBuf};

use axum::{
    extract::{Path as AxumPath, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use tokio::fs;

use crate::{
    models::AudioClipInfo,
    server::{box_ota::hex_sha256, state::AppState},
};

/// Ensure `audio_dir` exists and contains at least a built-in `alert_tone.wav`
/// so VoLTE voice calls can be tested immediately before recording custom sound packs.
pub fn ensure_default_audio(audio_dir: &str) {
    let dir = Path::new(audio_dir);
    if let Err(e) = std::fs::create_dir_all(dir) {
        eprintln!("Could not create audio_dir '{}': {e}", dir.display());
        return;
    }
    let default_clip = dir.join("alert_tone.wav");
    if !default_clip.exists() {
        let wav = synthesize_alert_wav();
        if let Err(e) = std::fs::write(&default_clip, wav) {
            eprintln!("Could not write default alert_tone.wav: {e}");
        }
    }
}

/// Max clip size matching `gps-tag-box`'s `MAX_AUDIO_CLIP_BYTES` (4 MiB).
const MAX_AUDIO_CLIP_BYTES: u64 = 4 * 1024 * 1024;

/// Validate a clip filename (strict `[A-Za-z0-9._-]`, no path traversal, must end with `.wav`).
pub fn sanitize_clip_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('.')
        || trimmed.contains("..")
        || !trimmed.ends_with(".wav")
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(format!(
            "Invalid audio clip name '{name}' (use [A-Za-z0-9._-] ending in .wav)"
        ));
    }
    Ok(trimmed.to_string())
}

async fn clip_path(audio_dir: &str, name: &str) -> Result<PathBuf, String> {
    let clean = sanitize_clip_name(name)?;
    let dir_canon = fs::canonicalize(audio_dir)
        .await
        .map_err(|e| format!("Audio directory '{audio_dir}' unavailable: {e}"))?;
    let candidate = dir_canon.join(&clean);
    let file_canon = fs::canonicalize(&candidate)
        .await
        .map_err(|e| format!("Audio clip '{}' not found: {e}", candidate.display()))?;
    if !file_canon.starts_with(&dir_canon) {
        return Err("Audio clip path escapes audio_dir".to_string());
    }
    Ok(file_canon)
}

/// Load a WAV clip and return `(bytes, sha256)`, enforcing the box's 4 MiB cap.
async fn load_clip(audio_dir: &str, name: &str) -> Result<(Vec<u8>, String), String> {
    let path = clip_path(audio_dir, name).await?;
    let meta = fs::metadata(&path)
        .await
        .map_err(|e| format!("Could not stat '{}': {e}", path.display()))?;
    if meta.len() > MAX_AUDIO_CLIP_BYTES {
        return Err(format!(
            "Audio clip '{}' ({} bytes) exceeds 4 MiB box limit",
            path.display(),
            meta.len()
        ));
    }
    let bytes = fs::read(&path)
        .await
        .map_err(|e| format!("Audio clip '{}' not found: {e}", path.display()))?;
    let sha256 = hex_sha256(&bytes);
    Ok((bytes, sha256))
}

/// Build `(clip_url, sha256)` for dispatching `BoxCommand::PlaceCall` or `PrefetchAudio`.
pub async fn resolve_clip(
    audio_dir: &str,
    public_base_url: &str,
    name: &str,
) -> Result<(String, String), String> {
    let clean = sanitize_clip_name(name)?;
    let (_, sha256) = load_clip(audio_dir, &clean).await?;
    let url = format!("{}/api/box/audio/{clean}", public_base_url.trim_end_matches('/'));
    Ok((url, sha256))
}

/// List all `.wav` clips in `audio_dir` sorted alphabetically.
pub async fn list_clips(audio_dir: &str) -> Vec<AudioClipInfo> {
    let Ok(mut entries) = fs::read_dir(audio_dir).await else {
        return Vec::new();
    };
    let mut clips = Vec::new();
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("wav") {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if sanitize_clip_name(name).is_err() {
            continue;
        }
        if let Ok((bytes, sha256)) = load_clip(audio_dir, name).await {
            clips.push(AudioClipInfo {
                name: name.to_string(),
                sha256,
                size_bytes: bytes.len() as u64,
            });
        }
    }
    clips.sort_by(|a, b| a.name.cmp(&b.name));
    clips
}

/// `GET /api/box/audio` — JSON manifest of available voice-call WAV clips.
pub async fn manifest_handler(State(state): State<AppState>) -> Json<Vec<AudioClipInfo>> {
    Json(list_clips(&state.server_config.audio_dir).await)
}

/// `GET /api/box/audio/{name}` — streams a WAV clip with `X-Audio-Sha256`.
pub async fn clip_handler(
    State(state): State<AppState>,
    AxumPath(name): AxumPath<String>,
) -> Response {
    match load_clip(&state.server_config.audio_dir, &name).await {
        Ok((bytes, sha256)) => {
            let mut resp = (StatusCode::OK, bytes).into_response();
            let headers = resp.headers_mut();
            headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("audio/wav"));
            headers.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=86400"),
            );
            if let Ok(val) = HeaderValue::from_str(&sha256) {
                headers.insert("x-audio-sha256", val);
            }
            resp
        }
        Err(err) => (StatusCode::NOT_FOUND, err).into_response(),
    }
}

/// Synthesizes a 2.4-second 16 kHz 16-bit mono PCM WAV ominous 3-pulse alert tone
/// matching `ec21d`'s native 16 kHz mono VoLTE voice channel.
fn synthesize_alert_wav() -> Vec<u8> {
    const SAMPLE_RATE: u32 = 16_000;
    const TOTAL_SAMPLES: usize = (SAMPLE_RATE as usize) * 24 / 10; // 2.4 s
    let mut pcm = Vec::<i16>::with_capacity(TOTAL_SAMPLES);

    for i in 0..TOTAL_SAMPLES {
        let t = i as f32 / SAMPLE_RATE as f32;
        // Three 0.55 s low-mid warning pulses with 0.25 s silence gaps
        let cycle = t % 0.80;
        let sample = if cycle < 0.55 {
            let freq = if (t as u32).is_multiple_of(2) { 440.0 } else { 370.0 };
            let env = (cycle / 0.02).min(1.0).min((0.55 - cycle) / 0.04).max(0.0);
            let wave = (2.0 * std::f32::consts::PI * freq * t).sin() * 0.7
                + (2.0 * std::f32::consts::PI * (freq * 1.5) * t).sin() * 0.3;
            (wave * env * 14_000.0) as i16
        } else {
            0
        };
        pcm.push(sample);
    }

    let data_bytes = (pcm.len() * 2) as u32;
    let riff_size = 36 + data_bytes;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_size.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes()); // byte rate
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    for s in pcm {
        wav.extend_from_slice(&s.to_le_bytes());
    }
    wav
}
