//! Curses The Box enforces itself (*Fragile*, *Don't Move*, *Speed Limit*).
//! The Box runs each one on its own clock, even offline, and reports what it
//! catches. The server keeps The Box's list in step with the game: a pause or
//! the game's end takes the curses off it, a resume or a reconnect puts the
//! ones still running back with the time they have left.
//!
//! One worker does all of it, in order, reading the game as it is when each
//! job runs, so a reconnect's list can't land after a pause emptied it.
use box_proto::{BoxCurseKind, BoxEvent, CurseJob};
use card_studio::schema::ActionHook;
use flow::duration::format_duration;
use rand::{rngs::StdRng, SeedableRng};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tokio::sync::mpsc::UnboundedReceiver;

use super::Result;
use crate::{
    models::TimedEffectKind,
    server::{
        cards::{
            bump,
            effect::{self, Clock},
            end, run_hook, CardRules, Changes, Ending, Hooked, Playing, Ran, Turn, Tx,
        },
        state::AppState,
        unix_now,
    },
};

/// Run on The Box itself.
const BOX_CURSES: [&str; 3] = ["box_fragile", "box_dont_move", "box_speed_limit"];

/// What to tell The Box once the change commits. The Box curse worker
/// sends them in order, with the curses as they are when it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxOp {
    /// Box curse effect `id` began.
    Start(i64),
    /// Box curse effect `id` ended.
    Cancel(i64),
    /// Replace every Box's curses with the active game's running ones: a
    /// game paused, resumed or ended.
    Resync,
}

/// How long The Box watches for a curse, as the card's effect says.
#[derive(Debug, Deserialize)]
pub(super) struct Watch {
    pub warmup_secs: u32,
    pub duration_secs: u32,
    pub ends_on_violation: bool,
}

/// A curse The Box enforces.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct BoxCurse {
    pub rule: BoxCurseKind,
    pub warmup_secs: u32,
    pub ends_on_violation: bool,
    #[serde(default)]
    pub violations: u32,
}

impl BoxCurse {
    /// The job for The Box, ending `remaining_secs` after `now`. A curse with
    /// less time left than its warm-up still warms up first.
    pub fn job(&self, curse_id: i64, remaining_secs: i64, now: i64) -> CurseJob {
        let remaining = remaining_secs.max(1);
        CurseJob {
            curse_id,
            kind: self.rule.clone(),
            warmup_secs: self.warmup_secs.min(remaining as u32),
            duration_secs: (remaining as u32).saturating_sub(self.warmup_secs).max(1),
            expires_at_unix: now + remaining,
        }
    }
}

/// Put a curse on The Box for the card in `play`.
pub(super) async fn start(
    turn: &mut Turn<'_, '_>,
    play: &mut Playing<'_>,
    effect_type: &str,
    rule: BoxCurseKind,
    watch: Watch,
) -> Result<()> {
    let Watch { warmup_secs, duration_secs, ends_on_violation } = watch;
    let (team, instance) = play.seat()?;
    let total = i64::from(warmup_secs) + i64::from(duration_secs);
    let curse = BoxCurse { rule, warmup_secs, ends_on_violation, violations: 0 };
    let mut e = play.effect(TimedEffectKind::Hostile, effect_type, Clock::Runs(total));
    e.target = Some(team);
    e.instance = Some(instance);
    e.params = serde_json::to_value(&curse)?;
    turn.start(e).await?;
    play.messages.push(format!(
        "{} is on The Box: {} to settle, then {}.",
        play.card.title,
        format_duration(i64::from(warmup_secs)),
        format_duration(i64::from(duration_secs))
    ));
    Ok(())
}

/// What The Box has to hear about `changes`. It ends a curse when its own
/// clock runs out, but the Gamemaster can end one early, so always tell it.
pub(crate) fn box_ops(changes: &Changes) -> Vec<BoxOp> {
    let on_the_box = |effect_type: &String| BOX_CURSES.contains(&effect_type.as_str());
    let op = |ran: &Ran| match ran {
        Ran::Began { id, effect_type } => on_the_box(effect_type).then_some(BoxOp::Start(*id)),
        Ran::Ended { id, effect_type } => on_the_box(effect_type).then_some(BoxOp::Cancel(*id)),
    };
    changes.ran.iter().filter_map(op).collect()
}

/// Work for the Box curse worker.
#[derive(Clone, Debug)]
pub enum BoxReport {
    /// A Box came online, so it needs the curses running now.
    Online { box_id: String },
    /// A Box event was stored: apply any not yet applied.
    Events,
    /// The game's Box curses changed in a commit.
    Curses(Vec<BoxOp>),
}

/// Handle Box reports until the server stops. Start once, with the state.
/// Events stored before a restart but never applied are applied first.
pub async fn serve(state: AppState, mut reports: UnboundedReceiver<BoxReport>) {
    apply_events(&state).await;
    while let Some(report) = reports.recv().await {
        let result = match report {
            BoxReport::Online { box_id } => jobs(&state.flow.pool, unix_now()).await.map(|jobs| {
                state.boxes.sync_curses_to_box(&box_id, &jobs);
            }),
            BoxReport::Events => {
                apply_events(&state).await;
                Ok(())
            }
            BoxReport::Curses(ops) => tell_boxes(&state, &ops).await,
        };
        if let Err(e) = result {
            eprintln!("Box curse report failed: {e}");
        }
    }
}

/// Send `ops` to every online Box, with the curses as they are now: a curse
/// ended or paused since its op was made isn't started.
async fn tell_boxes(state: &AppState, ops: &[BoxOp]) -> Result<()> {
    let mut running = None;
    for op in ops {
        if running.is_none() && !matches!(op, BoxOp::Cancel(_)) {
            running = Some(jobs(&state.flow.pool, unix_now()).await?);
        }
        let jobs = running.as_deref().unwrap_or_default();
        match op {
            BoxOp::Start(id) => {
                if let Some(job) = jobs.iter().find(|j| j.curse_id == *id) {
                    state.boxes.start_curse_all(job);
                }
            }
            BoxOp::Cancel(id) => state.boxes.cancel_curse_all(*id),
            BoxOp::Resync => state.boxes.sync_curses_all(jobs),
        }
    }
    Ok(())
}

/// Apply every stored Box event not yet applied, oldest first. Each one is
/// marked in the same commit as its penalty, so it counts exactly once. One
/// that fails stays for the next pass without holding up the rest.
async fn apply_events(state: &AppState) {
    let mut after = 0;
    loop {
        let next: Option<(i64, String, i64)> = match sqlx::query_as(
            "SELECT id, event_json, occurred_at_unix FROM box_events
             WHERE applied_at IS NULL AND id > ? ORDER BY id LIMIT 1",
        )
        .bind(after)
        .fetch_optional(&state.flow.pool)
        .await
        {
            Ok(next) => next,
            Err(e) => {
                eprintln!("Box events couldn't be read: {e}");
                return;
            }
        };
        let Some((id, json, at)) = next else { return };
        after = id;
        if let Err(e) = apply_event(state, id, &json, at).await {
            eprintln!("Box event {id} not applied yet: {e}");
        }
    }
}

async fn apply_event(state: &AppState, id: i64, json: &str, at: i64) -> Result<()> {
    let mut tx = state.flow.pool.begin_with("BEGIN IMMEDIATE").await?;
    let caught = apply_event_tx(&*state.cards.rules, &mut tx, &mut StdRng::from_os_rng(), id, json, at, unix_now()).await?;
    tx.commit().await?;
    if let Some((game, changes)) = caught {
        state.cards.publish(game, &changes);
    }
    Ok(())
}

/// Mark stored event `id` applied and act on it, unless it already was.
pub(crate) async fn apply_event_tx(
    rules: &dyn CardRules,
    tx: &mut Tx<'_>,
    rng: &mut StdRng,
    id: i64,
    json: &str,
    at: i64,
    now: i64,
) -> Result<Option<(i64, Changes)>> {
    let claimed = sqlx::query("UPDATE box_events SET applied_at = ? WHERE id = ? AND applied_at IS NULL")
        .bind(now)
        .bind(id)
        .execute(&mut **tx)
        .await?
        .rows_affected();
    if claimed == 0 {
        return Ok(None);
    }
    // An event this server can't read has nothing for it to do.
    match serde_json::from_str::<BoxEvent>(json) {
        Ok(BoxEvent::CurseViolation { curse_id, .. }) => violation_tx(rules, tx, rng, curse_id, at, now).await,
        _ => Ok(None),
    }
}

/// The Box curses running in the active game, as The Box should hold them
/// at `now`. Empty while the game is paused or over.
pub(crate) async fn jobs(pool: &SqlitePool, now: i64) -> Result<Vec<CurseJob>> {
    let mut conn = pool.acquire().await?;
    jobs_for(&mut conn, None, now).await
}

/// [`jobs`] for `game` if it's the active game, or for whichever game is.
pub(crate) async fn jobs_for(conn: &mut sqlx::SqliteConnection, game: Option<i64>, now: i64) -> Result<Vec<CurseJob>> {
    let rows: Vec<(i64, String, i64, i64)> = sqlx::query_as(
        "SELECT e.id, e.params_json, e.remaining_secs, e.started_at FROM timed_effects e
         JOIN game_sessions g ON g.id = e.game_id
         WHERE g.is_active = 1 AND g.status = 'running' AND (? IS NULL OR g.id = ?)
         AND e.status = 'active' AND e.started_at IS NOT NULL
         AND e.effect_type IN (?, ?, ?)
         ORDER BY e.id",
    )
    .bind(game)
    .bind(game)
    .bind(BOX_CURSES[0])
    .bind(BOX_CURSES[1])
    .bind(BOX_CURSES[2])
    .fetch_all(conn)
    .await?;
    // One unreadable curse mustn't keep the rest off The Box, or stop a resume.
    Ok(rows
        .into_iter()
        .filter(|&(_, _, remaining, started)| started + remaining > now)
        .filter_map(|(id, json, remaining, started)| match effect::params::<BoxCurse>(&json) {
            Ok(curse) => Some(curse.job(id, started + remaining - now, now)),
            Err(e) => {
                eprintln!("Box curse {id} left off The Box: {e}");
                None
            }
        })
        .collect())
}

#[derive(sqlx::FromRow)]
struct Caught {
    game_id: i64,
    effect_type: String,
    status: String,
    params_json: String,
    target_team_id: Option<i64>,
    source_team_id: Option<i64>,
    card_instance_id: Option<i64>,
    remaining_secs: i64,
    started_at: Option<i64>,
    created_at: i64,
    ended_at: Option<i64>,
}

impl Caught {
    /// Whether the curse was on at `at`, by its own clock rather than by
    /// whether the sweep has ended it yet.
    fn on_at(&self, at: i64) -> bool {
        at >= self.created_at
            && match self.status.as_str() {
                "active" => self.started_at.is_none_or(|started| at < started + self.remaining_secs),
                "violated" => false,
                _ => self.ended_at.is_some_and(|ended| at < ended),
            }
    }
}

/// Count a violation The Box saw at `at` (its own clock) and run the card's
/// `on_violation`, ending the curse if the card says so. A violation is
/// dropped if it came while the game was paused, after the curse ended, or
/// after one already ended the curse: an offline Box keeps enforcing through
/// a pause and reports it all later, and a curse that ends on a violation
/// counts only the first, even when the report comes after it ran out.
pub(crate) async fn violation_tx(
    rules: &dyn CardRules,
    tx: &mut Tx<'_>,
    rng: &mut StdRng,
    curse: i64,
    at: i64,
    now: i64,
) -> Result<Option<(i64, Changes)>> {
    let caught: Option<Caught> = sqlx::query_as(
        "SELECT game_id, effect_type, status, params_json, target_team_id, source_team_id,
                card_instance_id, remaining_secs, started_at, created_at, ended_at
         FROM timed_effects WHERE id = ?",
    )
    .bind(curse)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(caught) = caught.filter(|c| BOX_CURSES.contains(&c.effect_type.as_str())) else {
        return Ok(None);
    };
    if !caught.on_at(at) || paused_at(tx, caught.game_id, at).await? {
        return Ok(None);
    }
    let game = caught.game_id;
    let mut rule: BoxCurse = effect::params(&caught.params_json)?;
    if rule.ends_on_violation && rule.violations > 0 {
        return Ok(None);
    }
    rule.violations += 1;
    sqlx::query("UPDATE timed_effects SET params_json = ? WHERE id = ?")
        .bind(serde_json::to_string(&rule)?)
        .bind(curse)
        .execute(&mut **tx)
        .await?;

    let mut changes = Changes {
        effects: true,
        ..Changes::default()
    };
    changes.teams.extend(caught.target_team_id);
    if rule.ends_on_violation && caught.status == "active" {
        // Ending it runs its on_violation. The channel's cooldown counts
        // from the violation in game time, so a pause between it and the
        // report doesn't use the cooldown up.
        let at = at.min(now);
        let paused = paused_secs(tx, game, at, now).await?;
        let ended = end(rules, tx, rng, game, at + paused, &[curse], Ending::Violated).await?;
        changes.absorb_ending(ended);
    } else if let Some(card) = caught.card_instance_id {
        let hooked = Hooked {
            card,
            caster: caught.source_team_id,
            target: caught.target_team_id,
            hook: ActionHook::OnViolation,
            at: at.min(now),
        };
        changes.absorb_ending(run_hook(rules, tx, rng, game, hooked).await?);
    }
    bump(tx, game).await?;
    Ok(Some((game, changes)))
}

/// Whether `game` was paused at `at`: a hold ended by a pause, with nothing
/// started again by then.
async fn paused_at(tx: &mut Tx<'_>, game: i64, at: i64) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM box_holds h WHERE h.game_id = ? AND h.end_reason = 'paused'
         AND h.ended_at <= ? AND NOT EXISTS(SELECT 1 FROM box_holds n
             WHERE n.game_id = h.game_id AND n.id > h.id AND n.started_at <= ?))",
    )
    .bind(game)
    .bind(at)
    .bind(at)
    .fetch_one(&mut **tx)
    .await?)
}

/// How long `game` was paused between `from` and `to`: from each hold a
/// pause ended until the next hold began, as [`paused_at`] counts it.
async fn paused_secs(tx: &mut Tx<'_>, game: i64, from: i64, to: i64) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "SELECT coalesce(sum(max(0, min(coalesce((SELECT min(n.started_at) FROM box_holds n
             WHERE n.game_id = h.game_id AND n.id > h.id), ?3), ?3) - max(h.ended_at, ?2))), 0)
         FROM box_holds h WHERE h.game_id = ?1 AND h.end_reason = 'paused'",
    )
    .bind(game)
    .bind(from)
    .bind(to)
    .fetch_one(&mut **tx)
    .await?)
}
