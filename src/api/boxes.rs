use box_proto::{BoxCommand, BoxSnapshot, CommandAck};
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

#[cfg(feature = "ssr")]
use std::time::Duration;

#[cfg(feature = "ssr")]
use crate::api::{auth::require_admin, boxes, db, srv_cfg};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoxWasmInfo {
    pub sha256: String,
    pub size_bytes: u64,
}

/// A Box allowed to connect, by its public key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoxKeyInfo {
    pub box_id: String,
    /// Unpadded base64url Ed25519 public key, as the Box prints it.
    pub public_key: String,
    pub registered_at: i64,
}

#[server]
pub async fn admin_list_box_keys() -> Result<Vec<BoxKeyInfo>, ServerFnError> {
    require_admin().await?;
    Ok(boxes()?.keys().list().await?)
}

/// Lets the Box `box_id` connect with the key it printed at startup.
#[server]
pub async fn admin_register_box_key(
    box_id: String,
    public_key: String,
) -> Result<(), ServerFnError> {
    require_admin().await?;
    boxes()?
        .register_key(box_id.trim(), &public_key)
        .await
        .map_err(ServerFnError::new)
}

/// Revokes a Box: it can't reconnect or download, and the server ignores it from now on.
#[server]
pub async fn admin_remove_box_key(box_id: String) -> Result<(), ServerFnError> {
    require_admin().await?;
    boxes()?
        .remove_key(&box_id)
        .await
        .map_err(ServerFnError::new)
}

#[server]
pub async fn admin_list_boxes() -> Result<Vec<BoxSnapshot>, ServerFnError> {
    require_admin().await?;
    let boxes = boxes()?;
    if boxes.stopped() {
        return Err(ServerFnError::new(
            "The connection to the Boxes has stopped. Restart the server to get it back.",
        ));
    }
    Ok(boxes.list_boxes())
}

#[server]
pub async fn admin_box_wasm_info() -> Result<Option<BoxWasmInfo>, ServerFnError> {
    require_admin().await?;
    let cfg = srv_cfg()?;
    match crate::server::box_ota::load_box_wasm(&cfg.box_wasm_path).await {
        Ok(artifact) => Ok(Some(BoxWasmInfo {
            sha256: artifact.sha256,
            size_bytes: artifact.bytes.len() as u64,
        })),
        Err(_) => Ok(None),
    }
}

#[server]
pub async fn admin_send_box_command(
    box_id: String,
    cmd: BoxCommand,
) -> Result<CommandAck, ServerFnError> {
    require_admin().await?;
    boxes()?
        .send_command(&box_id, cmd, Duration::from_secs(5))
        .await
        .map_err(ServerFnError::new)
}

#[server]
pub async fn admin_ping_box(box_id: String) -> Result<CommandAck, ServerFnError> {
    admin_send_box_command(box_id, BoxCommand::Ping).await
}

#[server]
pub async fn admin_beep_box(box_id: String) -> Result<CommandAck, ServerFnError> {
    admin_send_box_command(
        box_id,
        BoxCommand::PlaySound {
            name: "alert".to_string(),
            repeat: 0,
        },
    )
    .await
}

/// Turns a Box off. A phone writing its NFC tag turns it back on.
#[server]
pub async fn admin_power_off_box(box_id: String) -> Result<CommandAck, ServerFnError> {
    admin_send_box_command(box_id, BoxCommand::PowerOff { wake_on_nfc: true }).await
}

#[server]
pub async fn admin_sync_box_nfc(box_id: String) -> Result<CommandAck, ServerFnError> {
    require_admin().await?;
    let pool = db()?;
    let claim_code: Option<String> =
        sqlx::query_scalar("SELECT claim_code FROM game_sessions WHERE is_active = 1 LIMIT 1")
            .fetch_optional(&pool)
            .await?;
    let Some(code) = claim_code else {
        return Err(ServerFnError::new(
            "Activate a game first so there is a claim code to write",
        ));
    };
    boxes()?
        .sync_claim_nfc_to_box(&box_id, &code, Duration::from_secs(5))
        .await
        .map_err(ServerFnError::new)
}

#[server]
pub async fn admin_update_box_wasm(box_id: String) -> Result<CommandAck, ServerFnError> {
    require_admin().await?;
    let cfg = srv_cfg()?;
    let artifact = crate::server::box_ota::load_box_wasm(&cfg.box_wasm_path)
        .await
        .map_err(ServerFnError::new)?;
    let url = format!(
        "{}/api/box/logic.wasm",
        cfg.effective_box_base_url().trim_end_matches('/')
    );
    boxes()?
        .send_command(
            &box_id,
            BoxCommand::UpdateWasm {
                url,
                sha256: artifact.sha256,
            },
            Duration::from_secs(30),
        )
        .await
        .map_err(ServerFnError::new)
}

/// Push `PrefetchAudio` commands for every `.wav` clip in `audio_dir` to a specific box.
#[server]
pub async fn admin_prefetch_box_audio(box_id: String) -> Result<usize, ServerFnError> {
    require_admin().await?;
    let cfg = srv_cfg()?;
    let clips = crate::server::audio::list_clips(&cfg.audio_dir).await;
    let box_mgr = boxes()?;
    let mut queued = 0usize;
    for clip in clips {
        let clip_url = format!(
            "{}/api/box/audio/{}",
            cfg.effective_box_base_url().trim_end_matches('/'),
            clip.name
        );
        box_mgr
            .send_command_no_wait(
                &box_id,
                BoxCommand::PrefetchAudio {
                    clip_url,
                    clip_sha256: clip.sha256,
                },
            )
            .map_err(ServerFnError::new)?;
        queued += 1;
    }
    Ok(queued)
}
