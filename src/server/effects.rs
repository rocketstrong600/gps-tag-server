use std::{collections::HashMap, sync::Arc, time::Duration};

use leptos::prelude::ServerFnError;
use rand::{rngs::StdRng, SeedableRng};
use tokio::sync::Notify;

use crate::{
    models::{TimedEffectKind, TimedEffectStatus, TimedEffectView},
    server::{
        cards::{self, BoxOp, Changes},
        state::AppState,
        unix_now,
    },
};

#[derive(Clone, Debug, Default)]
pub struct EffectsManager {
    notify: Arc<Notify>,
}

impl EffectsManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Start the single event-driven expiry scheduler for `timed_effects`.
    /// Call once, after the state is built. It sleeps until the next deadline
    /// in SQLite (`started_at + remaining_secs`), or until woken, so it does
    /// no polling when idle and catches up after a restart. Each expiry runs
    /// its card's hooks, so it goes through the card engine.
    pub fn start(&self, state: AppState) {
        let wake = self.notify.clone();
        tokio::spawn(async move {
            loop {
                if let Err(e) = expire_due_effects(&state, unix_now()).await {
                    eprintln!("EffectsManager expiry sweep failed: {e}");
                }
                // An effect waiting for its notice has no clock yet, and a
                // deadline whose proof is being decided waits for the verdict.
                let next = cards::next_due(&state.pool).await;
                match next {
                    Ok(Some(deadline)) => {
                        let wait_secs = (deadline - unix_now()).max(1) as u64;
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_secs(wait_secs)) => {}
                            _ = wake.notified() => {}
                        }
                    }
                    Ok(None) => wake.notified().await,
                    Err(e) => {
                        eprintln!("EffectsManager next-deadline query failed: {e} (retrying in 2s)");
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                            _ = wake.notified() => {}
                        }
                    }
                }
            }
        });
    }

    /// Wake the scheduler immediately after any effect insert, pause, resume, or cancellation.
    pub fn notify(&self) {
        self.notify.notify_one();
    }
}

/// Expire every running effect whose deadline has passed at `now`, one game
/// per transaction, and tell each game what changed. A game that fails is
/// tried again on the next sweep, without holding up the rest.
async fn expire_due_effects(state: &AppState, now: i64) -> Result<(), ServerFnError> {
    for game in cards::games_due(&state.pool, now).await? {
        match expire_due_in(state, game, now).await {
            Ok(changes) => cards::publish_game(state, game, &changes),
            Err(e) => eprintln!("EffectsManager couldn't expire effects in game {game}: {e}"),
        }
    }
    Ok(())
}

async fn expire_due_in(state: &AppState, game: i64, now: i64) -> Result<Changes, ServerFnError> {
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    let changes = expire_due_game_effects_tx(&mut tx, game, now).await?;
    tx.commit().await?;
    Ok(changes)
}

/// Settle any running effects in `game_id` whose deadline has already elapsed
/// at `now` (R9), running their hooks. Publish the changes after commit.
pub async fn expire_due_game_effects_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game_id: i64,
    now: i64,
) -> Result<Changes, ServerFnError> {
    cards::expire_due(tx, &mut StdRng::from_os_rng(), game_id, now).await
}

/// Bank elapsed seconds into `remaining_secs` and freeze all active effects in `game_id`.
/// Any effect already due at `now` is settled to `'expired'` first so it never freezes at 0s (R9).
pub async fn pause_game_effects_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game_id: i64,
    now: i64,
) -> Result<Changes, ServerFnError> {
    let mut changes = expire_due_game_effects_tx(tx, game_id, now).await?;
    let res = sqlx::query(
        "UPDATE timed_effects
         SET remaining_secs = MAX(0, remaining_secs - MAX(0, ? - started_at)),
             started_at = NULL
         WHERE game_id = ? AND status = 'active' AND started_at IS NOT NULL",
    )
    .bind(now)
    .bind(game_id)
    .execute(&mut **tx)
    .await?;
    changes.effects |= res.rows_affected() > 0;
    // Nothing counts while paused, so The Box stops enforcing too.
    changes.boxes.push(BoxOp::Resync);
    Ok(changes)
}

/// Resume all frozen active effects in `game_id` by anchoring `started_at = now`,
/// and give The Box back its curses with the time they have left.
pub async fn resume_game_effects_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game_id: i64,
    now: i64,
) -> Result<Changes, ServerFnError> {
    // A clip's upload grace or an appeal window stopped with the game, so it
    // gets back the time the pause took.
    sqlx::query(
        "UPDATE timed_effects SET hold_until = hold_until + ?1 - (SELECT max(ended_at) FROM box_holds
             WHERE game_id = ?2 AND end_reason = 'paused')
         WHERE game_id = ?2 AND status = 'active' AND hold_until > (SELECT max(ended_at) FROM box_holds
             WHERE game_id = ?2 AND end_reason = 'paused')",
    )
    .bind(now)
    .bind(game_id)
    .execute(&mut **tx)
    .await?;
    let res = sqlx::query(
        "UPDATE timed_effects
         SET started_at = ?
         WHERE game_id = ? AND status = 'active' AND started_at IS NULL AND duration_secs > 0
           AND NOT awaiting_notice",
    )
    .bind(now)
    .bind(game_id)
    .execute(&mut **tx)
    .await?;
    Ok(Changes {
        effects: res.rows_affected() > 0,
        boxes: vec![BoxOp::Resync],
        ..Changes::default()
    })
}

/// Cancel all remaining active effects when a game completes (settling already-due ones first).
pub async fn cancel_game_effects_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game_id: i64,
    now: i64,
) -> Result<Changes, ServerFnError> {
    let mut changes = expire_due_game_effects_tx(tx, game_id, now).await?;
    let res = sqlx::query(
        "UPDATE timed_effects
         SET remaining_secs = CASE
                 WHEN started_at IS NOT NULL THEN MAX(0, remaining_secs - MAX(0, ? - started_at))
                 ELSE remaining_secs
             END,
             started_at = NULL,
             awaiting_notice = 0,
             status = 'cancelled',
             ended_at = ?
         WHERE game_id = ? AND status = 'active'",
    )
    .bind(now)
    .bind(now)
    .bind(game_id)
    .execute(&mut **tx)
    .await?;
    changes.effects |= res.rows_affected() > 0;
    changes.boxes.push(BoxOp::Resync);
    Ok(changes)
}

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct TimedEffectRow {
    pub id: i64,
    pub game_id: i64,
    pub kind: TimedEffectKind,
    pub effect_type: String,
    pub label: String,
    pub instructions: Option<String>,
    pub consequence: Option<String>,
    pub channel_key: Option<String>,
    pub target_team_id: Option<i64>,
    pub source_team_id: Option<i64>,
    pub duration_secs: i64,
    pub remaining_secs: i64,
    pub started_at: Option<i64>,
    pub status: TimedEffectStatus,
    pub created_at: i64,
    pub ended_at: Option<i64>,
    pub card_team_id: Option<i64>,
}

/// Who is viewing the active effects / game log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectViewer {
    Admin,
    Spectator,
    Player { team_id: Option<i64> },
    PublicCompleted,
}

/// Whether `viewer` may see effect `row` at all. A *Projection* or *Decoy*
/// is the Hunted's secret for the whole game: knowing where the signature
/// was moved to tells a Hunter where The Box really was. Only its team and
/// the Gamemasters see it until the game is over.
pub fn effect_hidden(row: &TimedEffectRow, viewer: EffectViewer) -> bool {
    let spoof = matches!(row.effect_type.as_str(), "box_projection" | "box_decoy");
    spoof
        && match viewer {
            EffectViewer::Admin | EffectViewer::PublicCompleted => false,
            EffectViewer::Spectator => true,
            EffectViewer::Player { team_id } => team_id.is_none() || team_id != row.target_team_id,
        }
}

/// Project a raw `timed_effects` row into a viewer-safe `TimedEffectView`.
///
/// Enforces **Curse Anonymity Until Expiry**:
/// - While `kind == Curse && status == Active`:
///   - `Admin`: sees full curse identity and caster.
///   - `Caster` (`viewer_team_id == source_team_id`): sees full curse identity and caster.
///   - `Target` (`viewer_team_id == target_team_id`): sees curse identity, **caster is redacted**.
///   - Everyone else (other player teams & spectators): **both curse identity and caster are redacted**
///     (they only see that the target has an active curse, plus channel/timer).
/// - Once `status != Active` (`Expired`, `Violated`, `Cancelled`): full curse identity & caster are revealed.
pub fn project_effect_view(
    row: &TimedEffectRow,
    team_names: &HashMap<i64, String>,
    viewer: EffectViewer,
) -> TimedEffectView {
    let target_team_name = row
        .target_team_id
        .and_then(|id| team_names.get(&id).cloned());
    let raw_source_name = row
        .source_team_id
        .and_then(|id| team_names.get(&id).cloned());

    let is_active_curse =
        row.kind == TimedEffectKind::Curse && row.status == TimedEffectStatus::Active;

    let (redact_identity, redact_caster) = if !is_active_curse {
        (false, false)
    } else {
        match viewer {
            EffectViewer::Admin | EffectViewer::PublicCompleted => (false, false),
            EffectViewer::Spectator => (true, true),
            EffectViewer::Player { team_id } => {
                let is_caster = team_id.is_some() && team_id == row.source_team_id;
                let is_target = team_id.is_some() && team_id == row.target_team_id;
                if is_caster {
                    (false, false)
                } else if is_target {
                    (false, true)
                } else {
                    (true, true)
                }
            }
        }
    };

    TimedEffectView {
        id: row.id,
        game_id: row.game_id,
        kind: row.kind,
        effect_type: if redact_identity {
            "active_curse".to_string()
        } else {
            row.effect_type.clone()
        },
        label: if redact_identity {
            "Active Curse".to_string()
        } else {
            row.label.clone()
        },
        instructions: if redact_identity {
            None
        } else {
            row.instructions.clone()
        },
        consequence: if redact_identity {
            None
        } else {
            row.consequence.clone()
        },
        channel_key: row.channel_key.clone(),
        target_team_id: row.target_team_id,
        target_team_name,
        source_team_id: if redact_caster {
            None
        } else {
            row.source_team_id
        },
        source_team_name: if redact_caster {
            row.source_team_id.map(|_| "Anonymous".to_string())
        } else {
            raw_source_name
        },
        duration_secs: row.duration_secs,
        remaining_secs: row.remaining_secs,
        started_at: row.started_at,
        status: row.status,
        created_at: row.created_at,
        ended_at: row.ended_at,
        is_identity_redacted: redact_identity,
        is_caster_redacted: redact_caster,
        on_card: matches!(viewer, EffectViewer::Player { team_id: Some(id) } if row.card_team_id == Some(id)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    /// Expire what's due at `now`, as the scheduler does, and say in which games.
    async fn expire_due_effects(pool: &sqlx::SqlitePool, now: i64) -> Result<Vec<i64>, ServerFnError> {
        let games = cards::games_due(pool, now).await?;
        for &game in &games {
            let mut tx = pool.begin().await?;
            expire_due_game_effects_tx(&mut tx, game, now).await?;
            tx.commit().await?;
        }
        Ok(games)
    }

    #[test]
    fn a_spoof_is_only_seen_by_its_team_until_the_game_is_over() {
        let mut row = sample_curse_row(TimedEffectStatus::Expired);
        row.kind = TimedEffectKind::Powerup;
        row.effect_type = "box_projection".into();
        let player = |team| EffectViewer::Player { team_id: Some(team) };
        assert!(!effect_hidden(&row, player(100)));
        assert!(effect_hidden(&row, player(200)));
        assert!(effect_hidden(&row, EffectViewer::Spectator));
        assert!(!effect_hidden(&row, EffectViewer::Admin));
        assert!(!effect_hidden(&row, EffectViewer::PublicCompleted));
    }

    #[test]
    fn a_seal_only_replaces_the_hud_notice_for_the_card_holder() {
        let mut row = sample_curse_row(TimedEffectStatus::Active);
        row.card_team_id = Some(30);
        let view = |id| {
            project_effect_view(
                &row,
                &HashMap::new(),
                EffectViewer::Player { team_id: Some(id) },
            )
        };
        assert!(view(30).on_card);
        assert!(!view(40).on_card);
    }

    fn sample_curse_row(status: TimedEffectStatus) -> TimedEffectRow {
        TimedEffectRow {
            id: 1,
            game_id: 10,
            kind: TimedEffectKind::Curse,
            effect_type: "box_fragile".to_string(),
            label: "Fragile Box".to_string(),
            instructions: Some("Walk only".into()),
            consequence: Some("Lose 60 seconds".into()),
            channel_key: Some("box_movement".to_string()),
            target_team_id: Some(100),
            source_team_id: Some(200),
            duration_secs: 300,
            remaining_secs: 250,
            started_at: Some(1000),
            status,
            created_at: 950,
            ended_at: (status != TimedEffectStatus::Active).then_some(1250),
            card_team_id: None,
        }
    }

    #[test]
    fn curse_anonymity_redacts_until_expiry() {
        let mut names = HashMap::new();
        names.insert(100, "Red".to_string());
        names.insert(200, "Blue".to_string());
        names.insert(300, "Green".to_string());

        let active = sample_curse_row(TimedEffectStatus::Active);

        // Admin sees everything
        let admin_view = project_effect_view(&active, &names, EffectViewer::Admin);
        assert_eq!(admin_view.label, "Fragile Box");
        assert_eq!(admin_view.source_team_id, Some(200));
        assert!(!admin_view.is_identity_redacted);
        assert!(!admin_view.is_caster_redacted);

        // Caster (Blue = 200) sees everything
        let caster_view =
            project_effect_view(&active, &names, EffectViewer::Player { team_id: Some(200) });
        assert_eq!(caster_view.label, "Fragile Box");
        assert_eq!(caster_view.source_team_id, Some(200));
        assert!(!caster_view.is_identity_redacted);
        assert!(!caster_view.is_caster_redacted);

        // Cursed Target (Red = 100) sees what curse it is, but NOT who cast it
        let target_view =
            project_effect_view(&active, &names, EffectViewer::Player { team_id: Some(100) });
        assert_eq!(target_view.label, "Fragile Box");
        assert_eq!(target_view.source_team_id, None);
        assert_eq!(target_view.source_team_name.as_deref(), Some("Anonymous"));
        assert!(!target_view.is_identity_redacted);
        assert!(target_view.is_caster_redacted);

        // Other Team (Green = 300) sees only that Red is cursed — neither identity nor caster
        let other_view =
            project_effect_view(&active, &names, EffectViewer::Player { team_id: Some(300) });
        assert_eq!(other_view.label, "Active Curse");
        assert_eq!(other_view.effect_type, "active_curse");
        assert_eq!(other_view.source_team_id, None);
        assert_eq!(other_view.instructions, None);
        assert_eq!(other_view.consequence, None);
        assert_eq!(target_view.instructions, active.instructions);
        assert_eq!(target_view.consequence, active.consequence);
        assert!(other_view.is_identity_redacted);
        assert!(other_view.is_caster_redacted);

        // Once expired, everyone sees both curse identity and caster
        let expired = sample_curse_row(TimedEffectStatus::Expired);
        let expired_other = project_effect_view(
            &expired,
            &names,
            EffectViewer::Player { team_id: Some(300) },
        );
        assert_eq!(expired_other.label, "Fragile Box");
        assert_eq!(expired_other.source_team_id, Some(200));
        assert_eq!(expired_other.source_team_name.as_deref(), Some("Blue"));
        assert!(!expired_other.is_identity_redacted);
        assert!(!expired_other.is_caster_redacted);
    }

    #[tokio::test]
    async fn pause_resume_and_expire_timed_effects() {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();

        sqlx::query(
            "INSERT INTO game_sessions (id, game_name, is_active, status, spectator_code, claim_code)
             VALUES (1, 'Test', 1, 'running', 'SPEC1234', 'CLAIM12345')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO teams (id, game_id, team_name) VALUES (1, 1, 'Red')")
            .execute(&pool)
            .await
            .unwrap();

        // Start a 100s curse at t = 1000
        sqlx::query(
            "INSERT INTO timed_effects
                 (id, game_id, kind, effect_type, label, target_team_id, duration_secs, remaining_secs, started_at, status, created_at)
             VALUES (1, 1, 'curse', 'box_fragile', 'Fragile Box', 1, 100, 100, 1000, 'active', 1000)",
        )
        .execute(&pool)
        .await
        .unwrap();

        // Pause at t = 1040 -> 60s remaining, started_at = NULL
        let mut tx = pool.begin().await.unwrap();
        pause_game_effects_tx(&mut tx, 1, 1040).await.unwrap();
        tx.commit().await.unwrap();

        // Even if wall clock jumps to t = 2000 while paused, it must NOT expire!
        let affected = expire_due_effects(&pool, 2000).await.unwrap();
        assert!(affected.is_empty());

        // Resume at t = 2000 -> deadline becomes 2060
        let mut tx = pool.begin().await.unwrap();
        resume_game_effects_tx(&mut tx, 1, 2000).await.unwrap();
        tx.commit().await.unwrap();

        assert!(expire_due_effects(&pool, 2059).await.unwrap().is_empty());
        assert_eq!(expire_due_effects(&pool, 2060).await.unwrap(), vec![1]);

        let (status, remaining, ended_at): (TimedEffectStatus, i64, Option<i64>) = sqlx::query_as(
            "SELECT status, remaining_secs, ended_at FROM timed_effects WHERE id = 1",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(status, TimedEffectStatus::Expired);
        assert_eq!(remaining, 0);
        assert_eq!(ended_at, Some(2060));
    }

    #[tokio::test]
    async fn pause_at_exact_expiry_settles_due_effect_instead_of_freezing_at_zero() {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();

        sqlx::query(
            "INSERT INTO game_sessions (id, game_name, is_active, status, spectator_code, claim_code)
             VALUES (1, 'Edge', 1, 'running', 'SPEC9999', 'CLAIM99999')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO timed_effects
                 (id, game_id, kind, effect_type, label, duration_secs, remaining_secs, started_at, status, created_at)
             VALUES (1, 1, 'curse', 'speed_limit', 'Speed Limit', 30, 30, 100, 'active', 100)",
        )
        .execute(&pool)
        .await
        .unwrap();

        // Pause right at t = 130 (R9): must settle to expired with ended_at = 130, NOT stay active with 0s!
        let mut tx = pool.begin().await.unwrap();
        pause_game_effects_tx(&mut tx, 1, 130).await.unwrap();
        tx.commit().await.unwrap();

        let (status, remaining, ended_at): (TimedEffectStatus, i64, Option<i64>) = sqlx::query_as(
            "SELECT status, remaining_secs, ended_at FROM timed_effects WHERE id = 1",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(status, TimedEffectStatus::Expired);
        assert_eq!(remaining, 0);
        assert_eq!(ended_at, Some(130));
    }
}
