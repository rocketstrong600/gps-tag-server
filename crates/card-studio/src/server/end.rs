//! Ending timed effects: the one path for a clock running out, the game
//! catching a team breaking a card's rule, a team finishing or paying off a
//! card, the Gamemaster ending it, and the game's thing changing hands. Each ending runs the
//! card's hooks and starts its channel's cooldown as the rules say; the
//! `settle_active_card` trigger takes the card out of play once its last
//! effect ends.
use super::*;
use crate::schema::ActionHook;
use flow::model::TimerStatus;
use proof::server::submissions::UPLOAD_GRACE_SECS;
use sqlx::Connection;

use super::{
    actions::Hook,
    channels,
    effect::{self, CHANNEL_COOLDOWN, CHARGE_COOLDOWN},
};
use crate::model::TimedEffectKind;

/// Why an effect ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// Its clock ran out.
    Expired,
    /// The game caught the team breaking it.
    Violated,
    /// The Gamemaster ended it.
    Cancelled,
    /// The team did what it asked in time.
    Fulfilled,
    /// Its last charge was used.
    Spent,
    /// The team paid it off.
    Cleared,
    /// The thing one team holds changed hands. No cooldown follows.
    Handoff,
}

impl Ending {
    fn status(self) -> &'static str {
        match self {
            Self::Expired | Self::Spent => "expired",
            Self::Violated => "violated",
            _ => "cancelled",
        }
    }
}

#[derive(sqlx::FromRow)]
struct Ended {
    id: i64,
    kind: TimedEffectKind,
    effect_type: String,
    channel_key: Option<String>,
    target_team_id: Option<i64>,
    source_team_id: Option<i64>,
    card_instance_id: Option<i64>,
    source_instance_id: Option<i64>,
    ended_at: i64,
}

/// An ending in progress, outside any one team's turn.
struct Ender<'a, 'db> {
    rules: &'a dyn CardRules,
    tx: &'a mut Tx<'db>,
    rng: &'a mut StdRng,
    game: i64,
    changes: Changes,
}

/// End the active effects `ids` in `game` with `ending`, and say what that
/// changed. Effects already over are skipped, so a late ending never
/// overrides an earlier one.
pub async fn end(
    rules: &dyn CardRules,
    tx: &mut Tx<'_>,
    rng: &mut StdRng,
    game: i64,
    now: i64,
    ids: &[i64],
    ending: Ending,
) -> Result<Changes> {
    let reviewing: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM timed_effects e JOIN submissions s ON s.asked_by = 'card' AND s.subject_id = e.card_instance_id
         WHERE e.game_id = ? AND e.status = 'active' AND e.id IN (SELECT value FROM json_each(?))
         AND s.status IN ('needs_review', 'appealed'))",
    )
    .bind(game)
    .bind(serde_json::to_string(ids)?)
    .fetch_one(&mut **tx)
    .await?;
    let mut ender = Ender {
        rules,
        tx,
        rng,
        game,
        changes: Changes::default(),
    };
    for &id in ids {
        // An expiry ends at its deadline, not whenever the sweep ran.
        let ended: Option<Ended> = sqlx::query_as(
            "UPDATE timed_effects
             SET remaining_secs = CASE
                     WHEN ? = 'expired' THEN 0
                     WHEN started_at IS NOT NULL THEN max(0, remaining_secs - max(0, ? - started_at))
                     ELSE remaining_secs END,
                 ended_at = CASE WHEN ? = 'expired' AND started_at IS NOT NULL
                     THEN min(?, started_at + remaining_secs) ELSE ? END,
                 started_at = NULL, awaiting_notice = 0, status = ?
             WHERE id = ? AND game_id = ? AND status = 'active'
             RETURNING id, kind, effect_type, channel_key, target_team_id, source_team_id,
                       card_instance_id, source_instance_id, ended_at",
        )
        .bind(ending.status())
        .bind(now)
        .bind(ending.status())
        .bind(now)
        .bind(now)
        .bind(ending.status())
        .bind(id)
        .bind(game)
        .fetch_optional(&mut **ender.tx)
        .await?;
        let Some(ended) = ended else { continue };
        ender.changes.effects = true;
        // Its card goes back to the pile, if it came from one. An effect the
        // Gamemaster made up has no card.
        ender.changes.stock |= matches!(ended.kind, TimedEffectKind::Hostile | TimedEffectKind::Helpful)
            && sqlx::query_scalar::<_, bool>(
                "SELECT NOT g.unlimited FROM game_card_instances i JOIN game_card_copies c ON c.id = i.copy_id
                 JOIN game_cards g ON g.id = c.game_card_id WHERE i.id = ?",
            )
            .bind(ended.source_instance_id.or(ended.card_instance_id))
            .fetch_optional(&mut **ender.tx)
            .await?
            .unwrap_or(false);
        ender.changes.teams.extend(ended.target_team_id);
        after(&mut ender, &ended, ending).await?;
    }
    // A card that leaves play takes its proof out of the Gamemasters' queue.
    ender.changes.queue |= ender.changes.effects && reviewing;
    Ok(ender.changes)
}

/// End effect `id` in `game` by the Gamemaster's hand, as `status`, and say what
/// that changed: `None` if it isn't going. For [`Rules::end_timer`](flow::server::Rules::end_timer).
pub async fn end_by_hand(
    rules: &dyn CardRules,
    tx: &mut Tx<'_>,
    game: i64,
    id: i64,
    status: TimerStatus,
    now: i64,
) -> Result<Option<Changes>> {
    let ending = match status {
        TimerStatus::Violated => Ending::Violated,
        TimerStatus::Expired => Ending::Expired,
        TimerStatus::Active | TimerStatus::Cancelled => Ending::Cancelled,
    };
    let changes = end(rules, tx, &mut StdRng::from_os_rng(), game, now, &[id], ending).await?;
    Ok(changes.effects.then_some(changes))
}

/// SQL for a running `timed_effects` row that may run out: not a deadline
/// whose proof was sent in time and is still being decided. That one waits
/// for the decision. A rejection lets it run out, as late as it is; an
/// approval fulfils it.
macro_rules! may_run_out {
    () => {
        "status = 'active' AND started_at IS NOT NULL
         AND NOT (effect_type IN ('deadline', 'assign_challenge') AND EXISTS (
             SELECT 1 FROM submissions s WHERE s.asked_by = 'card' AND s.subject_id = timed_effects.card_instance_id
             AND s.status IN ('pending', 'needs_review', 'appealed')
             AND s.created_at <= timed_effects.started_at + timed_effects.remaining_secs))"
    };
}

/// SQL for when a running `timed_effects` row runs out. A deadline runs out
/// later while proof sent in time is still arriving, for up to
/// [`UPLOAD_GRACE_SECS`], or can still be appealed.
macro_rules! due_at {
    () => {
        "max(started_at + remaining_secs, CASE WHEN effect_type IN ('deadline', 'assign_challenge') THEN max(
             coalesce((SELECT max(t.sending_at) + 600 FROM capture_tokens t
                 WHERE t.asked_by = 'card' AND t.subject_id = timed_effects.card_instance_id
                 AND t.sending > 0 AND t.used_at IS NULL), 0),
             coalesce((SELECT max(s.appeal_until) FROM submissions s
                 WHERE s.asked_by = 'card' AND s.subject_id = timed_effects.card_instance_id AND s.status = 'rejected'
                 AND s.created_at <= timed_effects.started_at + timed_effects.remaining_secs), 0)) ELSE 0 END)"
    };
}
// The SQL above spells it out.
const _: () = assert!(UPLOAD_GRACE_SECS == 600);

/// End every running effect in `game` whose clock ran out by `now`, with its
/// hooks. A channel cooldown dates from the card's own deadline, so it may
/// be due already: keep going until nothing is.
///
/// Each effect ends in its own savepoint. One whose ending fails is called off
/// without its hooks, so it can't keep the game's other clocks from running
/// out, or stop the game from being paused.
pub async fn expire_due(
    rules: &dyn CardRules,
    tx: &mut Tx<'_>,
    rng: &mut StdRng,
    game: i64,
    now: i64,
) -> Result<Changes> {
    let mut changes = Changes::default();
    for _ in 0..8 {
        let due: Vec<i64> = sqlx::query_scalar(concat!(
            "SELECT id FROM timed_effects WHERE game_id = ? AND ",
            due_at!(),
            " <= ? AND ",
            may_run_out!(),
            " ORDER BY ",
            due_at!(),
            ", id"
        ))
        .bind(game)
        .bind(now)
        .fetch_all(&mut **tx)
        .await?;
        if due.is_empty() {
            break;
        }
        for id in due {
            let mut attempt = tx.begin().await?;
            match end(rules, &mut attempt, rng, game, now, &[id], Ending::Expired).await {
                Ok(ended) => {
                    attempt.commit().await?;
                    changes.absorb(None, ended);
                }
                Err(e) => {
                    attempt.rollback().await?;
                    eprintln!("Effect {id} in game {game} couldn't run out, so it was called off: {e}");
                    call_off(tx, id, now).await?;
                    changes.effects = true;
                }
            }
        }
    }
    Ok(changes)
}

/// End an effect without its hooks, as cancelled.
async fn call_off(tx: &mut Tx<'_>, id: i64, now: i64) -> Result<()> {
    sqlx::query(
        "UPDATE timed_effects SET status = 'cancelled', started_at = NULL, awaiting_notice = 0, ended_at = ?
         WHERE id = ? AND status = 'active'",
    )
    .bind(now)
    .bind(id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Games with a running effect whose clock ran out by `now`.
pub async fn games_due(pool: &SqlitePool, now: i64) -> Result<Vec<i64>> {
    Ok(sqlx::query_scalar(concat!(
        "SELECT DISTINCT game_id FROM timed_effects WHERE ",
        due_at!(),
        " <= ? AND ",
        may_run_out!()
    ))
    .bind(now)
    .fetch_all(pool)
    .await?)
}

/// When the next running effect runs out, if any does.
pub async fn next_due(pool: &SqlitePool) -> Result<Option<i64>> {
    Ok(sqlx::query_scalar(concat!(
        "SELECT MIN(",
        due_at!(),
        ") FROM timed_effects WHERE ",
        may_run_out!()
    ))
    .fetch_one(pool)
    .await?)
}

impl Turn<'_, '_> {
    /// End effects as part of this turn.
    pub async fn end(&mut self, ids: &[i64], ending: Ending) -> Result<()> {
        let changes = end(self.rules, self.tx, self.rng, self.game, self.now, ids, ending).await?;
        self.changes.absorb(None, changes);
        Ok(())
    }
}

async fn after(turn: &mut Ender<'_, '_>, ended: &Ended, ending: Ending) -> Result<()> {
    if ended.effect_type == CHANNEL_COOLDOWN || ended.effect_type == CHARGE_COOLDOWN {
        return Ok(());
    }
    // The card's own waits go with it, so the card leaves play.
    if let Some(instance) = ended.card_instance_id {
        sqlx::query(
            "UPDATE timed_effects SET status = 'cancelled', started_at = NULL, ended_at = ?
             WHERE card_instance_id = ? AND effect_type = ? AND status = 'active'",
        )
        .bind(ended.ended_at)
        .bind(instance)
        .bind(CHARGE_COOLDOWN)
        .execute(&mut **turn.tx)
        .await?;
    }
    turn.changes.ran.push(Ran::Ended { id: ended.id, effect_type: ended.effect_type.clone() });
    let missed = ending == Ending::Expired
        && [effect::DEADLINE, effect::ASSIGNED].contains(&ended.effect_type.as_str());
    if missed {
        on_expire(turn, ended).await?;
    }
    // Broken, by the game's report or the Gamemaster's say: the card's
    // penalty runs once, here.
    if ending == Ending::Violated {
        hook(turn, ended, ActionHook::OnViolation).await?;
    }
    if ended.kind == TimedEffectKind::Hostile && ending != Ending::Handoff {
        if let (Some(key), Some(team)) = (ended.channel_key.as_deref(), ended.target_team_id) {
            channels::cool_down(turn.rules, turn.tx, turn.game, team, key, ended.ended_at).await?;
        }
    }
    Ok(())
}

/// A target missed its deadline: run the played card's `on_expire` for it.
async fn on_expire(turn: &mut Ender<'_, '_>, ended: &Ended) -> Result<()> {
    hook(turn, ended, ActionHook::OnExpire).await
}

/// Run the played card's `hook` for the effect that ended.
async fn hook(turn: &mut Ender<'_, '_>, ended: &Ended, hook: ActionHook) -> Result<()> {
    let Some(card) = ended.source_instance_id.or(ended.card_instance_id) else {
        return Ok(());
    };
    let changes = run_hook(
        turn.rules,
        turn.tx,
        turn.rng,
        turn.game,
        Hooked {
            card,
            caster: ended.source_team_id,
            target: ended.target_team_id,
            hook,
            at: ended.ended_at,
        },
    )
    .await?;
    turn.changes.absorb_ending(changes);
    Ok(())
}

/// A hook a card's effect runs outside the turn that played it.
pub struct Hooked {
    /// The played card whose actions run.
    pub card: i64,
    pub caster: Option<i64>,
    pub target: Option<i64>,
    pub hook: ActionHook,
    pub at: i64,
}

/// Run `hooked`'s actions as the team that played the card, or as its
/// target when nobody did (a backfire). Only a caster is `self`: a backfire
/// rewards nobody.
pub async fn run_hook(
    rules: &dyn CardRules,
    tx: &mut Tx<'_>,
    rng: &mut StdRng,
    game: i64,
    hooked: Hooked,
) -> Result<Changes> {
    let (json, vars): (String, String) = sqlx::query_as(
        "SELECT d.definition_json, i.vars_json FROM game_card_instances i
         JOIN game_card_copies c ON c.id = i.copy_id JOIN game_cards d ON d.id = c.game_card_id
         WHERE i.id = ?",
    )
    .bind(hooked.card)
    .fetch_one(&mut **tx)
    .await?;
    let card: CardDef = serde_json::from_str(&json)?;
    let actions = match hooked.hook {
        ActionHook::OnExpire => &card.on_expire,
        ActionHook::OnViolation => &card.on_violation,
        _ => return Err(ServerFnError::new("Only expiry and violation hooks run outside a turn")),
    };
    let Some(context) = hooked.caster.or(hooked.target).filter(|_| !actions.is_empty()) else {
        return Ok(Changes::default());
    };
    let vars = serde_json::from_str(&vars)?;
    let hook = Hook {
        hook: hooked.hook,
        target_kind: card.target(),
        player: hooked.caster,
        target: hooked.target,
        source: &card.kind.card_type().id,
        source_id: hooked.card,
        notice: None,
        title: &card.title,
        vars: &vars,
    };
    let mut as_player = Turn::new(rules, tx, rng, game, context, hooked.at);
    as_player.run_actions(&hook, actions).await?;
    let mut changes = Changes::default();
    changes.absorb(Some(context), as_player.finish().await?);
    Ok(changes)
}
