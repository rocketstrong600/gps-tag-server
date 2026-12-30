//! Timers the Gamemaster starts and ends by hand.
use leptos::prelude::*;

use crate::model::TimerStatus;

#[cfg(feature = "ssr")]
use super::auth::require_admin;
#[cfg(feature = "ssr")]
use crate::server::{
    flow,
    timers::{self, NewTimer},
    unix_now,
};

/// Start a timer on a team, or on everyone, in a game that's running or paused.
#[server]
pub async fn admin_create_timed_effect(
    game_id: i64,
    kind: String,
    label: String,
    instructions: Option<String>,
    consequence: Option<String>,
    target_team_id: Option<i64>,
    source_team_id: Option<i64>,
    duration_secs: i64,
) -> Result<i64, ServerFnError> {
    require_admin().await?;
    let flow = flow()?;
    let timer = NewTimer {
        kind: &kind,
        effect_type: timers::BY_HAND,
        label: label.trim(),
        instructions: given(&instructions),
        consequence: given(&consequence),
        target: target_team_id,
        source: source_team_id,
        secs: duration_secs,
    };
    flow.rules.check_timer(&timer)?;
    if timer.label.is_empty() {
        return Err(ServerFnError::new("Enter an effect label"));
    }
    if !(1..=86_400).contains(&duration_secs) {
        return Err(ServerFnError::new("Duration must be between 1 and 86400 seconds"));
    }

    let mut tx = flow.pool.begin_with("BEGIN IMMEDIATE").await?;
    let id = timers::add(&mut tx, game_id, timer, unix_now()).await?;
    tx.commit().await?;

    flow.timers_changed(game_id);
    Ok(id)
}

/// A field with something in it.
#[cfg(feature = "ssr")]
fn given(field: &Option<String>) -> Option<&str> {
    field.as_deref().map(str::trim).filter(|text| !text.is_empty())
}

/// End a timer now: as if it ran out, as broken, or called off.
#[server]
pub async fn admin_end_timed_effect(
    game_id: i64,
    effect_id: i64,
    status: TimerStatus,
) -> Result<(), ServerFnError> {
    require_admin().await?;
    if status == TimerStatus::Active {
        return Err(ServerFnError::new("End status cannot be active"));
    }

    let flow = flow()?;
    let mut tx = flow.pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = unix_now();
    // One already due ran out, whatever the Gamemaster picks now.
    let expired = flow.rules.expire(&mut tx, game_id, now).await?;
    let ended = flow.rules.end_timer(&mut tx, game_id, effect_id, status, now).await?;
    let ended = ended.ok_or_else(|| ServerFnError::new("Active effect not found"))?;
    tx.commit().await?;

    expired(&flow);
    ended(&flow);
    Ok(())
}
