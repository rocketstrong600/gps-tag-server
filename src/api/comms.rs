use leptos::prelude::*;

use crate::models::{AudioClipInfo, CommsItem};

#[cfg(feature = "ssr")]
use crate::api::{auth::require_admin, boxes, comms, games::get_active_game, srv_cfg};

#[server]
pub async fn admin_list_comms() -> Result<Vec<CommsItem>, ServerFnError> {
    require_admin().await?;
    comms()?
        .list_recent(25)
        .await
        .map_err(ServerFnError::new)
}

#[server]
pub async fn admin_list_audio_clips() -> Result<Vec<AudioClipInfo>, ServerFnError> {
    require_admin().await?;
    let cfg = srv_cfg()?;
    Ok(crate::server::audio::list_clips(&cfg.audio_dir))
}

#[server]
pub async fn admin_send_sms(to_number: String, text: String) -> Result<i64, ServerFnError> {
    require_admin().await?;
    let to = to_number.trim();
    let body = text.trim();
    if to.is_empty() || body.is_empty() {
        return Err(ServerFnError::new("Phone number and SMS text are required"));
    }
    let game_id = get_active_game().await?.map(|g| g.id);
    comms()?
        .enqueue_sms(game_id, to, body)
        .await
        .map_err(ServerFnError::new)
}

#[server]
pub async fn admin_place_call(
    to_number: String,
    clip_name: String,
    fallback_sms: Option<String>,
) -> Result<i64, ServerFnError> {
    require_admin().await?;
    let to = to_number.trim();
    let clip = clip_name.trim();
    if to.is_empty() || clip.is_empty() {
        return Err(ServerFnError::new("Phone number and audio clip are required"));
    }
    let cfg = srv_cfg()?;
    // Verify the requested WAV clip exists before queueing.
    crate::server::audio::resolve_clip(&cfg.audio_dir, cfg.effective_box_base_url(), clip)
        .map_err(ServerFnError::new)?;

    let game_id = get_active_game().await?.map(|g| g.id);
    comms()?
        .enqueue_call(game_id, to, clip, fallback_sms.as_deref())
        .await
        .map_err(ServerFnError::new)
}

#[server]
pub async fn admin_retry_comms(id: i64) -> Result<bool, ServerFnError> {
    require_admin().await?;
    comms()?.retry_item(id).await.map_err(ServerFnError::new)
}

/// Push `PrefetchAudio` commands for every `.wav` clip in `audio_dir` to a specific box.
#[server]
pub async fn admin_prefetch_box_audio(box_id: String) -> Result<usize, ServerFnError> {
    require_admin().await?;
    let cfg = srv_cfg()?;
    let clips = crate::server::audio::list_clips(&cfg.audio_dir);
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
                box_proto::BoxCommand::PrefetchAudio {
                    clip_url,
                    clip_sha256: clip.sha256,
                },
            )
            .map_err(ServerFnError::new)?;
        queued += 1;
    }
    Ok(queued)
}
