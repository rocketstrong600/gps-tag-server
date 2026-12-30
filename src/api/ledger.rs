use leptos::prelude::*;

use crate::models::{ClaimPageState, LedgerAdjustment, LedgerCurrency, Scoreboard, ViewerMode};

#[cfg(feature = "ssr")]
use rand::{rngs::StdRng, SeedableRng};
#[cfg(feature = "ssr")]
use std::collections::HashMap;

#[cfg(feature = "ssr")]
use crate::{
    api::{
        auth::{active_player_on, require_admin},
        boxes, db,
        effects::game_view,
        events,
    },
    models::{
        BoxHold, FlowEvent, GameStatus, HoldEndReason, HoldStartReason, LedgerSourceType,
        ServerEvent, Team, TeamScore,
    },
    server::{
        games::{active_game_on, generate_claim_code},
        ledger::{
            close_open_hold_tx, ensure_holder_tx, immunity_secs, open_hold_tx, record_ledger_tx, record_time_delta_tx,
            remaining_immunity_secs,
        },
        unix_now,
    },
};

/// Get per-team hold totals, economy balances, active curse counts, and hold history.
/// Accessible to Gamemasters, verified players in the game, authorized spectators, or anyone once Completed.
#[server]
pub async fn get_scoreboard(
    game_id: i64,
    viewer_mode: ViewerMode,
    spectator_code: Option<String>,
) -> Result<Scoreboard, ServerFnError> {
    use crate::server::effects::EffectViewer;
    let mut tx = db()?.begin().await?;
    let (game, viewer) =
        game_view(&mut tx, game_id, viewer_mode, spectator_code.as_deref()).await?;
    let (can_see_all_cash, viewer_team_id) = match viewer {
        EffectViewer::Player { team_id } => (false, team_id),
        _ => (true, None),
    };
    let now = unix_now();

    let teams: Vec<Team> = sqlx::query_as(
        "SELECT id, game_id, team_name
         FROM teams
         WHERE game_id = ?
         ORDER BY id ASC",
    )
    .bind(game_id)
    .fetch_all(&mut *tx)
    .await?;

    let history: Vec<BoxHold> = sqlx::query_as(
        "SELECT id, game_id, team_id, started_at, ended_at, start_reason, end_reason
         FROM box_holds
         WHERE game_id = ?
         ORDER BY started_at DESC, id DESC",
    )
    .bind(game_id)
    .fetch_all(&mut *tx)
    .await?;

    let ledger_totals: Vec<(i64, LedgerCurrency, i64)> = sqlx::query_as(
        "SELECT team_id, currency, COALESCE(SUM(delta), 0)
         FROM team_ledger
         WHERE game_id = ?
         GROUP BY team_id, currency",
    )
    .bind(game_id)
    .fetch_all(&mut *tx)
    .await?;

    let mut cash_by_team: HashMap<i64, i64> = HashMap::new();
    let mut bonus_secs_by_team: HashMap<i64, i64> = HashMap::new();
    for (tid, currency, sum) in ledger_totals {
        match currency {
            LedgerCurrency::Cash => {
                cash_by_team.insert(tid, sum);
            }
            LedgerCurrency::Score => {
                bonus_secs_by_team.insert(tid, sum);
            }
        }
    }

    let active_curses: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT target_team_id, COUNT(*)
         FROM timed_effects
         WHERE game_id = ? AND kind = 'curse' AND status = 'active' AND target_team_id IS NOT NULL
         GROUP BY target_team_id",
    )
    .bind(game_id)
    .fetch_all(&mut *tx)
    .await?;
    let immunity_remaining_secs = immunity_secs(&mut tx, &game, now).await?;
    tx.commit().await?;
    let curse_count_by_team: HashMap<i64, i64> = active_curses.into_iter().collect();

    let mut team_scores: Vec<TeamScore> = teams
        .into_iter()
        .map(|team| {
            let mut banked_secs = 0i64;
            let mut holding_since = None;
            let mut hold_count = 0i64;

            for hold in history.iter().filter(|h| h.team_id == team.id) {
                if hold.start_reason != HoldStartReason::Resume {
                    hold_count += 1;
                }
                match hold.ended_at {
                    Some(end) => banked_secs += (end - hold.started_at).max(0),
                    None => holding_since = Some(hold.started_at),
                }
            }

            let bonus_secs = *bonus_secs_by_team.get(&team.id).unwrap_or(&0);
            let cash = if can_see_all_cash || viewer_team_id == Some(team.id) {
                Some(*cash_by_team.get(&team.id).unwrap_or(&0))
            } else {
                None
            };
            let active_curse_count = *curse_count_by_team.get(&team.id).unwrap_or(&0);

            TeamScore {
                team_id: team.id,
                team_name: team.team_name,
                banked_secs,
                holding_since,
                bonus_secs,
                cash,
                active_curse_count,
                is_hunted: game.hunted_team_id == Some(team.id),
                hold_count,
            }
        })
        .collect();

    team_scores.sort_by_key(|team| (std::cmp::Reverse(team.total_secs(now)), team.team_id));

    Ok(Scoreboard {
        immunity_remaining_secs,
        game_id: game.id,
        status: game.status,
        hunted_team_id: game.hunted_team_id,
        server_now: now,
        teams: team_scores,
        history,
    })
}

/// Gamemaster manual cash or points adjustment for a team.
#[server]
pub async fn admin_adjust_team_ledger(
    game_id: i64,
    team_id: i64,
    currency: LedgerCurrency,
    delta: i64,
    reason: String,
) -> Result<LedgerAdjustment, ServerFnError> {
    require_admin().await?;
    if delta == 0 {
        return Err(ServerFnError::new("Adjustment amount must be non-zero"));
    }
    let clean_reason = reason.trim();
    if clean_reason.is_empty() {
        return Err(ServerFnError::new(
            "Enter a short reason for the adjustment",
        ));
    }

    let pool = db()?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    let valid_team: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM teams WHERE id = ? AND game_id = ?)")
            .bind(team_id)
            .bind(game_id)
            .fetch_one(&mut *tx)
            .await?;
    if !valid_team {
        return Err(ServerFnError::new("Team does not belong to this game"));
    }

    let now = unix_now();
    let adjustment = match currency {
        LedgerCurrency::Score => {
            record_time_delta_tx(
                &mut tx,
                game_id,
                team_id,
                delta,
                clean_reason,
                LedgerSourceType::Admin,
                None,
                now,
            )
            .await?
        }
        LedgerCurrency::Cash => {
            record_ledger_tx(
                &mut tx,
                game_id,
                team_id,
                currency,
                delta,
                clean_reason,
                LedgerSourceType::Admin,
                None,
                now,
            )
            .await?;
            LedgerAdjustment {
                currency,
                requested: delta,
                applied: delta,
            }
        }
    };

    tx.commit().await?;

    let bus = events()?;
    bus.emit_game(game_id, FlowEvent::ScoresChanged { game_id });
    Ok(adjustment)
}

/// Inspect whether the current browser/player can claim The Box using a rolling NFC `code`.
#[server]
pub async fn get_claim_page_state(code: String) -> Result<ClaimPageState, ServerFnError> {
    let normalized = code.trim().to_ascii_uppercase();
    let mut tx = db()?.begin().await?;
    let Some(game) = active_game_on(&mut *tx).await? else {
        return Ok(ClaimPageState::InvalidOrExpired);
    };

    let active_code: String =
        sqlx::query_scalar("SELECT claim_code FROM game_sessions WHERE id = ? LIMIT 1")
            .bind(game.id)
            .fetch_one(&mut *tx)
            .await?;

    if normalized.is_empty() || active_code != normalized {
        return Ok(ClaimPageState::InvalidOrExpired);
    }

    if game.status != GameStatus::Running {
        return Ok(ClaimPageState::GameNotRunning {
            game_name: game.game_name.clone(),
            status: game.status,
        });
    }

    let Some(player) = active_player_on(&mut *tx).await? else {
        return Ok(ClaimPageState::NeedLogin {
            game_name: game.game_name.clone(),
        });
    };

    if !player.number_confirmed {
        return Ok(ClaimPageState::NeedPhoneConfirm);
    }

    let Some(team_id) = player.team_id else {
        return Ok(ClaimPageState::NotOnTeam);
    };

    let team_name: String = sqlx::query_scalar("SELECT team_name FROM teams WHERE id = ? LIMIT 1")
        .bind(team_id)
        .fetch_one(&mut *tx)
        .await?;

    if game.hunted_team_id == Some(team_id) {
        return Ok(ClaimPageState::AlreadyHunted { team_name });
    }
    if let Some(lock) = crate::server::cards::open_lock(&mut tx, game.id, team_id).await? {
        return Ok(ClaimPageState::ChallengeLocked {
            card: match lock {
                crate::server::cards::Lock::Pending => None,
                crate::server::cards::Lock::Picked(id) => Some(id),
            },
            reason: None,
            destination: None,
        });
    }

    let server_now = unix_now();
    if let Some((card, label)) = crate::server::cards::claim_block(&mut tx, game.id, team_id).await? {
        let destination = match card {
            Some(instance_id) => claim_block_destination(&mut tx, game.id, instance_id).await?,
            None => None,
        };
        return Ok(ClaimPageState::ChallengeLocked {
            card,
            reason: Some(label),
            destination,
        });
    }
    let remaining =
        remaining_immunity_secs(&mut *tx, game.id, game.tag_immunity_secs, server_now).await?;
    if remaining > 0 {
        return Ok(ClaimPageState::ImmunityActive {
            server_now,
            remaining_secs: remaining,
        });
    }

    Ok(ClaimPageState::ReadyToClaim {
        game_name: game.game.game_name,
        team_name,
        code: normalized,
    })
}

/// Concise destination summary (`"Harbour · 30 m"`) for a claim-blocking card
/// that asks the team to visit a GPS spot.
#[cfg(feature = "ssr")]
async fn claim_block_destination(
    conn: &mut sqlx::SqliteConnection,
    game_id: i64,
    instance_id: i64,
) -> Result<Option<String>, ServerFnError> {
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT i.vars_json, d.definition_json
         FROM game_card_instances i
         JOIN game_card_copies c ON c.id = i.copy_id
         JOIN game_cards d ON d.id = c.game_card_id
         WHERE i.id = ? AND i.game_id = ? AND i.closed_at IS NULL",
    )
    .bind(instance_id)
    .bind(game_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((vars_json, def_json)) = row else {
        return Ok(None);
    };
    let card: card_studio::schema::CardDef = serde_json::from_str(&def_json)?;
    let vars: std::collections::BTreeMap<String, String> =
        serde_json::from_str(&vars_json).unwrap_or_default();
    let spots = crate::server::map_indicators::card_gps_targets(&card, &vars);
    if spots.is_empty() {
        return Ok(None);
    }
    let approvals: Vec<(String,)> = sqlx::query_as(
        "SELECT checkpoint_id FROM checkpoint_approvals WHERE instance_id = ?",
    )
    .bind(instance_id)
    .fetch_all(&mut *conn)
    .await?;
    let Some(target) = spots.into_iter().find(|t| {
        if !card.checkpoints.is_empty()
            && t.checkpoint_id == card_studio::schema::SINGLE_STEP_CHECKPOINT
        {
            return false;
        }
        !approvals.iter().any(|(cp,)| cp == &t.checkpoint_id)
    }) else {
        return Ok(None);
    };
    let sectors = crate::server::sectors::list(&mut *conn, game_id)
        .await
        .map_err(ServerFnError::new)?;
    let place = crate::server::sectors::on_top(&sectors, target.pos)
        .map(|s| s.name.as_str())
        .unwrap_or("Marked spot");
    Ok(Some(format!("{place} · {:.0} m", target.radius_m)))
}

/// Claim The Box for the calling player's team using the active game's rolling NFC `code`.
/// All eligibility checks and compare-and-roll execute inside a single write transaction.
#[server]
pub async fn claim_box_with_code(code: String) -> Result<String, ServerFnError> {
    let normalized = code.trim().to_ascii_uppercase();
    if normalized.is_empty() {
        return Err(ServerFnError::new(
            "Tap the NFC tag on The Box to open the claim link",
        ));
    }

    use crate::server::cookies;
    let token = cookies::get_cookie(cookies::PLAYER_COOKIE)
        .await?
        .ok_or_else(|| ServerFnError::new("Unauthorized"))?;
    let state = crate::api::app_state()?;
    let (game_id, team_name, new_code, changes) =
        claim_for_session(&state.flow.pool, &token, &normalized).await?;
    state.boxes.sync_claim_nfc_all(&new_code);
    state.boxes.play_sound_all("success");

    state.flow.events.emit_game(game_id, ServerEvent::Handoff { game_id });
    crate::server::cards::publish_game(&state, game_id, &changes);
    Ok(team_name)
}

#[cfg(feature = "ssr")]
async fn claim_for_session(
    pool: &sqlx::SqlitePool,
    token: &str,
    normalized: &str,
) -> Result<(i64, String, String, crate::server::cards::Changes), ServerFnError> {
    // Acquire write intent before reading. A simultaneous tap then sees the rolled code
    // instead of failing while upgrading an obsolete SQLite WAL snapshot.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = unix_now();
    let new_code = generate_claim_code();

    // Re-read authoritative active game + player membership inside the transaction.
    let active_row: Option<(i64, GameStatus, Option<i64>, i64)> = sqlx::query_as(
        "SELECT id, status, hunted_team_id, tag_immunity_secs
         FROM game_sessions
         WHERE is_active = 1
         LIMIT 1",
    )
    .fetch_optional(&mut *tx)
    .await?;

    let Some((game_id, status, hunted_team_id, tag_immunity_secs)) = active_row else {
        return Err(ServerFnError::new("No active game"));
    };
    if status != GameStatus::Running {
        return Err(ServerFnError::new(
            "The box can only be claimed while the game is running",
        ));
    }

    let team_row: Option<(i64, String)> = sqlx::query_as(
        "SELECT t.id, t.team_name
         FROM auth_sessions s
         JOIN players p ON p.id = s.player_id
         JOIN teams t ON t.id = p.team_id AND t.game_id = p.game_id
         WHERE s.token = ? AND s.is_admin = 0 AND s.created_at > unixepoch() - ?
           AND p.game_id = ? AND p.number_confirmed = 1
         LIMIT 1",
    )
    .bind(token)
    .bind(crate::server::cookies::SESSION_MAX_AGE_SECS)
    .bind(game_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some((team_id, team_name)) = team_row else {
        return Err(ServerFnError::new(
            "You must be a verified member of a team in the active game",
        ));
    };

    if hunted_team_id == Some(team_id) {
        return Err(ServerFnError::new("Your team already holds the box"));
    }

    let remaining = remaining_immunity_secs(&mut *tx, game_id, tag_immunity_secs, now).await?;
    if remaining > 0 {
        return Err(ServerFnError::new(format!(
            "Tag immunity active ({remaining}s remaining)"
        )));
    }

    // Atomic compare-and-roll ensures two Hunters tapping at once cannot double-claim.
    let updated = sqlx::query(
        "UPDATE game_sessions
         SET claim_code = ?
         WHERE id = ? AND is_active = 1 AND status = 'running' AND claim_code = ?",
    )
    .bind(&new_code)
    .bind(game_id)
    .bind(normalized)
    .execute(&mut *tx)
    .await?
    .rows_affected();

    if updated == 0 {
        return Err(ServerFnError::new(
            "Claim code expired or already used — tap The Box again",
        ));
    }

    if crate::server::cards::open_lock(&mut tx, game_id, team_id)
        .await?
        .is_some()
    {
        return Err(ServerFnError::new(
            "Complete your mandatory challenge before claiming The Box",
        ));
    }
    if let Some((_, label)) = crate::server::cards::claim_block(&mut tx, game_id, team_id).await? {
        return Err(ServerFnError::new(format!(
            "Complete {label} before claiming The Box"
        )));
    }
    open_hold_tx(
        &mut tx,
        game_id,
        team_id,
        now,
        HoldStartReason::Claim,
        HoldEndReason::Claimed,
    )
    .await?;

    let mut rng = StdRng::from_os_rng();
    let changes =
        crate::server::cards::handoff_tx(&mut tx, game_id, team_id, now, "claim", &mut rng).await?;
    tx.commit().await?;
    Ok((game_id, team_name, new_code, changes))
}

/// Gamemaster override to transfer box ownership to a specific team (Running or Paused).
#[server]
pub async fn admin_set_hunted(game_id: i64, team_id: i64) -> Result<(), ServerFnError> {
    require_admin().await?;

    let pool = db()?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    // Validate game status inside the write transaction so a concurrent pause/complete
    // can never be crossed (C2).
    let row: Option<(GameStatus, bool, Option<i64>)> = sqlx::query_as(
        "SELECT status, is_active, hunted_team_id FROM game_sessions WHERE id = ? LIMIT 1",
    )
    .bind(game_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((status, is_active, current_holder)) = row else {
        return Err(ServerFnError::new("Game not found"));
    };

    if !matches!(status, GameStatus::Running | GameStatus::Paused) {
        return Err(ServerFnError::new(
            "Box ownership can only be changed while a game is running or paused",
        ));
    }

    if current_holder == Some(team_id) {
        return Err(ServerFnError::new("That team already holds the box"));
    }

    let valid_team: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM teams WHERE id = ? AND game_id = ?)")
            .bind(team_id)
            .bind(game_id)
            .fetch_one(&mut *tx)
            .await?;
    if !valid_team {
        return Err(ServerFnError::new("Team does not belong to this game"));
    }

    let now = unix_now();
    let new_code = generate_claim_code();
    if status == GameStatus::Running {
        open_hold_tx(
            &mut tx,
            game_id,
            team_id,
            now,
            HoldStartReason::AdminOverride,
            HoldEndReason::AdminOverride,
        )
        .await?;
    } else {
        // While paused, record who will hold the box when resumed (no open span yet).
        close_open_hold_tx(&mut tx, game_id, now, HoldEndReason::AdminOverride).await?;
        sqlx::query("UPDATE game_sessions SET hunted_team_id = ? WHERE id = ?")
            .bind(team_id)
            .bind(game_id)
            .execute(&mut *tx)
            .await?;
    }

    ensure_holder_tx(&mut tx, game_id).await?;
    let mut rng = StdRng::from_os_rng();
    let changes =
        crate::server::cards::handoff_tx(&mut tx, game_id, team_id, now, "admin_override", &mut rng)
            .await?;
    sqlx::query("UPDATE game_sessions SET claim_code = ? WHERE id = ?")
        .bind(&new_code)
        .bind(game_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;

    if is_active {
        boxes()?.sync_claim_nfc_all(&new_code);
    }

    events()?.emit_game(game_id, ServerEvent::Handoff { game_id });
    crate::server::cards::publish_game(&crate::api::app_state()?, game_id, &changes);
    Ok(())
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;
    use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};

    #[tokio::test]
    async fn simultaneous_claims_roll_the_code_once_and_preserve_reader_snapshot() {
        let path = std::env::temp_dir().join(format!("gps-claim-{}.db", uuid::Uuid::new_v4()));
        let pool = SqlitePoolOptions::new()
            .max_connections(3)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(&path)
                    .create_if_missing(true)
                    .journal_mode(SqliteJournalMode::Wal),
            )
            .await
            .unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
        sqlx::raw_sql(
            "INSERT INTO game_sessions (id, game_name, status, is_active, spectator_code, claim_code)
             VALUES (1, 'Test', 'running', 1, 'SPECTATE', 'CLAIM');
             INSERT INTO teams (id, game_id, team_name) VALUES (1,1,'Red'), (2,1,'Blue'), (3,1,'Green');
             INSERT INTO players (id, game_id, team_id, player_name, phone_number, pin, number_confirmed, confirmation_code)
             VALUES (1,1,1,'Alex','1','hash',1,''), (2,1,2,'Sam','2','hash',1,''), (3,1,3,'Jo','3','hash',1,'');
             INSERT INTO auth_sessions (token, player_id) VALUES ('blue',2), ('green',3);
             UPDATE game_sessions SET hunted_team_id = 1;
             INSERT INTO box_holds (game_id,team_id,start_reason) VALUES (1,1,'game_start');",
        ).execute(&pool).await.unwrap();
        let mut reader = pool.begin().await.unwrap();
        let (before, _) = game_view(&mut reader, 1, ViewerMode::Spectator, Some("SPECTATE"))
            .await
            .unwrap();
        assert_eq!(before.hunted_team_id, Some(1));
        assert!(claim_for_session(&pool, "revoked", "CLAIM").await.is_err());
        let (blue, green) = tokio::join!(
            claim_for_session(&pool, "blue", "CLAIM"),
            claim_for_session(&pool, "green", "CLAIM"),
        );
        let (winner, loser) = match (blue, green) {
            (Ok(_), Err(e)) => (2, e),
            (Err(e), Ok(_)) => (3, e),
            outcomes => panic!("Expected one successful claim: {outcomes:?}"),
        };
        assert!(loser.to_string().contains("already used"), "{loser}");
        let hold: i64 = sqlx::query_scalar("SELECT team_id FROM box_holds WHERE ended_at IS NULL")
            .fetch_one(&mut *reader)
            .await
            .unwrap();
        assert_eq!(hold, 1);
        reader.commit().await.unwrap();
        let holds: Vec<(i64, bool)> =
            sqlx::query_as("SELECT team_id, ended_at IS NULL FROM box_holds ORDER BY id")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(holds, vec![(1, false), (winner, true)]);
        let current: (i64, String) =
            sqlx::query_as("SELECT hunted_team_id, claim_code FROM game_sessions")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(current.0, winner);
        assert_ne!(current.1, "CLAIM");
        pool.close().await;
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn a_locked_team_cannot_claim_and_a_claim_locks_the_old_holder() {
        let pool = crate::server::test_pool().await;
        sqlx::raw_sql(
            "INSERT INTO game_sessions (id, game_name, status, is_active, spectator_code, claim_code)
             VALUES (1, 'Test', 'running', 1, 'SPECTATE', 'CLAIM');
             INSERT INTO teams (id, game_id, team_name) VALUES (1,1,'Red'), (2,1,'Blue'), (3,1,'Green');
             INSERT INTO players (id, game_id, team_id, player_name, phone_number, pin, number_confirmed, confirmation_code)
             VALUES (1,1,1,'Alex','1','hash',1,''), (2,1,2,'Sam','2','hash',1,''), (3,1,3,'Jo','3','hash',1,'');
             INSERT INTO auth_sessions (token, player_id) VALUES ('blue',2), ('green',3);
             UPDATE game_sessions SET hunted_team_id = 1;
             INSERT INTO box_holds (game_id,team_id,start_reason) VALUES (1,1,'game_start');
             -- Red holds a challenge. Green is still doing an earlier mandatory one.
             INSERT INTO game_cards (id, game_id, pack_id, card_key, kind, category, template_key, definition_json)
             VALUES (1,1,'test','walk','challenge','Test','t','{}');
             INSERT INTO game_card_copies (id, game_id, game_card_id, kind, location)
             VALUES (1,1,1,'challenge','held'), (2,1,1,'challenge','held');
             INSERT INTO game_card_instances (id, game_id, copy_id, team_id, acquired_via)
             VALUES (1,1,1,1,'deal'), (2,1,2,3,'deal');
             INSERT INTO team_challenge_locks (game_id, team_id, instance_id, reason) VALUES (1,3,2,'claim');",
        )
        .execute(&pool)
        .await
        .unwrap();
        let refused = claim_for_session(&pool, "green", "CLAIM")
            .await
            .unwrap_err();
        assert!(
            refused.to_string().contains("mandatory challenge"),
            "{refused}"
        );

        claim_for_session(&pool, "blue", "CLAIM").await.unwrap();
        let locks: Vec<(i64, Option<i64>)> = sqlx::query_as(
            "SELECT team_id, instance_id FROM team_challenge_locks WHERE cleared_at IS NULL ORDER BY team_id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        // Red lost The Box and has to pick a challenge; Green keeps its lock.
        assert_eq!(locks, [(1, None), (3, Some(2))]);
    }

    #[tokio::test]
    async fn claim_blocking_curse_refuses_claim_until_cleared() {
        let pool = crate::server::test_pool().await;
        sqlx::raw_sql(
            "INSERT INTO game_sessions (id, game_name, status, is_active, spectator_code, claim_code)
             VALUES (1, 'Test', 'running', 1, 'SPECTATE', 'CLAIM');
             INSERT INTO teams (id, game_id, team_name) VALUES (1,1,'Red'), (2,1,'Blue');
             INSERT INTO players (id, game_id, team_id, player_name, phone_number, pin, number_confirmed, confirmation_code)
             VALUES (1,1,1,'Alex','1','hash',1,''), (2,1,2,'Sam','2','hash',1,'');
             INSERT INTO auth_sessions (token, player_id) VALUES ('blue',2);
             UPDATE game_sessions SET hunted_team_id = 1;
             INSERT INTO box_holds (game_id,team_id,start_reason) VALUES (1,1,'game_start');
             INSERT INTO game_cards (id, game_id, pack_id, card_key, kind, category, template_key, rarity, definition_json)
             VALUES (1,1,'test','voodoo','curse','Hunter','curse',85,'{}');
             INSERT INTO game_card_copies (id, game_id, game_card_id, kind, location)
             VALUES (1,1,1,'curse','active');
             INSERT INTO game_card_instances (id, game_id, copy_id, team_id, acquired_via)
             VALUES (1,1,1,2,'incoming');
             INSERT INTO timed_effects (id, game_id, kind, effect_type, label, source_team_id, target_team_id, card_instance_id, duration_secs, remaining_secs, started_at, status, params_json)
             VALUES (1, 1, 'curse', 'deadline', 'Voodoo Doll', 1, 2, 1, 0, 0, NULL, 'active', '{\"blocks_claim\":true}');",
        )
        .execute(&pool)
        .await
        .unwrap();

        let refused = claim_for_session(&pool, "blue", "CLAIM").await.unwrap_err();
        assert!(
            refused.to_string().contains("Complete Voodoo Doll before claiming The Box"),
            "{refused}"
        );

        // A timed claim block kept active past its nominal deadline (e.g. while
        // awaiting review or appeal) still blocks claims until settled.
        sqlx::query(
            "UPDATE timed_effects SET duration_secs = 60, remaining_secs = 60, started_at = 1 WHERE id = 1",
        )
        .execute(&pool)
        .await
        .unwrap();
        let still_refused = claim_for_session(&pool, "blue", "CLAIM").await.unwrap_err();
        assert!(
            still_refused.to_string().contains("Complete Voodoo Doll before claiming The Box"),
            "{still_refused}"
        );

        // Clearing the effect lets Blue claim The Box.
        sqlx::query("UPDATE timed_effects SET status = 'cancelled' WHERE id = 1")
            .execute(&pool)
            .await
            .unwrap();
        let (_, team, _, _) = claim_for_session(&pool, "blue", "CLAIM").await.unwrap();
        assert_eq!(team, "Blue");
    }
}
