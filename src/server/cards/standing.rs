//! Standing cards: a card every team holds all game and plays by sending its
//! proof (`CardDef::proof_to_play`), such as *Photo Tag*. The card says what
//! else holds a play back: its channel, tag immunity
//! (`targeting.not_during_tag_immunity`) and how soon the proof must be
//! approved (`verify.lands_within_secs`).
use super::*;
use card_studio::card_table::PlayBlock;
use sqlx::SqliteConnection;

use super::channels;
use crate::server::ledger::remaining_immunity_secs;
use crate::models::GameSession;

/// Why `team` can't play standing card `card` right now, if it can't. The
/// camera won't open, and a proof won't start sending, while this says no.
/// An approval asks again, as the game moves on while a proof is judged.
pub(crate) async fn blocked(
    conn: &mut SqliteConnection,
    game: i64,
    team: i64,
    card: &CardDef,
    now: i64,
) -> Result<Option<PlayBlock>> {
    if !card.standing {
        return Ok(None);
    }
    let session = games::game_on(&mut *conn, game)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    // A standing card always lands on the Hunted.
    let Some(hunted) = session.hunted_team_id else {
        return Ok(Some(PlayBlock::new("Nobody holds The Box right now")));
    };
    if hunted == team {
        return Ok(Some(PlayBlock::new("Your team holds The Box")));
    }
    if card.waits_out_tag_immunity() {
        if let Some(block) = tag_immunity(conn, &session, now).await? {
            return Ok(Some(block));
        }
    }
    channels::closed(conn, game, card.channel.as_deref(), hunted, Some(hunted)).await
}

/// The Hunted's tag immunity, while it runs. It counts down only while the
/// game runs, so a paused one has no end yet.
pub(super) async fn tag_immunity(conn: &mut SqliteConnection, session: &GameSession, now: i64) -> Result<Option<PlayBlock>> {
    let immune = remaining_immunity_secs(&mut *conn, session.id, session.tag_immunity_secs, now).await?;
    if immune <= 0 {
        return Ok(None);
    }
    let running = session.status == GameStatus::Running;
    Ok(Some(PlayBlock {
        reason: "Tag immunity".into(),
        until: running.then_some(now + immune),
    }))
}

/// Refuse a new attempt at a standing card's proof while the card couldn't
/// be played: a proof that couldn't land isn't worth judging.
pub(crate) async fn require_playable(conn: &mut SqliteConnection, game: i64, team: i64, instance: i64, now: i64) -> Result<()> {
    let held = Held::load(&mut *conn, game, team, instance).await?;
    match blocked(conn, game, team, &held.card, now).await? {
        Some(block) if block.holds(now) => Err(ServerFnError::new(block.message(now))),
        _ => Ok(()),
    }
}

/// Why an approved proof of standing card `card`, sent at `sent`, no longer
/// lands on `hunted`, if it doesn't: The Box has changed hands since the
/// proof, or the approval came later than the card allows.
pub(super) async fn too_late(
    conn: &mut SqliteConnection,
    game: i64,
    card: &CardDef,
    hunted: i64,
    sent: i64,
    now: i64,
) -> Result<Option<String>> {
    // The current hold, ignoring the restarts a pause makes.
    let hold: Option<(i64, i64)> = sqlx::query_as(
        "SELECT team_id, started_at FROM box_holds
         WHERE game_id = ? AND start_reason != 'resume' ORDER BY id DESC LIMIT 1",
    )
    .bind(game)
    .fetch_optional(&mut *conn)
    .await?;
    if !hold.is_some_and(|(team, started)| team == hunted && started <= sent) {
        return Ok(Some("The Box changed hands after the proof was sent".into()));
    }
    let Some(window) = card.verify.as_ref().and_then(|v| v.lands_within_secs) else {
        return Ok(None);
    };
    // Game time since the proof: holds stop while the game is paused.
    let running: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(max(0, min(coalesce(ended_at, ?), ?) - max(started_at, ?))), 0)
         FROM box_holds WHERE game_id = ?",
    )
    .bind(now)
    .bind(now)
    .bind(sent)
    .bind(game)
    .fetch_one(&mut *conn)
    .await?;
    if running > i64::from(window) {
        return Ok(Some(format!(
            "It was approved more than {} after the proof was sent",
            format_window(window)
        )));
    }
    Ok(None)
}

/// "2 minutes", "90 seconds", "1 minute".
fn format_window(secs: u32) -> String {
    match secs {
        60 => "1 minute".into(),
        s if s % 60 == 0 => format!("{} minutes", s / 60),
        1 => "1 second".into(),
        s => format!("{s} seconds"),
    }
}
