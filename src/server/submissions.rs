//! Evidence for a checkpoint: capture tokens, uploads, and typed or located
//! answers. Each piece of evidence becomes one `submissions` row, for the
//! Decision worker or the Gamemaster's queue.
//!
//! Every write runs in a `BEGIN IMMEDIATE` transaction that rechecks the
//! player's seat, the game and the checkpoint, so evidence never lands on a
//! card that left the hand, a paused game, or a player who left the team.
pub use card_studio::capture::UploadMeta;
use card_studio::{
    capture::{answer_text, CaptureProfile, GpsFix},
    schema::{CaptureMode, ReviewerMode, VerifySpec},
};
use leptos::prelude::ServerFnError;
use sqlx::{SqliteConnection, SqlitePool};

use super::{
    cards::{self, bump, open_checkpoint},
    cookies::SESSION_MAX_AGE_SECS,
    games::game_on,
    state::AppState,
};
use crate::{
    api::submissions::CaptureTicket,
    models::{GameStatus, ServerEvent},
};

type Result<T> = std::result::Result<T, ServerFnError>;

/// How long the phone has between opening the camera and the upload finishing.
/// Covers a two-minute clip, a retake or two, and a slow connection.
pub const TOKEN_TTL_SECS: i64 = 15 * 60;

/// The refusal for a capture token that is missing, used or out of time. The
/// upload route answers it with `410 Gone`, so the camera knows to fetch a new
/// token and send again.
pub const TOKEN_EXPIRED: &str = "This capture has expired. Open the camera again.";

/// The refusal for someone who isn't in the seat they're sending from. The
/// upload route answers it with `403 Forbidden`.
pub const UNAUTHORIZED: &str = "Unauthorized";

/// A capture token that is still good, and what it may upload.
#[derive(Clone, Debug)]
pub struct Claim {
    pub game: i64,
    pub team: i64,
    pub profile: CaptureProfile,
}

/// A stored file, ready to record. `path` is relative to `uploads_dir`.
#[derive(Clone, Debug)]
pub struct Media {
    pub path: String,
    pub mime: &'static str,
    pub bytes: u64,
    pub meta: UploadMeta,
    /// When `meta` arrived, before the file streamed in. The fix's age is
    /// counted from then.
    pub sent_at: i64,
}

/// The row a submission went in as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Recorded {
    pub id: i64,
    pub game: i64,
    pub team: i64,
    /// It went straight to the Gamemaster's queue instead of the worker.
    pub queued: bool,
}

/// After the commit: the team's table changed, and either the worker has
/// something to decide or the Gamemaster has something to review.
pub fn announce(state: &AppState, recorded: Recorded) {
    let (game_id, team_id) = (recorded.game, recorded.team);
    let hand = ServerEvent::HandChanged { game_id, team_id };
    state.flow.events.emit_team_and_admins(game_id, team_id, hand);
    if recorded.queued {
        state.flow
            .events
            .emit_admins(ServerEvent::ReviewQueueChanged { game_id });
    } else {
        state.decisions.notify();
    }
}

/// One checkpoint of a card in a team's hand. `checkpoint` is `"default"` for
/// a card with a single verify step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step<'a> {
    pub game: i64,
    pub team: i64,
    pub instance: i64,
    pub checkpoint: &'a str,
}

/// What a checkpoint without a recording takes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    pub text: Option<String>,
    pub gps: Option<GpsFix>,
}

/// Open the camera for one checkpoint: a single-use token and the settings to
/// record with. Opening it again replaces the player's earlier token, unless
/// a recording is on its way with it.
pub async fn issue_token(
    pool: &SqlitePool,
    session: &str,
    step: Step<'_>,
    now: i64,
) -> Result<CaptureTicket> {
    let Step {
        game,
        team,
        instance,
        checkpoint,
    } = step;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let player = seated(&mut tx, session, game, team, now).await?;
    running(&mut tx, game).await?;
    let spec = open_checkpoint(&mut tx, game, team, instance, checkpoint).await?;
    cards::require_in_time(&mut tx, instance, now).await?;
    cards::require_playable(&mut tx, game, team, instance, now).await?;
    let profile = CaptureProfile::for_verify(&spec)
        .ok_or_else(|| ServerFnError::new("This checkpoint takes no recording"))?;
    sqlx::query(
        "DELETE FROM capture_tokens WHERE player_id = ? AND instance_id = ? AND checkpoint_id = ?
         AND used_at IS NULL AND sending = 0",
    )
    .bind(player)
    .bind(instance)
    .bind(checkpoint)
    .execute(&mut *tx)
    .await?;
    let token = uuid::Uuid::new_v4().simple().to_string();
    let expires_at = now + TOKEN_TTL_SECS;
    sqlx::query(
        "INSERT INTO capture_tokens(token, game_id, team_id, instance_id, checkpoint_id, player_id,
         created_at, expires_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&token)
    .bind(game)
    .bind(team)
    .bind(instance)
    .bind(checkpoint)
    .bind(player)
    .bind(now)
    .bind(expires_at)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(CaptureTicket {
        token,
        profile,
        expires_at,
    })
}

/// Check a token before the file streams in, so a stale or stolen one fails
/// before the upload instead of after. [`record_upload`] checks it all again.
pub async fn claim(
    pool: &SqlitePool,
    session: &str,
    token: &str,
    meta: &UploadMeta,
    now: i64,
) -> Result<Claim> {
    // One commit, so the deadline can't run out between the check and the hold.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let row = live_token(&mut tx, token, now).await?;
    let spec = admit(&mut tx, session, &row, now, Sending::Starting).await?;
    let profile = CaptureProfile::for_verify(&spec)
        .ok_or_else(|| ServerFnError::new("This checkpoint takes no recording"))?;
    profile.check(&meta.capture).map_err(ServerFnError::new)?;
    check_fix(&spec, meta.gps)?;
    check_label(&spec, meta.label.as_deref())?;
    // The clip counts from now, so its card's deadline waits for it to land
    // or fail.
    cards::require_in_time(&mut tx, row.instance, now).await?;
    cards::require_playable(&mut tx, row.game, row.team, row.instance, now).await?;
    sqlx::query("UPDATE capture_tokens SET sending = sending + 1, sending_at = ? WHERE token = ?")
        .bind(now)
        .bind(token)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Claim {
        game: row.game,
        team: row.team,
        profile,
    })
}

/// An upload that was claimed won't land, so its card's deadline stops waiting
/// for it. The token is still good for another try, and the deadline still
/// waits for any other under way.
pub async fn abandon(pool: &SqlitePool, token: &str) -> Result<()> {
    sqlx::query("UPDATE capture_tokens SET sending = max(0, sending - 1) WHERE token = ?")
        .bind(token)
        .execute(pool)
        .await?;
    Ok(())
}

/// Delete the tokens that have done their job or never will. One that ran out
/// while its recording was being sent is kept until that has had time to land.
pub async fn clear_tokens(pool: &SqlitePool) -> Result<()> {
    sqlx::query("DELETE FROM capture_tokens WHERE used_at IS NOT NULL OR expires_at < ?")
        .bind(crate::server::unix_now() - cards::UPLOAD_GRACE_SECS)
        .execute(pool)
        .await?;
    Ok(())
}

/// Uploads don't outlive the server, so no deadline waits for one that a
/// restart cut off. Call before the clocks start.
pub async fn abandon_all(pool: &SqlitePool) -> Result<()> {
    sqlx::query("UPDATE capture_tokens SET sending = 0 WHERE sending > 0")
        .execute(pool)
        .await?;
    Ok(())
}

/// Spend the token on a stored file and queue it for a decision.
pub async fn record_upload(
    pool: &SqlitePool,
    session: &str,
    token: &str,
    media: &Media,
    now: i64,
) -> Result<Recorded> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    // Evidence counts from when it was sent, so an upload that began in time
    // lands even if its token runs out or the game pauses before it finishes.
    let row = live_token(&mut tx, token, media.sent_at).await?;
    let spec = admit(&mut tx, session, &row, now, Sending::Finishing).await?;
    let profile = CaptureProfile::for_verify(&spec)
        .ok_or_else(|| ServerFnError::new("This checkpoint takes no recording"))?;
    profile
        .check(&media.meta.capture)
        .map_err(ServerFnError::new)?;
    check_fix(&spec, media.meta.gps)?;
    let label = check_label(&spec, media.meta.label.as_deref())?;
    sqlx::query("UPDATE capture_tokens SET used_at = ? WHERE token = ?")
        .bind(now)
        .bind(token)
        .execute(&mut *tx)
        .await?;
    let evidence = Evidence {
        media: Some(media),
        text: None,
        label,
        gps: media.meta.gps,
        sent_at: media.sent_at,
    };
    let id = insert(&mut tx, &row, &spec, now, evidence).await?;
    tx.commit().await?;
    Ok(Recorded {
        id,
        game: row.game,
        team: row.team,
        queued: spec.reviewer == ReviewerMode::GmOnly,
    })
}

/// Send a typed answer, a location, or (for an honor card) nothing at all.
pub async fn record_answer(
    pool: &SqlitePool,
    session: &str,
    step: Step<'_>,
    answer: Answer,
    now: i64,
) -> Result<Recorded> {
    let Step {
        game,
        team,
        instance,
        checkpoint,
    } = step;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let player = seated(&mut tx, session, game, team, now).await?;
    running(&mut tx, game).await?;
    let spec = open_checkpoint(&mut tx, game, team, instance, checkpoint).await?;
    cards::require_in_time(&mut tx, instance, now).await?;
    cards::require_playable(&mut tx, game, team, instance, now).await?;
    let text = match (spec.capture, answer.text.as_deref()) {
        (CaptureMode::Photo | CaptureMode::Video | CaptureMode::Audio, _) => {
            return Err(ServerFnError::new(
                "Send this checkpoint's evidence with the camera",
            ))
        }
        (CaptureMode::Text, Some(text)) => Some(answer_text(text).map_err(ServerFnError::new)?),
        (CaptureMode::Text, None) => return Err(ServerFnError::new("Type an answer first")),
        (_, Some(_)) => return Err(ServerFnError::new("This checkpoint takes no typed answer")),
        (_, None) => None,
    };
    check_fix(&spec, answer.gps)?;
    let row = TokenRow {
        game,
        team,
        instance,
        checkpoint: checkpoint.to_owned(),
        player,
    };
    let id = insert(
        &mut tx,
        &row,
        &spec,
        now,
        Evidence {
            media: None,
            text,
            label: None,
            gps: answer.gps,
            sent_at: now,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Recorded {
        id,
        game,
        team,
        queued: spec.reviewer == ReviewerMode::GmOnly,
    })
}

/// Ask the Gamemaster to look again at an automatic rejection. The card must
/// allow appeals, still be in the hand, and have no newer attempt in flight.
pub async fn record_appeal(
    pool: &SqlitePool,
    session: &str,
    game: i64,
    team: i64,
    submission: i64,
    now: i64,
) -> Result<Recorded> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    seated(&mut tx, session, game, team, now).await?;
    running(&mut tx, game).await?;
    let row: Option<(i64, String, String, Option<String>)> = sqlx::query_as(
        "SELECT instance_id, checkpoint_id, status, decided_by FROM submissions
         WHERE id = ? AND game_id = ? AND team_id = ?",
    )
    .bind(submission)
    .bind(game)
    .bind(team)
    .fetch_optional(&mut *tx)
    .await?;
    let (instance, checkpoint, status, by) =
        row.ok_or_else(|| ServerFnError::new("Submission not found"))?;
    if status != "rejected" || !matches!(by.as_deref(), Some("ai" | "gps")) {
        return Err(ServerFnError::new(
            "Only an automatic rejection can be appealed",
        ));
    }
    let spec = open_checkpoint(&mut tx, game, team, instance, &checkpoint).await?;
    if !spec.allow_appeal {
        return Err(ServerFnError::new("This card doesn't allow appeals"));
    }
    // Only the step's latest attempt: an older rejection was already retried.
    let later: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM submissions WHERE instance_id = ? AND checkpoint_id = ?
         AND id > ? AND status <> 'cancelled')",
    )
    .bind(instance)
    .bind(&checkpoint)
    .bind(submission)
    .fetch_one(&mut *tx)
    .await?;
    if later {
        return Err(ServerFnError::new("Only the latest attempt can be appealed"));
    }
    cards::require_appeal_in_time(&mut tx, submission, now).await?;
    // An appeal reopens the decision, so nobody has made it yet.
    sqlx::query(
        "UPDATE submissions SET status = 'appealed', appealed_at = ?, decided_by = NULL,
         decided_at = NULL, appeal_until = NULL WHERE id = ?",
    )
    .bind(now)
    .bind(submission)
    .execute(&mut *tx)
    .await?;
    bump(&mut tx, game).await?;
    tx.commit().await?;
    Ok(Recorded {
        id: submission,
        game,
        team,
        queued: true,
    })
}

/// Where a submission's file is, for a viewer allowed to see it: a Gamemaster,
/// a player on the team that sent it, or a player on a team it was shown to
/// (`share_evidence_with`), once it was approved.
pub async fn media_for(
    pool: &SqlitePool,
    admin_session: Option<&str>,
    player_session: Option<&str>,
    id: i64,
    now: i64,
) -> Result<Option<(String, String)>> {
    Ok(sqlx::query_as(
        "SELECT sub.media_path, sub.mime_type FROM submissions sub
         WHERE sub.id = ? AND sub.media_path IS NOT NULL AND (
            EXISTS(SELECT 1 FROM auth_sessions s
                   WHERE s.token = ? AND s.is_admin = 1 AND s.created_at > ?)
            OR EXISTS(SELECT 1 FROM auth_sessions s JOIN players p ON p.id = s.player_id
                   WHERE s.token = ? AND s.is_admin = 0 AND s.created_at > ?
                   AND p.game_id = sub.game_id AND p.number_confirmed = 1
                   AND (p.team_id = sub.team_id OR EXISTS(SELECT 1 FROM team_intel_reports r
                        WHERE r.submission_id = sub.id AND r.game_id = sub.game_id
                        AND r.team_id = p.team_id))))",
    )
    .bind(id)
    .bind(admin_session)
    .bind(now - SESSION_MAX_AGE_SECS)
    .bind(player_session)
    .bind(now - SESSION_MAX_AGE_SECS)
    .fetch_optional(pool)
    .await?)
}

#[derive(Clone, Debug)]
struct TokenRow {
    game: i64,
    team: i64,
    instance: i64,
    checkpoint: String,
    player: i64,
}

struct Evidence<'a> {
    media: Option<&'a Media>,
    text: Option<&'a str>,
    /// What the team says a recording shows.
    label: Option<&'a str>,
    gps: Option<GpsFix>,
    /// When the team sent it: when the upload began, or when the answer
    /// arrived. The fix's age and `{{current_time}}` count from here.
    sent_at: i64,
}

async fn live_token(conn: &mut SqliteConnection, token: &str, now: i64) -> Result<TokenRow> {
    let row: Option<(i64, i64, i64, String, i64)> = sqlx::query_as(
        "SELECT game_id, team_id, instance_id, checkpoint_id, player_id FROM capture_tokens
         WHERE token = ? AND used_at IS NULL AND expires_at > ?",
    )
    .bind(token)
    .bind(now)
    .fetch_optional(conn)
    .await?;
    let (game, team, instance, checkpoint, player) =
        row.ok_or_else(|| ServerFnError::new(TOKEN_EXPIRED))?;
    Ok(TokenRow {
        game,
        team,
        instance,
        checkpoint,
        player,
    })
}

/// The token's player must still hold the session and the seat, and the
/// checkpoint must still be open.
async fn admit(
    conn: &mut SqliteConnection,
    session: &str,
    row: &TokenRow,
    now: i64,
    sending: Sending,
) -> Result<VerifySpec> {
    if seated(conn, session, row.game, row.team, now).await? != row.player {
        return Err(ServerFnError::new(UNAUTHORIZED));
    }
    match sending {
        Sending::Starting => running(conn, row.game).await?,
        Sending::Finishing => still_on(conn, row.game).await?,
    }
    open_checkpoint(conn, row.game, row.team, row.instance, &row.checkpoint).await
}

/// The confirmed player this session seats on the team.
async fn seated(
    conn: &mut SqliteConnection,
    session: &str,
    game: i64,
    team: i64,
    now: i64,
) -> Result<i64> {
    sqlx::query_scalar(
        "SELECT p.id FROM auth_sessions s JOIN players p ON p.id = s.player_id
         WHERE s.token = ? AND s.is_admin = 0 AND s.created_at > ?
         AND p.game_id = ? AND p.team_id = ? AND p.number_confirmed = 1",
    )
    .bind(session)
    .bind(now - SESSION_MAX_AGE_SECS)
    .bind(game)
    .bind(team)
    .fetch_optional(conn)
    .await?
    .ok_or_else(|| ServerFnError::new(UNAUTHORIZED))
}

/// Which end of an upload is being checked.
#[derive(Clone, Copy)]
enum Sending {
    /// Evidence arriving now, or an upload beginning.
    Starting,
    /// An upload that began while the game was running.
    Finishing,
}

/// An upload under way when the game pauses still lands, and is decided once
/// the game resumes. One that outlasts the game doesn't.
async fn still_on(conn: &mut SqliteConnection, game: i64) -> Result<()> {
    match game_on(conn, game).await? {
        Some(g) if g.is_active && matches!(g.status, GameStatus::Running | GameStatus::Paused) => {
            Ok(())
        }
        _ => Err(ServerFnError::new(
            "Evidence can only be sent while the game is running",
        )),
    }
}

/// Evidence counts toward running time, so a paused game takes none.
async fn running(conn: &mut SqliteConnection, game: i64) -> Result<()> {
    match game_on(conn, game).await? {
        Some(g) if g.is_active && g.status == GameStatus::Running => Ok(()),
        Some(g) if g.status == GameStatus::Paused => Err(ServerFnError::new(
            "The game is paused. Send it once the game resumes.",
        )),
        _ => Err(ServerFnError::new(
            "Evidence can only be sent while the game is running",
        )),
    }
}

/// The team's label for a recording: required, trimmed and short when the
/// card asks for one, and refused when it doesn't.
fn check_label<'a>(spec: &VerifySpec, label: Option<&'a str>) -> Result<Option<&'a str>> {
    match (&spec.label_prompt, label) {
        (Some(_), Some(label)) => answer_text(label).map(Some).map_err(ServerFnError::new),
        (Some(prompt), None) => Err(ServerFnError::new(format!("Answer \"{prompt}\" first"))),
        (None, Some(_)) => Err(ServerFnError::new("This checkpoint takes no label")),
        (None, None) => Ok(None),
    }
}

/// GPS checkpoints and `require_gps` cards need a fresh fix; any fix sent must
/// make sense.
fn check_fix(spec: &VerifySpec, gps: Option<GpsFix>) -> Result<()> {
    match gps {
        Some(fix) => fix.check().map_err(ServerFnError::new),
        None if spec.require_gps || spec.capture == CaptureMode::Gps => Err(ServerFnError::new(
            "This checkpoint needs your location. Allow location access and send again.",
        )),
        None => Ok(()),
    }
}

async fn insert(
    conn: &mut SqliteConnection,
    row: &TokenRow,
    spec: &VerifySpec,
    now: i64,
    evidence: Evidence<'_>,
) -> Result<i64> {
    // Cards the Gamemaster reviews go straight to the queue. Everything else
    // waits for the worker: the Decision Model, a GPS rule, or honor.
    let (status, next_attempt) = match spec.reviewer {
        ReviewerMode::GmOnly => ("needs_review", None),
        ReviewerMode::AiWithGmFallback | ReviewerMode::AutoGps | ReviewerMode::Honor => {
            ("pending", Some(now))
        }
    };
    let capture = match spec.capture {
        CaptureMode::Photo => "photo",
        CaptureMode::Video => "video",
        CaptureMode::Audio => "audio",
        CaptureMode::Gps => "gps",
        CaptureMode::Text => "text",
        CaptureMode::None => "none",
    };
    let media = evidence.media;
    let meta = media.map(|m| m.meta.capture).unwrap_or_default();
    let gps = evidence.gps;
    let located_at = gps.map(|fix| evidence.sent_at - i64::from(fix.age_ms / 1000));
    let id = sqlx::query_scalar(
        "INSERT INTO submissions(game_id, team_id, instance_id, checkpoint_id, player_id, capture,
            status, created_at, media_path, mime_type, bytes, width, height, duration_ms,
            frame_rate, text_answer, label, lat, lon, accuracy_m, located_at, next_attempt_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         RETURNING id",
    )
    .bind(row.game)
    .bind(row.team)
    .bind(row.instance)
    .bind(&row.checkpoint)
    .bind(row.player)
    .bind(capture)
    .bind(status)
    .bind(evidence.sent_at)
    .bind(media.map(|m| &m.path))
    .bind(media.map(|m| m.mime))
    .bind(media.map(|m| m.bytes as i64))
    .bind(meta.width)
    .bind(meta.height)
    .bind(meta.duration_ms)
    .bind(meta.frame_rate)
    .bind(evidence.text)
    .bind(evidence.label)
    .bind(gps.map(|fix| fix.lat))
    .bind(gps.map(|fix| fix.lon))
    .bind(gps.map(|fix| fix.accuracy_m))
    .bind(located_at)
    .bind(next_attempt)
    .fetch_one(&mut *conn)
    .await?;
    // Only a step's latest attempt can be appealed.
    sqlx::query(
        "UPDATE submissions SET appeal_until = NULL WHERE instance_id = ? AND checkpoint_id = ? AND id < ?",
    )
    .bind(row.instance)
    .bind(&row.checkpoint)
    .bind(id)
    .execute(&mut *conn)
    .await?;
    bump(conn, row.game).await?;
    Ok(id)
}
