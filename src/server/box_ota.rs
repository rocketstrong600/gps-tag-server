use axum::{
    extract::State,
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use sha2::{Digest, Sha256};

use crate::server::state::AppState;

pub struct WasmArtifact {
    pub bytes: Vec<u8>,
    pub sha256: String,
}

pub fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

/// Read the current `box_logic.wasm` from disk on demand so rebuilding the WASM
/// crate immediately makes the new binary available for OTA without restarting the server.
pub async fn load_box_wasm(path: &str) -> Result<WasmArtifact, String> {
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|e| format!("Could not read box WASM at '{path}': {e}"))?;
    let sha256 = hex_sha256(&bytes);
    Ok(WasmArtifact { bytes, sha256 })
}

/// `GET /api/box/logic.wasm` — streams the compiled guest module with its SHA-256 header.
pub async fn wasm_handler(State(state): State<AppState>) -> Response {
    match load_box_wasm(&state.server_config.box_wasm_path).await {
        Ok(artifact) => {
            let mut resp = (StatusCode::OK, artifact.bytes).into_response();
            let headers = resp.headers_mut();
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/wasm"),
            );
            headers.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("no-store"),
            );
            if let Ok(val) = HeaderValue::from_str(&artifact.sha256) {
                headers.insert("x-wasm-sha256", val);
            }
            resp
        }
        Err(err) => (StatusCode::NOT_FOUND, err).into_response(),
    }
}

/// `GET /api/box/logic.sha256` — returns the lowercase hex SHA-256 of the current guest module.
pub async fn sha256_handler(State(state): State<AppState>) -> Response {
    match load_box_wasm(&state.server_config.box_wasm_path).await {
        Ok(artifact) => {
            let mut resp = (StatusCode::OK, artifact.sha256).into_response();
            resp.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            );
            resp.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("no-store"),
            );
            resp
        }
        Err(err) => (StatusCode::NOT_FOUND, err).into_response(),
    }
}
