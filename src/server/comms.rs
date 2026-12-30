//! Durable outbound SMS & VoLTE voice-call queue drained over MQTT via the box SIM.
//!
//! Items are processed one at a time, the most urgent first, so the single cellular
//! SIM voice channel never collides with overlapping calls, with automatic retry
//! backoff and optional SMS fallback if a voice call goes unanswered or fails.

use std::{
    sync::Arc,
    time::Duration,
};

use box_proto::BoxCommand;
use sqlx::SqlitePool;
use tokio::sync::Notify;

use crate::{
    models::{CommsChannel, CommsEntry, CommsItem, CommsStatus, ServerEvent, TeamMessage, TeamMessageRecipient, CODE_NOT_NEEDED},
    server::{
        audio,
        cards::{self, Notice},
        events::EventBus,
        state::AppState,
        unix_now,
    },
};

const POLL_INTERVAL: Duration = Duration::from_secs(3);
const SMS_TIMEOUT: Duration = Duration::from_secs(95);
// Must exceed audio download (30s) + ring timeout (30s) + max WAV play (120s) + margin.
const CALL_TIMEOUT: Duration = Duration::from_secs(210);
const DEFAULT_RING_TIMEOUT_SECS: u16 = 30;

#[derive(Clone, Debug)]
pub struct CommsQueue {
    pool: SqlitePool,
    notify: Arc<Notify>,
    events: EventBus,
}

impl CommsQueue {
    pub fn new(pool: SqlitePool, events: EventBus) -> Self {
        Self {
            pool,
            notify: Arc::new(Notify::new()),
            events,
        }
    }

    /// Start the worker that drains the queue. Call once, after the state is
    /// built: a delivered notice starts its deadline through the card engine.
    pub fn start(&self, state: AppState) {
        tokio::spawn(run_worker(state, self.notify.clone()));
    }

    /// Wake the worker only after the transaction that queued work has committed.
    pub(crate) fn notify_changed(&self) {
        self.notify.notify_one();
        self.events.emit_admins(ServerEvent::CommsChanged);
    }

    pub async fn enqueue_sms(
        &self,
        game_id: Option<i64>,
        to_number: &str,
        text: &str,
    ) -> Result<i64, sqlx::Error> {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO comms_queue (game_id, channel, to_number, body, max_attempts)
             VALUES (?, 'sms', ?, ?, 3)
             RETURNING id",
        )
        .bind(game_id)
        .bind(to_number.trim())
        .bind(text)
        .fetch_one(&self.pool)
        .await?;

        self.notify_changed();
        Ok(id)
    }

    /// Texts every confirmed phone on a team, one queue item per player, and
    /// returns how many were queued. Unconfirmed numbers may be mistyped, so
    /// they're skipped.
    pub async fn enqueue_team_sms(
        &self,
        game_id: i64,
        team_id: i64,
        text: &str,
    ) -> Result<u64, sqlx::Error> {
        let mut conn = self.pool.acquire().await?;
        let queued = queue_team_tx(
            &mut conn,
            game_id,
            team_id,
            "team_message",
            Outgoing::Sms(text),
            None,
        )
        .await?;
        if queued > 0 {
            self.notify_changed();
        }
        Ok(queued)
    }

    /// The Gamemaster's recent texts to a team, newest first, one entry per
    /// send with each player's delivery.
    pub async fn team_messages(
        &self,
        game_id: i64,
        team_id: i64,
    ) -> Result<Vec<TeamMessage>, sqlx::Error> {
        let rows: Vec<(i64, String, i64, String, CommsStatus, Option<String>)> = sqlx::query_as(
            "SELECT q.id, q.body, q.created_at, p.player_name, q.status, q.last_error
             FROM comms_queue q JOIN players p ON p.id = q.player_id
             WHERE q.purpose = 'team_message' AND q.game_id = ? AND p.team_id = ?
             ORDER BY q.id DESC
             LIMIT 60",
        )
        .bind(game_id)
        .bind(team_id)
        .fetch_all(&self.pool)
        .await?;
        let mut messages: Vec<TeamMessage> = Vec::new();
        for (id, body, created_at, player_name, status, last_error) in rows {
            let recipient = TeamMessageRecipient { comms_id: id, player_name, status, last_error };
            // One send's rows share a body and a timestamp.
            match messages.last_mut() {
                Some(m) if m.body == body && m.created_at == created_at => m.recipients.push(recipient),
                _ => messages.push(TeamMessage { body, created_at, recipients: vec![recipient] }),
            }
        }
        for message in &mut messages {
            message.recipients.reverse();
        }
        Ok(messages)
    }

    pub async fn enqueue_call(
        &self,
        game_id: Option<i64>,
        to_number: &str,
        clip_name: &str,
        fallback_sms: Option<&str>,
    ) -> Result<i64, sqlx::Error> {
        // Calls default to 2 attempts so a missed call falls back to SMS promptly.
        let max_attempts = if fallback_sms.is_some() { 1 } else { 2 };
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO comms_queue (game_id, channel, to_number, body, fallback_sms, max_attempts)
             VALUES (?, 'call', ?, ?, ?, ?)
             RETURNING id",
        )
        .bind(game_id)
        .bind(to_number.trim())
        .bind(clip_name.trim())
        .bind(fallback_sms.map(str::trim).filter(|s| !s.is_empty()))
        .bind(max_attempts)
        .fetch_one(&self.pool)
        .await?;

        self.notify_changed();
        Ok(id)
    }

    pub async fn retry_item(&self, id: i64) -> Result<bool, sqlx::Error> {
        let rows = sqlx::query(
            "UPDATE comms_queue
             SET status = 'pending', attempts = 0, next_attempt_at = unixepoch(), last_error = NULL
             WHERE id = ? AND status = 'failed' AND purpose IS NOT 'verify'",
        )
        .bind(id)
        .execute(&self.pool)
        .await?
        .rows_affected();

        if rows > 0 {
            self.notify.notify_one();
            self.events.emit_admins(ServerEvent::CommsChanged);
        }
        Ok(rows > 0)
    }

    pub async fn list_recent(&self, limit: i64) -> Result<Vec<CommsEntry>, sqlx::Error> {
        sqlx::query_as::<_, CommsEntry>(
            "SELECT q.id, q.game_id, q.channel, q.to_number, q.purpose IS 'verify' AS is_verification,
                    CASE WHEN q.purpose = 'verify' THEN 'Phone verification' ELSE q.body END AS body,
                    q.fallback_sms, q.status,
                    q.attempts, q.max_attempts, q.created_at, q.sent_at, q.last_error,
                    p.player_name, t.team_name
             FROM comms_queue q
             LEFT JOIN players p ON p.id = q.player_id
             LEFT JOIN teams t ON t.id = p.team_id
             ORDER BY q.id DESC
             LIMIT ?",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await
    }
}

/// A message to every phone on a team.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Outgoing<'a> {
    Sms(&'a str),
    /// A voice clip, texting `fallback` if nobody answers.
    Call {
        clip: &'a str,
        fallback: Option<&'a str>,
    },
}

/// Queue `message` to every confirmed phone on a team and return how many were
/// queued. Unconfirmed numbers may be mistyped, so they're skipped. `effect` is
/// the deadline the message tells the team about: the first delivery starts its
/// clock. Call `CommsQueue::notify_changed` once the caller commits.
pub(crate) async fn queue_team_tx(
    conn: &mut sqlx::SqliteConnection,
    game: i64,
    team: i64,
    purpose: &str,
    message: Outgoing<'_>,
    effect: Option<i64>,
) -> Result<u64, sqlx::Error> {
    let (channel, body, fallback, attempts) = match message {
        Outgoing::Sms(text) => ("sms", text, None, 3),
        // A missed call with a fallback goes straight to the text.
        Outgoing::Call { clip, fallback } => {
            let fallback = fallback.map(str::trim).filter(|s| !s.is_empty());
            ("call", clip.trim(), fallback, if fallback.is_some() { 1 } else { 2 })
        }
    };
    Ok(sqlx::query(
        "INSERT INTO comms_queue (game_id, player_id, purpose, channel, to_number, body,
         fallback_sms, max_attempts, effect_id)
         SELECT game_id, id, ?, ?, phone_number, ?, ?, ?, ?
         FROM players
         WHERE game_id = ? AND team_id = ? AND number_confirmed = 1
         ORDER BY id",
    )
    .bind(purpose)
    .bind(channel)
    .bind(body)
    .bind(fallback)
    .bind(attempts)
    .bind(effect)
    .bind(game)
    .bind(team)
    .execute(conn)
    .await?
    .rows_affected())
}

/// Queue a player's verification text. The queue refers to the player's
/// current code and never stores a copy of it.
pub(crate) async fn queue_verification_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    player_id: i64,
) -> Result<(), sqlx::Error> {
    cancel_verification_tx(tx, player_id).await?;
    sqlx::query_scalar::<_, i64>(
        "INSERT INTO comms_queue
             (game_id, player_id, purpose, expires_at, channel, to_number, body, max_attempts)
         SELECT game_id, id, 'verify', code_expires_at, 'sms', phone_number, 'Phone verification', 3
         FROM players WHERE id = ? AND number_confirmed = 0
           AND game_id IN (SELECT id FROM game_sessions WHERE is_active = 1 AND status != 'completed')
         RETURNING id",
    )
    .bind(player_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(())
}

pub(crate) async fn cancel_verification_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    player_id: i64,
) -> Result<(), sqlx::Error> {
    // An in-flight command cannot be recalled, but its late failure must never requeue it.
    sqlx::query(
        "UPDATE comms_queue
         SET status = 'failed', last_error = ?
         WHERE player_id = ? AND purpose = 'verify' AND status IN ('pending', 'sending')",
    )
    .bind(CODE_NOT_NEEDED)
    .bind(player_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn run_worker(state: AppState, notify: Arc<Notify>) {
    let pool = &state.flow.pool;
    // Recover any items interrupted mid-flight by a server restart.
    while let Err(e) = sqlx::query(
        "UPDATE comms_queue SET status = 'pending', next_attempt_at = unixepoch() WHERE status = 'sending'",
    )
    .execute(pool)
    .await
    {
        eprintln!("CommsQueue recovery error: {e}");
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    loop {
        match process_next(&state).await {
            Ok(true) => continue, // Drain immediately if another item is due.
            Ok(false) => {}
            Err(e) => eprintln!("CommsQueue worker error: {e}"),
        }

        tokio::select! {
            _ = notify.notified() => {}
            _ = tokio::time::sleep(POLL_INTERVAL) => {}
        }
    }
}

/// Resolve the current code in the same statement that takes ownership of the job.
/// The phone and expiry identify the version issued under the resend cooldown.
/// Inactive games retain pending verification jobs until reactivation or expiry.
async fn claim_next(pool: &SqlitePool) -> Result<Option<Claimed>, sqlx::Error> {
    sqlx::query_as::<_, Claimed>(
        "UPDATE comms_queue
         SET status = 'sending'
         WHERE id = (
             SELECT q.id FROM comms_queue q
             WHERE q.status = 'pending' AND q.next_attempt_at <= unixepoch()
               AND (q.expires_at IS NULL OR q.expires_at > unixepoch())
               AND (q.purpose IS NOT 'verify' OR EXISTS (
                   SELECT 1 FROM players p
                   JOIN game_sessions g ON g.id = p.game_id AND g.is_active = 1 AND g.status != 'completed'
                   WHERE p.id = q.player_id AND p.game_id = q.game_id AND p.number_confirmed = 0
                     AND p.phone_number = q.to_number AND p.code_expires_at = q.expires_at
               ))
             -- One SIM does everything, so what a team is waiting on goes first:
             -- a notice that starts a deadline, then a sign-up code. Calls hold
             -- the line for minutes, so they wait for the texts.
             ORDER BY q.effect_id IS NULL, q.purpose IS NOT 'verify', q.channel = 'call', q.id
             LIMIT 1
         )
         RETURNING id, game_id, channel, to_number, purpose IS 'verify' AS is_verification,
                   CASE WHEN purpose = 'verify' THEN
                       'GPS Tag verification code: ' || (SELECT confirmation_code FROM players WHERE id = comms_queue.player_id)
                   ELSE body END AS body, fallback_sms, status,
                   attempts, max_attempts, created_at, sent_at, last_error, effect_id",
    )
    .fetch_optional(pool)
    .await
}

/// A job the worker has taken.
#[derive(sqlx::FromRow)]
struct Claimed {
    #[sqlx(flatten)]
    item: CommsItem,
    /// The deadline the message tells its team about.
    effect_id: Option<i64>,
}

async fn process_next(state: &AppState) -> Result<bool, sqlx::Error> {
    let (pool, cfg, boxes, events) = (&state.flow.pool, &state.server_config, &state.boxes, &state.flow.events);
    // Mark any expired pending messages as failed before claiming work.
    let expired_rows = sqlx::query(
        "UPDATE comms_queue
         SET status = 'failed', last_error = 'Message expired before dispatch'
         WHERE status = 'pending' AND expires_at IS NOT NULL AND expires_at <= unixepoch()",
    )
    .execute(pool)
    .await?
    .rows_affected();
    if expired_rows > 0 {
        events.emit_admins(ServerEvent::CommsChanged);
    }

    let Some(box_id) = boxes
        .list_boxes()
        .into_iter()
        .find(|b| b.online)
        .map(|b| b.box_id)
    else {
        return Ok(false);
    };

    let Some(Claimed { item, effect_id }) = claim_next(pool).await? else {
        return Ok(false);
    };

    events.emit_admins(ServerEvent::CommsChanged);

    let outcome = match item.channel {
        CommsChannel::Sms => {
            boxes
                .send_command(
                    &box_id,
                    BoxCommand::SendSms {
                        to: item.to_number.clone(),
                        text: item.body.clone(),
                    },
                    SMS_TIMEOUT,
                )
                .await
        }
        CommsChannel::Call => {
            let clip =
                audio::resolve_clip(&cfg.audio_dir, cfg.effective_box_base_url(), &item.body).await;
            match clip {
                Ok((clip_url, clip_sha256)) => {
                    boxes
                        .send_command(
                            &box_id,
                            BoxCommand::PlaceCall {
                                to: item.to_number.clone(),
                                clip_url,
                                clip_sha256,
                                ring_timeout_secs: DEFAULT_RING_TIMEOUT_SECS,
                            },
                            CALL_TIMEOUT,
                        )
                        .await
                }
                Err(e) => Err(e),
            }
        }
    };

    match outcome {
        Ok(ack) if ack.ok => {
            // The team has been told, so the deadline's clock starts in the
            // same commit: a restart can't leave it sent but never started.
            let now = unix_now();
            let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
            sqlx::query(
                "UPDATE comms_queue
                 SET status = 'sent', attempts = attempts + 1, sent_at = ?, last_error = NULL
                 WHERE id = ? AND status = 'sending'",
            )
            .bind(now)
            .bind(item.id)
            .execute(&mut *tx)
            .await?;
            let started = match (effect_id, item.game_id) {
                (Some(effect), Some(game)) => {
                    match cards::notice_tx(&mut tx, game, Notice::Delivered { effect }, now).await {
                        Ok(changes) => Some((game, changes)),
                        // The message still went: record it, or it's sent again.
                        Err(e) => {
                            eprintln!("CommsQueue couldn't start deadline {effect}: {e}");
                            None
                        }
                    }
                }
                _ => None,
            };
            tx.commit().await?;
            if let Some((game, changes)) = started {
                cards::publish_game(state, game, &changes);
            }
        }
        Ok(ack) => {
            let err_msg = ack
                .message
                .unwrap_or_else(|| "Box rejected command".to_string());
            mark_attempt_failed(pool, &item, effect_id, &err_msg).await?;
        }
        Err(err_msg) => {
            mark_attempt_failed(pool, &item, effect_id, &err_msg).await?;
        }
    }

    events.emit_admins(ServerEvent::CommsChanged);
    Ok(true)
}

async fn mark_attempt_failed(
    pool: &SqlitePool,
    item: &CommsItem,
    effect_id: Option<i64>,
    err_msg: &str,
) -> Result<(), sqlx::Error> {
    let next_attempts = item.attempts + 1;
    if next_attempts < item.max_attempts {
        let backoff = (15 * next_attempts).min(120);
        let next_at = unix_now() + backoff;
        sqlx::query(
            "UPDATE comms_queue
             SET status = 'pending', attempts = ?, next_attempt_at = ?, last_error = ?
             WHERE id = ? AND status = 'sending'",
        )
        .bind(next_attempts)
        .bind(next_at)
        .bind(err_msg)
        .bind(item.id)
        .execute(pool)
        .await?;
    } else {
        // Atomically mark failed and insert any fallback SMS (with unique parent_id) in one tx.
        let mut tx = pool.begin().await?;
        sqlx::query(
            "UPDATE comms_queue
             SET status = 'failed', attempts = ?, last_error = ?
             WHERE id = ? AND status = 'sending'",
        )
        .bind(next_attempts)
        .bind(err_msg)
        .bind(item.id)
        .execute(&mut *tx)
        .await?;

        if item.channel == CommsChannel::Call {
            if let Some(fallback) = item.fallback_sms.as_deref().filter(|s| !s.is_empty()) {
                sqlx::query(
                    "INSERT OR IGNORE INTO comms_queue (game_id, parent_id, channel, to_number, body, max_attempts, effect_id)
                     VALUES (?, ?, 'sms', ?, ?, 3, ?)",
                )
                .bind(item.game_id)
                .bind(item.id)
                .bind(&item.to_number)
                .bind(fallback)
                .bind(effect_id)
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn verification_fixture() -> CommsQueue {
        let pool = crate::server::test_pool().await;
        sqlx::query(
            "INSERT INTO game_sessions (id, game_name, is_active, spectator_code, claim_code)
                     VALUES (1, 'Game', 1, 'A', 'X')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO players (id, game_id, player_name, phone_number, pin, confirmation_code, code_expires_at)
                     VALUES (1, 1, 'Alex', '0412345678', 'hash', '000001', unixepoch()+900)")
            .execute(&pool).await.unwrap();
        let queue = CommsQueue {
            pool: pool.clone(),
            notify: Arc::new(Notify::new()),
            events: EventBus::new(),
        };
        let mut tx = pool.begin().await.unwrap();
        queue_verification_tx(&mut tx, 1).await.unwrap();
        tx.commit().await.unwrap();
        queue
    }

    #[tokio::test]
    async fn inactive_verification_waits_without_blocking_manual_messages() {
        let queue = verification_fixture().await;
        let pool = &queue.pool;
        sqlx::query("UPDATE game_sessions SET is_active = 0")
            .execute(pool)
            .await
            .unwrap();
        let sms_id = queue
            .enqueue_sms(None, "0412345678", "Manual")
            .await
            .unwrap();
        assert_eq!(claim_next(pool).await.unwrap().unwrap().item.id, sms_id);
        assert!(claim_next(pool).await.unwrap().is_none());

        sqlx::query("UPDATE game_sessions SET is_active = 1")
            .execute(pool)
            .await
            .unwrap();
        assert!(claim_next(pool).await.unwrap().unwrap().item.is_verification);
    }

    #[tokio::test]
    async fn completed_games_cannot_dispatch_or_queue_verification() {
        let queue = verification_fixture().await;
        let pool = &queue.pool;
        sqlx::query("UPDATE game_sessions SET status = 'completed'")
            .execute(pool)
            .await
            .unwrap();
        assert!(claim_next(pool).await.unwrap().is_none());
        let mut tx = pool.begin().await.unwrap();
        assert!(queue_verification_tx(&mut tx, 1).await.is_err());
    }

    #[tokio::test]
    async fn replaced_or_confirmed_codes_cannot_be_requeued_by_late_failures() {
        let queue = verification_fixture().await;
        let pool = queue.pool.clone();
        let first = claim_next(&pool).await.unwrap().unwrap().item;
        assert_eq!(first.body, "GPS Tag verification code: 000001");
        assert_eq!(
            queue.list_recent(1).await.unwrap()[0].item.body,
            "Phone verification"
        );
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("UPDATE players SET confirmation_code = '000002', phone_number = '0400000000', code_expires_at = code_expires_at + 31")
            .execute(&mut *tx).await.unwrap();
        queue_verification_tx(&mut tx, 1).await.unwrap();
        tx.commit().await.unwrap();
        mark_attempt_failed(&pool, &first, None, "timeout").await.unwrap();
        assert!(!queue.retry_item(first.id).await.unwrap());
        let second = claim_next(&pool).await.unwrap().unwrap().item;
        assert_eq!(second.to_number, "0400000000");
        assert_eq!(second.body, "GPS Tag verification code: 000002");
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("UPDATE players SET number_confirmed = 1")
            .execute(&mut *tx)
            .await
            .unwrap();
        cancel_verification_tx(&mut tx, 1).await.unwrap();
        tx.commit().await.unwrap();
        mark_attempt_failed(&pool, &second, None, "timeout")
            .await
            .unwrap();
        assert!(claim_next(&pool).await.unwrap().is_none());
        assert!(queue
            .list_recent(2)
            .await
            .unwrap()
            .iter()
            .all(|i| i.item.status == crate::models::CommsStatus::Failed));

        let id = queue
            .enqueue_sms(None, "0412345678", "Normal SMS")
            .await
            .unwrap();
        let ordinary = claim_next(&pool).await.unwrap().unwrap().item;
        assert_eq!(ordinary.body, "Normal SMS");
        assert!(!ordinary.is_verification);
        sqlx::query("UPDATE comms_queue SET status = 'failed' WHERE id = ?")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        assert!(queue.retry_item(id).await.unwrap());
    }

    #[tokio::test]
    async fn a_team_message_texts_each_confirmed_teammate() {
        let queue = verification_fixture().await;
        let pool = &queue.pool;
        for sql in [
            "INSERT INTO teams (id, game_id, team_name) VALUES (1, 1, 'Red'), (2, 1, 'Blue')",
            "UPDATE players SET team_id = 1, number_confirmed = 1",
            "INSERT INTO players (id, game_id, team_id, player_name, phone_number, pin, number_confirmed, confirmation_code)
             VALUES (2, 1, 1, 'Bea', '0400000002', 'hash', 1, '1'),
                    (3, 1, 1, 'Cal', '0400000003', 'hash', 0, '1'),
                    (4, 1, 2, 'Dee', '0400000004', 'hash', 1, '1')",
        ] {
            sqlx::query(sql).execute(pool).await.unwrap();
        }
        assert_eq!(queue.enqueue_team_sms(1, 1, "Meet at the bridge").await.unwrap(), 2);
        assert_eq!(queue.enqueue_team_sms(1, 2, "Hello Blue").await.unwrap(), 1);

        let red = queue.team_messages(1, 1).await.unwrap();
        assert_eq!(red.len(), 1);
        assert_eq!(red[0].body, "Meet at the bridge");
        let names: Vec<_> = red[0].recipients.iter().map(|r| r.player_name.as_str()).collect();
        assert_eq!(names, ["Alex", "Bea"]);
        assert!(red[0].recipients.iter().all(|r| r.status == CommsStatus::Pending));
        assert_eq!(queue.team_messages(1, 2).await.unwrap()[0].recipients.len(), 1);
    }

    #[tokio::test]
    async fn deadline_notices_and_codes_go_before_other_messages_and_calls() {
        let queue = verification_fixture().await;
        let pool = &queue.pool;
        for sql in [
            "DELETE FROM comms_queue",
            "INSERT INTO teams (id, game_id, team_name) VALUES (1, 1, 'Red')",
            "INSERT INTO players (id, game_id, team_id, player_name, phone_number, pin, number_confirmed, confirmation_code)
             VALUES (2, 1, 1, 'Bea', '0400000002', 'hash', 1, '')",
            "INSERT INTO timed_effects (id, game_id, kind, effect_type, label, duration_secs, remaining_secs)
             VALUES (9, 1, 'curse', 'deadline', 'Scrying', 180, 180)",
        ] {
            sqlx::query(sql).execute(pool).await.unwrap();
        }
        queue.enqueue_call(None, "0400000003", "hello.wav", None).await.unwrap();
        queue.enqueue_team_sms(1, 1, "Meet at the bridge").await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        queue_verification_tx(&mut tx, 1).await.unwrap();
        queue_team_tx(&mut tx, 1, 1, "card", Outgoing::Sms("Scrying: send a photo"), Some(9))
            .await
            .unwrap();
        tx.commit().await.unwrap();

        let mut order = Vec::new();
        while let Some(next) = claim_next(pool).await.unwrap() {
            order.push(next.item.body);
        }
        assert_eq!(
            order,
            ["Scrying: send a photo", "GPS Tag verification code: 000001", "Meet at the bridge", "hello.wav"]
        );
    }

    #[tokio::test]
    async fn a_missed_calls_fallback_text_still_starts_its_deadline() {
        let queue = verification_fixture().await;
        let pool = &queue.pool;
        for sql in [
            "INSERT INTO teams (id, game_id, team_name) VALUES (1, 1, 'Red')",
            "UPDATE players SET team_id = 1, number_confirmed = 1",
            "INSERT INTO timed_effects (id, game_id, kind, effect_type, label, duration_secs, remaining_secs)
             VALUES (9, 1, 'curse', 'deadline', 'Scrying', 180, 180)",
        ] {
            sqlx::query(sql).execute(pool).await.unwrap();
        }
        // The fixture's verification text is moot now the phone is confirmed.
        let call = Outgoing::Call {
            clip: "scrying.wav",
            fallback: Some("Scrying: send a photo"),
        };
        let mut conn = pool.acquire().await.unwrap();
        assert_eq!(queue_team_tx(&mut conn, 1, 1, "card", call, Some(9)).await.unwrap(), 1);
        drop(conn);
        let Claimed { item, effect_id } = claim_next(pool).await.unwrap().unwrap();
        assert_eq!(effect_id, Some(9));
        mark_attempt_failed(pool, &item, effect_id, "no answer").await.unwrap();
        let text = claim_next(pool).await.unwrap().unwrap();
        assert_eq!(text.item.body, "Scrying: send a photo");
        assert_eq!(text.effect_id, Some(9));
    }
}
