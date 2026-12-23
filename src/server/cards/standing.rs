//! Standing cards: a card every team holds all game and plays by sending its
//! proof (`CardDef::proof_to_play`), such as *Photo Tag*. The card says what
//! else holds a play back: its channel, tag immunity
//! (`targeting.not_during_tag_immunity`) and how soon the proof must be
//! approved (`verify.lands_within_secs`).
use super::*;
use sqlx::SqliteConnection;

use super::waits::Waits;

/// Refuse a new attempt at a standing card's proof while the card couldn't
/// be played: a proof that couldn't land isn't worth judging.
pub(crate) async fn require_playable(conn: &mut SqliteConnection, game: i64, team: i64, instance: i64, now: i64) -> Result<()> {
    let held = Held::load(&mut *conn, game, team, instance).await?;
    if !held.card.standing {
        return Ok(());
    }
    let session = games::game_on(&mut *conn, game)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    match Waits::load(conn, &session, team, now).await?.blocked(&held.card) {
        Some(block) => Err(ServerFnError::new(block.message(now))),
        None => Ok(()),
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
