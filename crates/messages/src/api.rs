//! What the Gamemaster's pages ask the server for.
use leptos::prelude::*;

use crate::model::{Recent, TeamMessage};

#[cfg(feature = "ssr")]
use crate::{
    model::{TEAM_MESSAGE_MAX, TEAM_MESSAGE_PREFIX},
    server::messages,
};
#[cfg(feature = "ssr")]
use flow::{
    api::{
        auth::{parse_phone, require_admin},
        games::get_active_game,
    },
    server::{flow, unix_now},
};

#[server]
pub async fn admin_list_comms() -> Result<Recent, ServerFnError> {
    require_admin().await?;
    Ok(Recent { now: unix_now(), entries: messages()?.list_recent(25).await? })
}

#[server]
pub async fn admin_list_audio_clips() -> Result<Vec<String>, ServerFnError> {
    require_admin().await?;
    Ok(messages()?.carrier.clips().await)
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
    messages()?.enqueue_sms(game_id, &to, body).await
}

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
        .fetch_one(&flow()?.pool)
        .await?;
    if !on_team {
        return Err(ServerFnError::new("That team isn't in this game"));
    }
    let queued = messages()?
        .enqueue_team_sms(game_id, team_id, &format!("{TEAM_MESSAGE_PREFIX}{text}"))
        .await?;
    if queued == 0 {
        return Err(ServerFnError::new("No one on this team has a confirmed phone number"));
    }
    Ok(queued)
}

#[server]
pub async fn admin_team_messages(game_id: i64, team_id: i64) -> Result<Vec<TeamMessage>, ServerFnError> {
    require_admin().await?;
    messages()?.team_messages(game_id, team_id).await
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
    let messages = messages()?;
    messages.carrier.check_clip(clip).await.map_err(ServerFnError::new)?;
    let game_id = get_active_game().await?.map(|g| g.id);
    messages.enqueue_call(game_id, &to, clip, fallback_sms.as_deref()).await
}

#[server]
pub async fn admin_retry_comms(id: i64) -> Result<bool, ServerFnError> {
    require_admin().await?;
    messages()?.retry_item(id).await
}
