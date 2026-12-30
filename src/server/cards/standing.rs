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
pub(crate) async fn require_playable(
    rules: &dyn CardRules,
    conn: &mut SqliteConnection,
    game: i64,
    team: i64,
    instance: i64,
    now: i64,
) -> Result<()> {
    let held = Held::load(&mut *conn, game, team, instance).await?;
    if !held.card.standing {
        return Ok(());
    }
    let session = Session::load(rules, conn, game).await?;
    match Waits::load(conn, &session, team, now).await?.blocked(&held.card) {
        Some(block) => Err(ServerFnError::new(block.message(now))),
        None => Ok(()),
    }
}

/// Why an approved proof of standing card `card`, sent at `sent`, no longer
/// lands on `holder`, if it doesn't: another team has taken what it holds since
/// the proof, or the approval came later than the card allows.
pub(super) async fn too_late(
    rules: &dyn CardRules,
    conn: &mut SqliteConnection,
    game: i64,
    card: &CardDef,
    holder: i64,
    sent: i64,
    now: i64,
) -> Result<Option<String>> {
    let taken = rules.last_taken(conn, game).await?;
    if !taken.is_some_and(|(team, at)| team == holder && at <= sent) {
        return Ok(Some(format!("{} changed hands after the proof was sent", held_thing())));
    }
    let Some(window) = card.verify.as_ref().and_then(|v| v.lands_within_secs) else {
        return Ok(None);
    };
    if rules.secs_played(conn, game, sent, now).await? > i64::from(window) {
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
