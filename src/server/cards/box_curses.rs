//! Curses The Box enforces itself (*Fragile*, *Don't Move*, *Speed Limit*).
//! The Box runs each one on its own clock, even offline, and reports what it
//! catches. The server keeps The Box's list in step with the game: a pause or
//! the game's end takes the curses off it, a resume or a reconnect puts the
//! ones still running back with the time they have left.
use box_proto::{BoxEvent, BoxEventEnvelope, CurseJob};
use card_studio::schema::ActionHook;
use tokio::sync::mpsc::UnboundedReceiver;

use super::*;
use super::{
    effect::{self, BoxCurse},
    end::{run_hook, Hooked},
};

/// What The Box tells the server about its curses.
#[derive(Clone, Debug)]
pub enum BoxReport {
    /// A Box came online, so it needs the curses running now.
    Online { box_id: String },
    /// Something a Box saw, recorded once.
    Event(BoxEventEnvelope),
}

/// Handle Box reports until the server stops. Start once, with the state.
pub async fn serve(state: AppState, mut reports: UnboundedReceiver<BoxReport>) {
    while let Some(report) = reports.recv().await {
        let result = match report {
            BoxReport::Online { box_id } => jobs(&state.pool, unix_now()).await.map(|jobs| {
                state.boxes.sync_curses_to_box(&box_id, &jobs);
            }),
            BoxReport::Event(BoxEventEnvelope {
                occurred_at_unix,
                event: BoxEvent::CurseViolation { curse_id, .. },
                ..
            }) => violation(&state, curse_id, occurred_at_unix).await,
            BoxReport::Event(_) => Ok(()),
        };
        if let Err(e) = result {
            eprintln!("Box curse report failed: {e}");
        }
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
    .bind(effect::BOX_CURSES[0])
    .bind(effect::BOX_CURSES[1])
    .bind(effect::BOX_CURSES[2])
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
    created_at: i64,
    ended_at: Option<i64>,
}

/// The Box caught a team breaking curse `curse` at `at`.
async fn violation(state: &AppState, curse: i64, at: i64) -> Result<()> {
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    let caught = violation_tx(&mut tx, &mut StdRng::from_os_rng(), curse, at, unix_now()).await?;
    tx.commit().await?;
    if let Some((game, changes)) = caught {
        publish_game(state, game, &changes);
    }
    Ok(())
}

/// Count a violation The Box saw at `at` (its own clock) and run the card's
/// `on_violation`, ending the curse if the card says so. A violation is
/// dropped if it came while the game was paused, after the curse ended, or
/// after it already ended the curse: an offline Box keeps enforcing through
/// a pause and reports it all later.
pub(crate) async fn violation_tx(
    tx: &mut Tx<'_>,
    rng: &mut StdRng,
    curse: i64,
    at: i64,
    now: i64,
) -> Result<Option<(i64, Changes)>> {
    let caught: Option<Caught> = sqlx::query_as(
        "SELECT game_id, effect_type, status, params_json, target_team_id, source_team_id,
                card_instance_id, created_at, ended_at
         FROM timed_effects WHERE id = ?",
    )
    .bind(curse)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(caught) = caught.filter(|c| effect::BOX_CURSES.contains(&c.effect_type.as_str())) else {
        return Ok(None);
    };
    let live = match caught.status.as_str() {
        "active" => true,
        "violated" => false,
        _ => caught.ended_at.is_some_and(|ended| at < ended),
    };
    if !live || at < caught.created_at || paused_at(tx, caught.game_id, at).await? {
        return Ok(None);
    }
    let game = caught.game_id;
    let mut rule: BoxCurse = effect::params(&caught.params_json)?;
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
    if let Some(card) = caught.card_instance_id {
        let hooked = Hooked {
            card,
            caster: caught.source_team_id,
            target: caught.target_team_id,
            hook: ActionHook::OnViolation,
            at: at.min(now),
        };
        changes.absorb_ending(run_hook(tx, rng, game, hooked).await?);
    }
    if rule.ends_on_violation && caught.status == "active" {
        let ended = end(tx, rng, game, at.min(now), &[curse], Ending::Violated).await?;
        changes.absorb_ending(ended);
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
