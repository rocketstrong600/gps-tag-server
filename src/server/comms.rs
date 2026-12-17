//! Durable outbound SMS & VoLTE voice-call queue drained over MQTT via the box SIM.
//!
//! Items are processed sequentially so the single cellular SIM voice channel never
//! collides with overlapping calls, with automatic retry backoff and optional SMS
//! fallback if a voice call goes unanswered or fails.

use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use box_proto::BoxCommand;
use sqlx::SqlitePool;
use tokio::sync::Notify;

use crate::{
    models::{CommsChannel, CommsItem, ServerEvent},
    server::{audio, config::ServerConfig, events::EventBus, mqtt::BoxManager},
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
    pub fn start(
        pool: SqlitePool,
        cfg: ServerConfig,
        boxes: BoxManager,
        events: EventBus,
    ) -> Self {
        let notify = Arc::new(Notify::new());
        let queue = Self {
            pool: pool.clone(),
            notify: notify.clone(),
            events: events.clone(),
        };

        tokio::spawn(run_worker(pool, cfg, boxes, events, notify));
        queue
    }

    /// Enqueue a player phone verification SMS, superseding any earlier pending verification SMS
    /// for the same player and attaching an expiry timestamp so stale codes are never sent (R7).
    pub async fn enqueue_verification_sms(
        &self,
        game_id: i64,
        player_id: i64,
        to_number: &str,
        text: &str,
        expires_at: i64,
    ) -> Result<i64, sqlx::Error> {
        sqlx::query(
            "UPDATE comms_queue
             SET status = 'failed', last_error = 'Superseded by newer verification code'
             WHERE player_id = ? AND purpose = 'verify' AND status = 'pending'",
        )
        .bind(player_id)
        .execute(&self.pool)
        .await?;

        let id: i64 = sqlx::query_scalar(
            "INSERT INTO comms_queue
                 (game_id, player_id, purpose, expires_at, channel, to_number, body, max_attempts)
             VALUES (?, ?, 'verify', ?, 'sms', ?, ?, 3)
             RETURNING id",
        )
        .bind(game_id)
        .bind(player_id)
        .bind(expires_at)
        .bind(to_number.trim())
        .bind(text)
        .fetch_one(&self.pool)
        .await?;

        self.notify.notify_one();
        self.events.emit_admins(ServerEvent::BoxUpdated {
            box_id: "comms".to_string(),
        });
        Ok(id)
    }

    /// Cancel any pending verification SMS for a player (e.g. after confirmation or kick) (R7).
    pub async fn cancel_player_verification_sms(&self, player_id: i64) {
        let _ = sqlx::query(
            "UPDATE comms_queue
             SET status = 'failed', last_error = 'Verification no longer needed'
             WHERE player_id = ? AND purpose = 'verify' AND status = 'pending'",
        )
        .bind(player_id)
        .execute(&self.pool)
        .await;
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

        self.notify.notify_one();
        self.events.emit_admins(ServerEvent::BoxUpdated {
            box_id: "comms".to_string(),
        });
        Ok(id)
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

        self.notify.notify_one();
        self.events.emit_admins(ServerEvent::BoxUpdated {
            box_id: "comms".to_string(),
        });
        Ok(id)
    }

    pub async fn retry_item(&self, id: i64) -> Result<bool, sqlx::Error> {
        let rows = sqlx::query(
            "UPDATE comms_queue
             SET status = 'pending', attempts = 0, next_attempt_at = unixepoch(), last_error = NULL
             WHERE id = ? AND status = 'failed'",
        )
        .bind(id)
        .execute(&self.pool)
        .await?
        .rows_affected();

        if rows > 0 {
            self.notify.notify_one();
            self.events.emit_admins(ServerEvent::BoxUpdated {
                box_id: "comms".to_string(),
            });
        }
        Ok(rows > 0)
    }

    pub async fn list_recent(&self, limit: i64) -> Result<Vec<CommsItem>, sqlx::Error> {
        sqlx::query_as::<_, CommsItem>(
            "SELECT id, game_id, channel, to_number, body, fallback_sms, status,
                    attempts, max_attempts, created_at, sent_at, last_error
             FROM comms_queue
             ORDER BY id DESC
             LIMIT ?",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await
    }
}

async fn run_worker(
    pool: SqlitePool,
    cfg: ServerConfig,
    boxes: BoxManager,
    events: EventBus,
    notify: Arc<Notify>,
) {
    // Recover any items interrupted mid-flight by a server restart.
    let _ = sqlx::query(
        "UPDATE comms_queue SET status = 'pending', next_attempt_at = unixepoch() WHERE status = 'sending'",
    )
    .execute(&pool)
    .await;

    loop {
        match process_next(&pool, &cfg, &boxes, &events).await {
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

async fn process_next(
    pool: &SqlitePool,
    cfg: &ServerConfig,
    boxes: &BoxManager,
    events: &EventBus,
) -> Result<bool, sqlx::Error> {
    let Some(box_id) = boxes
        .list_boxes()
        .into_iter()
        .find(|b| b.online)
        .map(|b| b.box_id)
    else {
        return Ok(false);
    };

    // Mark any expired pending messages as failed before claiming work (R7).
    let expired_rows = sqlx::query(
        "UPDATE comms_queue
         SET status = 'failed', last_error = 'Message expired before dispatch'
         WHERE status = 'pending' AND expires_at IS NOT NULL AND expires_at <= unixepoch()",
    )
    .execute(pool)
    .await?
    .rows_affected();
    if expired_rows > 0 {
        events.emit_admins(ServerEvent::BoxUpdated {
            box_id: "comms".to_string(),
        });
    }

    // Atomically claim the oldest due pending item in a single UPDATE ... RETURNING.
    let item: Option<CommsItem> = sqlx::query_as::<_, CommsItem>(
        "UPDATE comms_queue
         SET status = 'sending'
         WHERE id = (
             SELECT id
             FROM comms_queue
             WHERE status = 'pending'
               AND next_attempt_at <= unixepoch()
               AND (expires_at IS NULL OR expires_at > unixepoch())
             ORDER BY id ASC
             LIMIT 1
         )
         RETURNING id, game_id, channel, to_number, body, fallback_sms, status,
                   attempts, max_attempts, created_at, sent_at, last_error",
    )
    .fetch_optional(pool)
    .await?;

    let Some(item) = item else {
        return Ok(false);
    };

    events.emit_admins(ServerEvent::BoxUpdated {
        box_id: "comms".to_string(),
    });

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
        CommsChannel::Call => match audio::resolve_clip(
            &cfg.audio_dir,
            cfg.effective_box_base_url(),
            &item.body,
        ) {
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
        },
    };

    match outcome {
        Ok(ack) if ack.ok => {
            sqlx::query(
                "UPDATE comms_queue
                 SET status = 'sent', attempts = attempts + 1, sent_at = unixepoch(), last_error = NULL
                 WHERE id = ?",
            )
            .bind(item.id)
            .execute(pool)
            .await?;
        }
        Ok(ack) => {
            let err_msg = ack
                .message
                .unwrap_or_else(|| "Box rejected command".to_string());
            mark_attempt_failed(pool, &item, &err_msg).await?;
        }
        Err(err_msg) => {
            mark_attempt_failed(pool, &item, &err_msg).await?;
        }
    }

    events.emit_admins(ServerEvent::BoxUpdated {
        box_id: "comms".to_string(),
    });
    Ok(true)
}

async fn mark_attempt_failed(
    pool: &SqlitePool,
    item: &CommsItem,
    err_msg: &str,
) -> Result<(), sqlx::Error> {
    let next_attempts = item.attempts + 1;
    if next_attempts < item.max_attempts {
        let backoff = (15 * next_attempts).min(120);
        let next_at = unix_now() + backoff;
        sqlx::query(
            "UPDATE comms_queue
             SET status = 'pending', attempts = ?, next_attempt_at = ?, last_error = ?
             WHERE id = ?",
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
             WHERE id = ?",
        )
        .bind(next_attempts)
        .bind(err_msg)
        .bind(item.id)
        .execute(&mut *tx)
        .await?;

        if item.channel == CommsChannel::Call {
            if let Some(fallback) = item.fallback_sms.as_deref().filter(|s| !s.is_empty()) {
                sqlx::query(
                    "INSERT OR IGNORE INTO comms_queue (game_id, parent_id, channel, to_number, body, max_attempts)
                     VALUES (?, ?, 'sms', ?, ?, 3)",
                )
                .bind(item.game_id)
                .bind(item.id)
                .bind(&item.to_number)
                .bind(fallback)
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
    }
    Ok(())
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}
