//! The Gamemaster's hand on a team's cash and score.
use leptos::prelude::*;

use crate::model::{LedgerAdjustment, LedgerCurrency};

#[cfg(feature = "ssr")]
use super::auth::require_admin;
#[cfg(feature = "ssr")]
use crate::{
    events::FlowEvent,
    server::{
        flow,
        ledger::{self, Entry},
        unix_now,
    },
};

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
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(ServerFnError::new("Enter a short reason for the adjustment"));
    }

    let flow = flow()?;
    let mut tx = flow.pool.begin_with("BEGIN IMMEDIATE").await?;
    let valid_team: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM teams WHERE id = ? AND game_id = ?)")
        .bind(team_id)
        .bind(game_id)
        .fetch_one(&mut *tx)
        .await?;
    if !valid_team {
        return Err(ServerFnError::new("Team does not belong to this game"));
    }

    let now = unix_now();
    let entry = Entry {
        game: game_id,
        team: team_id,
        currency,
        delta,
        reason,
        source: ledger::ADMIN,
        source_id: None,
        now,
    };
    let adjustment = match currency {
        LedgerCurrency::Score => {
            let score = flow.score(&mut tx, game_id, team_id, now).await?;
            ledger::record_score(&mut tx, entry, score, |asked, applied| flow.rules.capped(asked, applied)).await?
        }
        LedgerCurrency::Cash => {
            ledger::record(&mut tx, entry).await?;
            LedgerAdjustment { currency, requested: delta, applied: delta }
        }
    };
    tx.commit().await?;

    flow.events.emit_game(game_id, FlowEvent::ScoresChanged { game_id });
    Ok(adjustment)
}
