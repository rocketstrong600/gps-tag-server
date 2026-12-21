//! Curse channel limits: how many curses a channel allows on a team at once,
//! and the pause-aware cooldown after its last one ends. Scope (`applies_to`)
//! says which teams the limit protects.
use super::*;
use card_studio::{
    card_table::{ChannelState, ChannelStatus, Countdown, PlayBlock},
    schema::ChannelScope,
};
use sqlx::SqliteConnection;
use std::collections::BTreeSet;

use super::effect::{Clock, NewEffect, CHANNEL_COOLDOWN};
use crate::{models::TimedEffectKind, server::pack_snapshot::scope_from_db};

struct Channel {
    name: String,
    scope: ChannelScope,
    max_active: i64,
    cooldown_secs: i64,
}

async fn channel(conn: &mut SqliteConnection, game: i64, key: &str) -> Result<Option<Channel>> {
    let row: Option<(String, String, i64, i64)> = sqlx::query_as(
        "SELECT name, applies_to, max_active, cooldown_secs FROM game_curse_channels
         WHERE game_id = ? AND channel_key = ?",
    )
    .bind(game)
    .bind(key)
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|(name, scope, max_active, cooldown_secs)| Channel {
        name,
        scope: scope_from_db(&scope),
        max_active,
        cooldown_secs,
    }))
}

/// Whether a channel's limit protects `team` while `hunted` holds The Box.
fn protects(scope: ChannelScope, team: i64, hunted: Option<i64>) -> bool {
    match scope {
        ChannelScope::None => false,
        ChannelScope::All => true,
        ChannelScope::Hunted => hunted == Some(team),
    }
}

/// Curses in effect on `team` in channel `key`, one per card.
async fn active(conn: &mut SqliteConnection, game: i64, team: i64, key: &str) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(DISTINCT coalesce(card_instance_id, -id)) FROM timed_effects
         WHERE game_id = ? AND kind = 'curse' AND status = 'active'
         AND target_team_id = ? AND channel_key = ?",
    )
    .bind(game)
    .bind(team)
    .bind(key)
    .fetch_one(conn)
    .await?)
}

/// Refuse a curse in channel `key` on `team` while the channel is full or
/// cooling down there.
pub(super) async fn require_ready(
    conn: &mut SqliteConnection,
    game: i64,
    key: Option<&str>,
    team: i64,
    hunted: Option<i64>,
) -> Result<()> {
    match closed(conn, game, key, team, hunted).await? {
        Some(block) => Err(ServerFnError::new(block.reason)),
        None => Ok(()),
    }
}

/// Why channel `key` can't take another curse on `team`, if it can't: it's
/// full or cooling down there.
pub(super) async fn closed(
    conn: &mut SqliteConnection,
    game: i64,
    key: Option<&str>,
    team: i64,
    hunted: Option<i64>,
) -> Result<Option<PlayBlock>> {
    let Some(key) = key.filter(|k| !k.is_empty()) else {
        return Ok(None);
    };
    let Some(ch) = channel(conn, game, key).await? else {
        return Ok(None);
    };
    if !protects(ch.scope, team, hunted) {
        return Ok(None);
    }
    // A cooldown that's running ends by itself; a paused one waits.
    let cooling: Option<(Option<i64>,)> = sqlx::query_as(
        "SELECT started_at + remaining_secs FROM timed_effects WHERE game_id = ? AND effect_type = ?
         AND status = 'active' AND target_team_id = ? AND channel_key = ? LIMIT 1",
    )
    .bind(game)
    .bind(CHANNEL_COOLDOWN)
    .bind(team)
    .bind(key)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some((until,)) = cooling {
        return Ok(Some(PlayBlock {
            reason: format!("{} is cooling down on that team", ch.name),
            until,
        }));
    }
    if active(conn, game, team, key).await? >= ch.max_active {
        return Ok(Some(PlayBlock::new(format!("{} is already busy on that team", ch.name))));
    }
    Ok(None)
}

/// Start channel `key`'s cooldown on `team` once its last curse there has
/// ended, if the channel protects the team. The clock waits while paused.
pub(crate) async fn cool_down(tx: &mut Tx<'_>, game: i64, team: i64, key: &str, now: i64) -> Result<bool> {
    let Some(ch) = channel(tx, game, key).await? else {
        return Ok(false);
    };
    let session = games::game_on(&mut **tx, game)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    let live = matches!(session.status, GameStatus::Running | GameStatus::Paused);
    if !live
        || ch.cooldown_secs <= 0
        || !protects(ch.scope, team, session.hunted_team_id)
        || active(tx, game, team, key).await? > 0
    {
        return Ok(false);
    }
    // A newer cooldown replaces an older one.
    sqlx::query(
        "UPDATE timed_effects SET status = 'cancelled', started_at = NULL, ended_at = ?
         WHERE game_id = ? AND effect_type = ? AND status = 'active'
         AND target_team_id = ? AND channel_key = ?",
    )
    .bind(now)
    .bind(game)
    .bind(CHANNEL_COOLDOWN)
    .bind(team)
    .bind(key)
    .execute(&mut **tx)
    .await?;
    let label = format!("{} cooldown", ch.name);
    let mut cooldown = NewEffect::new(
        TimedEffectKind::ChannelCooldown,
        CHANNEL_COOLDOWN,
        &label,
        Clock::Runs(ch.cooldown_secs),
    );
    cooldown.channel = Some(key);
    cooldown.target = Some(team);
    cooldown
        .insert(tx, game, now, session.status == GameStatus::Running)
        .await?;
    Ok(true)
}

/// Every channel's state on `team`, without naming any curse or caster.
pub async fn statuses(
    conn: &mut SqliteConnection,
    game: i64,
    team: i64,
    hunted: Option<i64>,
) -> Result<Vec<ChannelStatus>> {
    let channels: Vec<(String, String, String, String, i64)> = sqlx::query_as(
        "SELECT channel_key, name, color, applies_to, max_active FROM game_curse_channels
         WHERE game_id = ? ORDER BY channel_key",
    )
    .bind(game)
    .fetch_all(&mut *conn)
    .await?;
    // Each active curse or cooldown on the team, soonest end first.
    let effects: Vec<ChannelEffect> = sqlx::query_as(
        "SELECT channel_key, effect_type, coalesce(card_instance_id, -id) AS card,
                remaining_secs, started_at, duration_secs, awaiting_notice
         FROM timed_effects
         WHERE game_id = ? AND status = 'active' AND target_team_id = ?
         AND channel_key IS NOT NULL AND kind IN ('curse', 'channel_cooldown')
         ORDER BY coalesce(started_at + remaining_secs, 1e18)",
    )
    .bind(game)
    .bind(team)
    .fetch_all(&mut *conn)
    .await?;
    Ok(channels
        .into_iter()
        .map(|(key, name, color, scope, max_active)| {
            let mine = || effects.iter().filter(|e| e.channel_key == key);
            let cooldown = mine().find(|e| e.effect_type == CHANNEL_COOLDOWN);
            let curses = || mine().filter(|e| e.effect_type != CHANNEL_COOLDOWN);
            let cards: BTreeSet<i64> = curses().map(|e| e.card).collect();
            let busy = cards.len() as i64 >= max_active;
            let state = match (protects(scope_from_db(&scope), team, hunted), cooldown) {
                (false, _) => ChannelState::Ready,
                (true, Some(cooldown)) => ChannelState::CoolingDown(cooldown.countdown()),
                (true, None) if busy => ChannelState::Busy(curses().next().map(ChannelEffect::countdown)),
                (true, None) => ChannelState::Ready,
            };
            ChannelStatus { key, name, color, state }
        })
        .collect())
}

#[derive(sqlx::FromRow)]
struct ChannelEffect {
    channel_key: String,
    effect_type: String,
    /// The card it belongs to, or its own negated id if it has none.
    card: i64,
    remaining_secs: i64,
    started_at: Option<i64>,
    duration_secs: i64,
    awaiting_notice: bool,
}

impl ChannelEffect {
    fn countdown(&self) -> Countdown {
        Countdown::of_effect(self.duration_secs, self.remaining_secs, self.started_at, self.awaiting_notice)
    }
}
