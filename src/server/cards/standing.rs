//! Standing cards: a card every team holds all game and plays by sending its
//! proof (`CardDef::proof_to_play`). Photo tag is the one there is: a Hunter
//! photographs the Hunted with The Box, and once the photo is approved the
//! card's effects land on them.
use super::*;
use card_studio::{card_table::PlayBlock, schema::StandingRule};
use sqlx::SqliteConnection;

use super::channels;
use crate::api::ledger::remaining_immunity_secs;

/// How long after a photo tag's photo, in game time, its approval can still
/// land the tag. Later than that, The Box may well be somewhere else.
pub(crate) const PHOTO_TAG_WINDOW_SECS: i64 = 120;

/// Why `team` can't play standing card `card` right now, if it can't. The
/// camera won't open, and a photo won't start sending, while this says no.
/// An approval asks again, as the game moves on while a photo is judged.
pub(crate) async fn blocked(
    conn: &mut SqliteConnection,
    game: i64,
    team: i64,
    card: &CardDef,
    now: i64,
) -> Result<Option<PlayBlock>> {
    match card.standing {
        Some(StandingRule::PhotoTag) => photo_tag_blocked(conn, game, team, card, now).await,
        None => Ok(None),
    }
}

async fn photo_tag_blocked(
    conn: &mut SqliteConnection,
    game: i64,
    team: i64,
    card: &CardDef,
    now: i64,
) -> Result<Option<PlayBlock>> {
    let session = games::game_on(&mut *conn, game)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    let Some(hunted) = session.hunted_team_id else {
        return Ok(Some(PlayBlock::new("Nobody holds The Box right now")));
    };
    if hunted == team {
        return Ok(Some(PlayBlock::new("Your team holds The Box")));
    }
    let immune = remaining_immunity_secs(&mut *conn, game, session.tag_immunity_secs, now).await?;
    if immune > 0 {
        // Immunity runs down only while the game runs.
        let running = session.status == GameStatus::Running;
        return Ok(Some(PlayBlock {
            reason: "Tag immunity".into(),
            until: running.then_some(now + immune),
        }));
    }
    channels::closed(conn, game, card.channel.as_deref(), hunted, Some(hunted)).await
}

/// Refuse a new attempt at a standing card's proof while the card couldn't
/// be played: a photo that couldn't tag isn't worth judging.
pub(crate) async fn require_playable(conn: &mut SqliteConnection, game: i64, team: i64, instance: i64, now: i64) -> Result<()> {
    let held = Held::load(&mut *conn, game, team, instance).await?;
    match blocked(conn, game, team, &held.card, now).await? {
        Some(block) if block.holds(now) => Err(ServerFnError::new(block.message(now))),
        _ => Ok(()),
    }
}

/// Why an approved photo tag no longer lands, if it doesn't: The Box has
/// changed hands since the photo, or the approval came too long after it.
pub(super) async fn photo_tag_late(
    conn: &mut SqliteConnection,
    game: i64,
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
        return Ok(Some("The Box changed hands after the photo".into()));
    }
    // Game time since the photo: holds stop while the game is paused.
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
    if running > PHOTO_TAG_WINDOW_SECS {
        return Ok(Some(format!(
            "It was approved more than {} minutes after the photo",
            PHOTO_TAG_WINDOW_SECS / 60
        )));
    }
    Ok(None)
}
