//! Curse channel limits: how many curses a channel allows on a team at once,
//! and the pause-aware cooldown after its last one ends. Scope (`applies_to`)
//! says which teams the limit protects.
use super::*;
use card_studio::{
    card_table::{Countdown, PlayBlock, Wait, WaitKind},
    schema::ChannelScope,
};
use sqlx::SqliteConnection;

use super::effect::{Clock, NewEffect, CHANNEL_COOLDOWN};
use crate::{models::TimedEffectKind, server::pack_snapshot::scope_from_db};

struct Channel {
    name: String,
    scope: ChannelScope,
    cooldown_secs: i64,
}

async fn channel(conn: &mut SqliteConnection, game: i64, key: &str) -> Result<Option<Channel>> {
    let row: Option<(String, String, i64)> = sqlx::query_as(
        "SELECT name, applies_to, cooldown_secs FROM game_curse_channels
         WHERE game_id = ? AND channel_key = ?",
    )
    .bind(game)
    .bind(key)
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|(name, scope, cooldown_secs)| Channel {
        name,
        scope: scope_from_db(&scope),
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

/// Where a game's curse channels can't take another curse: they're full or
/// cooling down on a team they protect.
pub(super) struct ChannelWaits(BTreeMap<String, OneChannel>);

struct OneChannel {
    name: String,
    teams: BTreeMap<i64, Wait>,
}

impl ChannelWaits {
    pub(super) async fn load(conn: &mut SqliteConnection, game: i64, hunted: Option<i64>, now: i64) -> Result<Self> {
        let channels: Vec<(String, String, String, i64, i64)> = sqlx::query_as(
            "SELECT channel_key, name, applies_to, max_active, cooldown_secs FROM game_curse_channels
             WHERE game_id = ?",
        )
        .bind(game)
        .fetch_all(&mut *conn)
        .await?;
        let effects: Vec<ChannelEffect> = sqlx::query_as(
            "SELECT target_team_id AS team, channel_key, effect_type, coalesce(card_instance_id, -id) AS card,
                    remaining_secs, started_at, duration_secs, awaiting_notice
             FROM timed_effects
             WHERE game_id = ? AND status = 'active' AND target_team_id IS NOT NULL
             AND channel_key IS NOT NULL AND kind IN ('curse', 'channel_cooldown')",
        )
        .bind(game)
        .fetch_all(&mut *conn)
        .await?;
        Ok(Self(
            channels
                .into_iter()
                .map(|(key, name, scope, max_active, cooldown_secs)| {
                    let scope = scope_from_db(&scope);
                    let mut on_team = BTreeMap::<i64, Vec<&ChannelEffect>>::new();
                    for effect in effects.iter().filter(|e| e.channel_key == key && protects(scope, e.team, hunted)) {
                        on_team.entry(effect.team).or_default().push(effect);
                    }
                    let teams = on_team
                        .into_iter()
                        .filter_map(|(team, effects)| Some((team, wait(&effects, max_active, cooldown_secs, now)?)))
                        .collect();
                    (key, OneChannel { name, teams })
                })
                .collect(),
        ))
    }

    /// Why channel `key` can't take another curse on `team`, if it can't.
    pub(super) fn on(&self, key: Option<&str>, team: i64) -> Option<PlayBlock> {
        let channel = self.0.get(key?)?;
        Some(PlayBlock {
            reason: channel.name.clone(),
            wait: Some(*channel.teams.get(&team)?),
        })
    }
}

#[derive(sqlx::FromRow)]
struct ChannelEffect {
    team: i64,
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
    /// Its clock, or `None` while it has none that counts down. A rival isn't
    /// told which: a curse its team hasn't seen yet would give it away.
    fn clock(&self) -> Option<Countdown> {
        Some(Countdown::of_effect(self.duration_secs, self.remaining_secs, self.started_at, self.awaiting_notice))
            .filter(|c| matches!(c, Countdown::Running { .. } | Countdown::Paused { .. }))
    }
}

/// How long a channel with these effects on a team keeps another curse out,
/// or `None` while it has room.
fn wait(effects: &[&ChannelEffect], max_active: i64, cooldown_secs: i64, now: i64) -> Option<Wait> {
    let (cooldowns, effects): (Vec<&ChannelEffect>, Vec<_>) =
        effects.iter().partition(|e| e.effect_type == CHANNEL_COOLDOWN);
    let cooldown = cooldowns.first().map(|cooldown| Wait {
        kind: WaitKind::Cooldown,
        ends: cooldown.clock(),
        then_secs: 0,
    });
    // One whose clock has run out is over, though its row waits to be expired.
    if let Some(cooldown) = cooldown.filter(|c| c.holds(now)) {
        return Some(cooldown);
    }
    let later = |c: &Option<Countdown>| c.and_then(|c| c.remaining(now)).unwrap_or(i64::MAX);
    // A card ends with the last of its effects.
    let mut cards = BTreeMap::<i64, Option<Countdown>>::new();
    for effect in effects {
        let clock = effect.clock();
        let ends = cards.entry(effect.card).or_insert(clock);
        if later(&clock) > later(ends) {
            *ends = clock;
        }
    }
    let mut ends: Vec<_> = cards.into_values().collect();
    ends.sort_by_key(later);
    // The end that takes the channel below its limit.
    let opens = usize::try_from(ends.len() as i64 - max_active).ok()?;
    Some(Wait {
        kind: WaitKind::Busy,
        ends: ends.get(opens).copied().flatten(),
        // The cooldown follows only the last curse there.
        then_secs: if opens + 1 == ends.len() { cooldown_secs } else { 0 },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn effect(card: i64, secs: i64) -> ChannelEffect {
        ChannelEffect {
            team: 1,
            channel_key: "c".into(),
            effect_type: "lethargy".into(),
            card,
            remaining_secs: secs,
            started_at: Some(1_000),
            duration_secs: secs,
            awaiting_notice: false,
        }
    }

    /// The seconds a channel with a 60 s cooldown keeps another curse out.
    fn secs(effects: &[ChannelEffect], max_active: i64) -> Option<Option<i64>> {
        let effects: Vec<_> = effects.iter().collect();
        wait(&effects, max_active, 60, 1_000).map(|w| w.secs(1_000))
    }

    #[test]
    fn a_full_channel_waits_for_the_curse_that_makes_room() {
        // One at a time: the whole card, then the cooldown.
        assert_eq!(secs(&[effect(1, 30)], 1), Some(Some(90)));
        assert_eq!(secs(&[effect(1, 30), effect(1, 100)], 1), Some(Some(160)));
        // Two at a time: the first to end, with no cooldown, as one is left.
        let three = [effect(1, 300), effect(2, 30), effect(3, 100)];
        assert_eq!(secs(&three[..1], 2), None);
        assert_eq!(secs(&three[..2], 2), Some(Some(30)));
        // Over the limit, as after a backfire, one more has to go.
        assert_eq!(secs(&three, 2), Some(Some(100)));

        // A curse with no clock, or none that has started, can't be timed.
        let cleared = ChannelEffect { duration_secs: 0, ..effect(1, 0) };
        let unseen = ChannelEffect { awaiting_notice: true, started_at: None, ..effect(1, 30) };
        for endless in [cleared, unseen] {
            assert_eq!(secs(&[endless], 1), Some(None));
        }
        let cooling = ChannelEffect { effect_type: CHANNEL_COOLDOWN.into(), ..effect(-1, 45) };
        assert_eq!(secs(std::slice::from_ref(&cooling), 2), Some(Some(45)));
        // Its clock ran out this second: the hand has already let the card go.
        let over = ChannelEffect { started_at: Some(955), ..cooling };
        assert_eq!(secs(&[over], 1), None);
    }
}
