use leptos::prelude::*;

use crate::models::{AudioClipInfo, CommsList, TeamMessage};

#[cfg(feature = "ssr")]
use crate::api::{
    auth::{parse_phone, require_admin},
    boxes, comms, db,
    games::get_active_game,
    srv_cfg,
};

#[server]
pub async fn admin_list_comms() -> Result<CommsList, ServerFnError> {
    require_admin().await?;
    let entries = comms()?.list_recent(25).await.map_err(ServerFnError::new)?;
    Ok(CommsList { now: crate::server::unix_now(), entries })
}

#[server]
pub async fn admin_list_audio_clips() -> Result<Vec<AudioClipInfo>, ServerFnError> {
    require_admin().await?;
    let cfg = srv_cfg()?;
    Ok(crate::server::audio::list_clips(&cfg.audio_dir).await)
}

#[server]
pub async fn admin_send_sms(to_number: String, text: String) -> Result<i64, ServerFnError> {
    require_admin().await?;
    let to = parse_phone(&to_number)?;
    let body = text.trim();
    if body.is_empty() {
        return Err(ServerFnError::new("Enter a message"));
    }
    let game_id = get_active_game().await?.map(|g| g.id);
    comms()?
        .enqueue_sms(game_id, &to, body)
        .await
        .map_err(ServerFnError::new)
}

/// The longest team text: three SMS segments.
pub const TEAM_MESSAGE_MAX: usize = 450;
/// Put before a team text, so players know who sent it: it arrives from the
/// Box's SIM, a number they won't have saved.
pub const TEAM_MESSAGE_PREFIX: &str = "Gamemaster: ";

/// Texts every confirmed phone on a team. Returns how many were queued.
#[server]
pub async fn admin_message_team(game_id: i64, team_id: i64, text: String) -> Result<u64, ServerFnError> {
    require_admin().await?;
    let text = text.trim();
    if text.is_empty() {
        return Err(ServerFnError::new("Enter a message"));
    }
    if text.chars().count() > TEAM_MESSAGE_MAX {
        return Err(ServerFnError::new(format!("Keep it to {TEAM_MESSAGE_MAX} characters")));
    }
    let on_team: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM teams WHERE id = ? AND game_id = ?)")
        .bind(team_id)
        .bind(game_id)
        .fetch_one(&db()?)
        .await?;
    if !on_team {
        return Err(ServerFnError::new("That team isn't in this game"));
    }
    let queued = comms()?
        .enqueue_team_sms(game_id, team_id, &format!("{TEAM_MESSAGE_PREFIX}{text}"))
        .await
        .map_err(ServerFnError::new)?;
    if queued == 0 {
        return Err(ServerFnError::new("No one on this team has a confirmed phone number"));
    }
    Ok(queued)
}

#[server]
pub async fn admin_team_messages(game_id: i64, team_id: i64) -> Result<Vec<TeamMessage>, ServerFnError> {
    require_admin().await?;
    comms()?.team_messages(game_id, team_id).await.map_err(ServerFnError::new)
}

#[server]
pub async fn admin_place_call(
    to_number: String,
    clip_name: String,
    fallback_sms: Option<String>,
) -> Result<i64, ServerFnError> {
    require_admin().await?;
    let to = parse_phone(&to_number)?;
    let clip = clip_name.trim();
    if clip.is_empty() {
        return Err(ServerFnError::new("Select an audio clip"));
    }
    let cfg = srv_cfg()?;
    // Verify the requested WAV clip exists before queueing.
    crate::server::audio::resolve_clip(&cfg.audio_dir, cfg.effective_box_base_url(), clip)
        .await
        .map_err(ServerFnError::new)?;

    let game_id = get_active_game().await?.map(|g| g.id);
    comms()?
        .enqueue_call(game_id, &to, clip, fallback_sms.as_deref())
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
