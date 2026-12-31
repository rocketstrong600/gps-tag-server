//! Taking evidence: capture tokens, uploads, and typed or located answers. Each
//! piece of evidence becomes one `submissions` row, for the Decision worker or
//! the Gamemaster's queue.
//!
//! Every write runs in a `BEGIN IMMEDIATE` transaction that rechecks the
//! player's seat, the game and whoever asked, so evidence never lands on
//! something nobody wants any more, a paused game, or a player who left the
//! team.
use std::time::Duration;

use flow::{
    model::GameStatus,
    server::{
        cookies::SESSION_MAX_AGE_SECS,
        games::game_on,
        rules::{After, Tx},
        unix_now, Result,
    },
};
use leptos::prelude::ServerFnError;
use sqlx::{SqliteConnection, SqlitePool};

use super::{Ask, Proof, To};
pub use crate::capture::UploadMeta;
use crate::{
    capture::{answer_text, CaptureProfile, GpsFix},
    model::{CaptureTicket, Subject},
    spec::{CaptureMode, ReviewerMode, Spec},
};

/// How long the phone has between opening the camera and the upload finishing.
/// Covers a two-minute clip, a retake or two, and a slow connection.
pub const TOKEN_TTL_SECS: i64 = 15 * 60;

/// How long anything waiting for proof waits for a clip that began sending in
/// time.
pub const UPLOAD_GRACE_SECS: i64 = 10 * 60;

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

/// The row a submission went in as. Pass it to [`Proof::announce`].
#[must_use]
pub struct Recorded {
    pub id: i64,
    pub game: i64,
    /// It went straight to the Gamemaster's queue instead of the worker.
    pub queued: bool,
    pub after: After,
}

impl Proof {
    /// Tell pages, and whoever asked for it, about evidence that has come in or
    /// been appealed. Either the worker has something to decide or the
    /// Gamemaster has something to review.
    pub fn announce(&self, recorded: Recorded) {
        (recorded.after)(&self.flow);
        match recorded.queued {
            true => self.queue_changed(recorded.game),
            false => self.worker.notify(),
        }
    }
}

/// What's sent without a recording.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    pub text: Option<String>,
    pub gps: Option<GpsFix>,
}

/// Open the camera for `ask`: a single-use token and the settings to record
/// with. Opening it again replaces the player's earlier token, unless
/// a recording is on its way with it.
pub async fn issue_token(
    proof: &Proof,
    session: &str,
    ask: &Ask,
    now: i64,
) -> Result<CaptureTicket> {
    let mut tx = proof.flow.pool.begin_with("BEGIN IMMEDIATE").await?;
    let player = seated(&mut tx, session, ask, now).await?;
    running(&mut tx, ask.game).await?;
    let spec = open(proof, &mut tx, ask, To::Send(now)).await?;
    let profile = CaptureProfile::for_spec(&spec)
        .ok_or_else(|| ServerFnError::new("This checkpoint takes no recording"))?;
    sqlx::query(
        "DELETE FROM capture_tokens WHERE player_id = ? AND asked_by = ? AND subject_id = ? AND step_id = ?
         AND used_at IS NULL AND sending = 0",
    )
    .bind(player)
    .bind(&ask.subject.asked_by)
    .bind(ask.subject.id)
    .bind(&ask.subject.step)
    .execute(&mut *tx)
    .await?;
    let token = uuid::Uuid::new_v4().simple().to_string();
    let expires_at = now + TOKEN_TTL_SECS;
    sqlx::query(
        "INSERT INTO capture_tokens(token, game_id, team_id, asked_by, subject_id, step_id, player_id,
         created_at, expires_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&token)
    .bind(ask.game)
    .bind(ask.team)
    .bind(&ask.subject.asked_by)
    .bind(ask.subject.id)
    .bind(&ask.subject.step)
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
    proof: &Proof,
    session: &str,
    token: &str,
    meta: &UploadMeta,
    now: i64,
) -> Result<Claim> {
    // One commit, so the deadline can't run out between the check and the hold.
    let mut tx = proof.flow.pool.begin_with("BEGIN IMMEDIATE").await?;
    let row = live_token(&mut tx, token, now).await?;
    admit(&mut tx, session, &row, now).await?;
    running(&mut tx, row.ask.game).await?;
    let spec = open(proof, &mut tx, &row.ask, To::Send(now)).await?;
    let profile = CaptureProfile::for_spec(&spec)
        .ok_or_else(|| ServerFnError::new("This checkpoint takes no recording"))?;
    profile.check(&meta.capture).map_err(ServerFnError::new)?;
    check_fix(&spec, meta.gps)?;
    check_label(&spec, meta.label.as_deref())?;
    // The clip counts from now, so any deadline waits for it to land or fail.
    sqlx::query("UPDATE capture_tokens SET sending = sending + 1, sending_at = ? WHERE token = ?")
        .bind(now)
        .bind(token)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Claim {
        game: row.ask.game,
        team: row.ask.team,
        profile,
    })
}

/// An upload that was claimed won't land, so any deadline stops waiting for
/// it. The token is still good for another try, and the deadline still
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
        .bind(unix_now() - UPLOAD_GRACE_SECS)
        .execute(pool)
        .await?;
    Ok(())
}

/// [`clear_tokens`] every hour, for as long as the server runs.
pub(crate) async fn clear_old_tokens(pool: SqlitePool) {
    let mut interval = tokio::time::interval(Duration::from_secs(60 * 60));
    loop {
        interval.tick().await;
        if let Err(e) = clear_tokens(&pool).await {
            eprintln!("Capture token cleanup failed: {e}");
        }
    }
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
    proof: &Proof,
    session: &str,
    token: &str,
    media: &Media,
    now: i64,
) -> Result<Recorded> {
    let mut tx = proof.flow.pool.begin_with("BEGIN IMMEDIATE").await?;
    // Evidence counts from when it was sent, so an upload that began in time
    // lands even if its token runs out or the game pauses before it finishes.
    let row = live_token(&mut tx, token, media.sent_at).await?;
    admit(&mut tx, session, &row, now).await?;
    still_on(&mut tx, row.ask.game).await?;
    let spec = open(proof, &mut tx, &row.ask, To::Land).await?;
    let profile = CaptureProfile::for_spec(&spec)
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
    record(proof, tx, &row, &spec, now, evidence).await
}

/// Send a typed answer, a location, or (for an honor check) nothing at all.
pub async fn record_answer(
    proof: &Proof,
    session: &str,
    ask: &Ask,
    answer: Answer,
    now: i64,
) -> Result<Recorded> {
    let mut tx = proof.flow.pool.begin_with("BEGIN IMMEDIATE").await?;
    let player = seated(&mut tx, session, ask, now).await?;
    running(&mut tx, ask.game).await?;
    let spec = open(proof, &mut tx, ask, To::Send(now)).await?;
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
    let row = Sender { ask: ask.clone(), player };
    let evidence = Evidence {
        media: None,
        text,
        label: None,
        gps: answer.gps,
        sent_at: now,
    };
    record(proof, tx, &row, &spec, now, evidence).await
}

/// Ask the Gamemaster to look again at an automatic rejection. The proof must
/// still be wanted, allow appeals, and have no newer attempt in flight.
pub async fn record_appeal(
    proof: &Proof,
    session: &str,
    game: i64,
    team: i64,
    submission: i64,
    now: i64,
) -> Result<Recorded> {
    let mut tx = proof.flow.pool.begin_with("BEGIN IMMEDIATE").await?;
    player_in(&mut tx, session, game, team, now).await?;
    running(&mut tx, game).await?;
    let row: Option<(String, i64, String, String, Option<String>)> = sqlx::query_as(
        "SELECT asked_by, subject_id, step_id, status, decided_by FROM submissions
         WHERE id = ? AND game_id = ? AND team_id = ?",
    )
    .bind(submission)
    .bind(game)
    .bind(team)
    .fetch_optional(&mut *tx)
    .await?;
    let (asked_by, id, step, status, by) =
        row.ok_or_else(|| ServerFnError::new("Submission not found"))?;
    if status != "rejected" || !matches!(by.as_deref(), Some("ai" | "gps")) {
        return Err(ServerFnError::new(
            "Only an automatic rejection can be appealed",
        ));
    }
    let ask = Ask { game, team, subject: Subject { asked_by, id, step } };
    let spec = open(proof, &mut tx, &ask, To::Appeal { submission, now }).await?;
    if !spec.allow_appeal {
        return Err(ServerFnError::new(format!("This {} doesn't allow appeals", spec.noun)));
    }
    // Only the step's latest attempt: an older rejection was already retried.
    let later: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM submissions WHERE asked_by = ? AND subject_id = ? AND step_id = ?
         AND id > ? AND status <> 'cancelled')",
    )
    .bind(&ask.subject.asked_by)
    .bind(ask.subject.id)
    .bind(&ask.subject.step)
    .bind(submission)
    .fetch_one(&mut *tx)
    .await?;
    if later {
        return Err(ServerFnError::new("Only the latest attempt can be appealed"));
    }
    // An appeal reopens the decision, so nobody has made it yet.
    sqlx::query(
        "UPDATE submissions SET status = 'appealed', appealed_at = ?, decided_by = NULL,
         decided_at = NULL, appeal_until = NULL WHERE id = ?",
    )
    .bind(now)
    .bind(submission)
    .execute(&mut *tx)
    .await?;
    let after = proof.asker(&ask)?.waiting(&mut tx, &ask).await?;
    tx.commit().await?;
    Ok(Recorded { id: submission, game, queued: true, after })
}

/// Nothing sent for `ask` matters any more: it got what it wanted another way.
/// Whatever waits for a decision is called off, nobody can appeal, and no
/// deadline waits for an upload. Whether the Gamemasters' queue lost one.
pub async fn withdraw(conn: &mut SqliteConnection, ask: &Ask) -> Result<bool> {
    let Subject { asked_by, id, step } = &ask.subject;
    let queued: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM submissions WHERE asked_by = ? AND subject_id = ? AND step_id = ?
         AND status IN ('needs_review', 'appealed'))",
    )
    .bind(asked_by)
    .bind(id)
    .bind(step)
    .fetch_one(&mut *conn)
    .await?;
    for sql in [
        "UPDATE submissions SET status = 'cancelled', next_attempt_at = NULL
         WHERE asked_by = ? AND subject_id = ? AND step_id = ? AND status IN ('pending', 'needs_review', 'appealed')",
        "UPDATE submissions SET appeal_until = NULL WHERE asked_by = ? AND subject_id = ? AND step_id = ?",
        "UPDATE capture_tokens SET sending = 0 WHERE asked_by = ? AND subject_id = ? AND step_id = ?",
    ] {
        sqlx::query(sql).bind(asked_by).bind(id).bind(step).execute(&mut *conn).await?;
    }
    Ok(queued)
}

/// Where a submission's file is, for a viewer allowed to see it: a Gamemaster,
/// a player on the team that sent it, or a player on a team the game has shown
/// it to.
pub async fn media_for(
    proof: &Proof,
    admin_session: Option<&str>,
    player_session: Option<&str>,
    id: i64,
    now: i64,
) -> Result<Option<(String, String)>> {
    // One read, so who's on a team and what it was shown are from the same moment.
    let mut conn = proof.flow.pool.begin().await?;
    let row: Option<(i64, i64, String, i64, String, String, String)> = sqlx::query_as(
        "SELECT game_id, team_id, asked_by, subject_id, step_id, media_path, mime_type FROM submissions
         WHERE id = ? AND media_path IS NOT NULL",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((game, team, asked_by, subject, step, path, mime)) = row else { return Ok(None) };
    let found = Ok(Some((path, mime)));
    if let Some(session) = admin_session {
        let admin: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM auth_sessions WHERE token = ? AND is_admin = 1 AND created_at > ?)",
        )
        .bind(session)
        .bind(now - SESSION_MAX_AGE_SECS)
        .fetch_one(&mut *conn)
        .await?;
        if admin {
            return found;
        }
    }
    let Some(session) = player_session else { return Ok(None) };
    let viewer: Option<i64> = sqlx::query_scalar(
        "SELECT p.team_id FROM auth_sessions s JOIN players p ON p.id = s.player_id
         WHERE s.token = ? AND s.is_admin = 0 AND s.created_at > ?
         AND p.game_id = ? AND p.team_id IS NOT NULL AND p.number_confirmed = 1",
    )
    .bind(session)
    .bind(now - SESSION_MAX_AGE_SECS)
    .bind(game)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(viewer) = viewer else { return Ok(None) };
    if viewer == team {
        return found;
    }
    let ask = Ask { game, team, subject: Subject { asked_by, id: subject, step } };
    match proof.asker(&ask)?.shown_to(&mut conn, id, viewer).await? {
        true => found,
        false => Ok(None),
    }
}

/// Who is sending evidence, and what for.
#[derive(Clone, Debug)]
struct Sender {
    ask: Ask,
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

async fn live_token(conn: &mut SqliteConnection, token: &str, now: i64) -> Result<Sender> {
    let row: Option<(i64, i64, String, i64, String, i64)> = sqlx::query_as(
        "SELECT game_id, team_id, asked_by, subject_id, step_id, player_id FROM capture_tokens
         WHERE token = ? AND used_at IS NULL AND expires_at > ?",
    )
    .bind(token)
    .bind(now)
    .fetch_optional(conn)
    .await?;
    let (game, team, asked_by, id, step, player) =
        row.ok_or_else(|| ServerFnError::new(TOKEN_EXPIRED))?;
    Ok(Sender { ask: Ask { game, team, subject: Subject { asked_by, id, step } }, player })
}

/// The token's player must still hold the session and the seat.
async fn admit(conn: &mut SqliteConnection, session: &str, row: &Sender, now: i64) -> Result<()> {
    match seated(conn, session, &row.ask, now).await? == row.player {
        true => Ok(()),
        false => Err(ServerFnError::new(UNAUTHORIZED)),
    }
}

/// What `ask` wants, if its team may do `to` about it now. It takes one
/// attempt at a time.
async fn open(proof: &Proof, conn: &mut SqliteConnection, ask: &Ask, to: To) -> Result<Spec> {
    let in_flight: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM submissions WHERE game_id = ? AND team_id = ?
         AND asked_by = ? AND subject_id = ? AND step_id = ?
         AND status IN ('pending', 'needs_review', 'appealed'))",
    )
    .bind(ask.game)
    .bind(ask.team)
    .bind(&ask.subject.asked_by)
    .bind(ask.subject.id)
    .bind(&ask.subject.step)
    .fetch_one(&mut *conn)
    .await?;
    if in_flight {
        return Err(ServerFnError::new(
            "This checkpoint is already waiting for a decision",
        ));
    }
    proof.asker(ask)?.open(conn, ask, to).await
}

/// The confirmed player this session seats on the team asked.
async fn seated(conn: &mut SqliteConnection, session: &str, ask: &Ask, now: i64) -> Result<i64> {
    player_in(conn, session, ask.game, ask.team, now).await
}

async fn player_in(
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
/// spec asks for one, and refused when it doesn't.
fn check_label<'a>(spec: &Spec, label: Option<&'a str>) -> Result<Option<&'a str>> {
    match (&spec.label_prompt, label) {
        (Some(_), Some(label)) => answer_text(label).map(Some).map_err(ServerFnError::new),
        (Some(prompt), None) => Err(ServerFnError::new(format!("Answer \"{prompt}\" first"))),
        (None, Some(_)) => Err(ServerFnError::new("This checkpoint takes no label")),
        (None, None) => Ok(None),
    }
}

/// A location, and anything with `require_gps`, needs a fresh fix; any fix sent must
/// make sense.
fn check_fix(spec: &Spec, gps: Option<GpsFix>) -> Result<()> {
    match gps {
        Some(fix) => fix.check().map_err(ServerFnError::new),
        None if spec.require_gps || spec.capture == CaptureMode::Gps => Err(ServerFnError::new(
            "This checkpoint needs your location. Allow location access and send again.",
        )),
        None => Ok(()),
    }
}

/// Store the evidence, tell whoever asked for it, and commit.
async fn record(
    proof: &Proof,
    mut tx: Tx,
    row: &Sender,
    spec: &Spec,
    now: i64,
    evidence: Evidence<'_>,
) -> Result<Recorded> {
    let id = insert(&mut tx, row, spec, now, evidence).await?;
    let after = proof.asker(&row.ask)?.waiting(&mut tx, &row.ask).await?;
    tx.commit().await?;
    Ok(Recorded { id, game: row.ask.game, queued: spec.reviewer == ReviewerMode::GmOnly, after })
}

async fn insert(
    conn: &mut SqliteConnection,
    row: &Sender,
    spec: &Spec,
    now: i64,
    evidence: Evidence<'_>,
) -> Result<i64> {
    let subject = &row.ask.subject;
    // What the Gamemaster reviews goes straight to the queue. Everything else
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
        "INSERT INTO submissions(game_id, team_id, asked_by, subject_id, step_id, player_id, capture,
            status, created_at, media_path, mime_type, bytes, width, height, duration_ms,
            frame_rate, text_answer, label, lat, lon, accuracy_m, located_at, next_attempt_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         RETURNING id",
    )
    .bind(row.ask.game)
    .bind(row.ask.team)
    .bind(&subject.asked_by)
    .bind(subject.id)
    .bind(&subject.step)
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
        "UPDATE submissions SET appeal_until = NULL WHERE asked_by = ? AND subject_id = ? AND step_id = ? AND id < ?",
    )
    .bind(&subject.asked_by)
    .bind(subject.id)
    .bind(&subject.step)
    .bind(id)
    .execute(&mut *conn)
    .await?;
    Ok(id)
}
