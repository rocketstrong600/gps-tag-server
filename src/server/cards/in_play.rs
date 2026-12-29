//! What a team can still do with a card that's in play: pay off a
//! blocker, put away an answer. The game's own effects have their own.
use super::*;
use sqlx::SqliteConnection;

use super::{
    effect::{self, Blocker},
    end::Ending,
};

/// An effect running on a card a team holds.
pub(crate) struct Live {
    pub id: i64,
    pub label: String,
    /// Its `params_json`.
    pub state: String,
    /// The card's type.
    pub kind: CardKind,
}

/// The card's live effect of `effect_type`, if the team holds it.
pub(crate) async fn live(
    conn: &mut SqliteConnection,
    game: i64,
    team: i64,
    instance: i64,
    effect_type: &str,
    now: i64,
) -> Result<Option<Live>> {
    let row: Option<(i64, String, String, String)> = sqlx::query_as(
        "SELECT e.id, e.label, e.params_json, c.kind FROM timed_effects e
         JOIN game_card_instances i ON i.id = e.card_instance_id JOIN game_card_copies c ON c.id = i.copy_id
         WHERE e.game_id = ? AND e.card_instance_id = ? AND e.effect_type = ? AND e.status = 'active'
         AND (e.started_at IS NULL OR e.started_at + e.remaining_secs > ?)
         AND i.team_id = ? AND i.closed_at IS NULL",
    )
    .bind(game)
    .bind(instance)
    .bind(effect_type)
    .bind(now)
    .bind(team)
    .fetch_optional(conn)
    .await?;
    Ok(row.and_then(|(id, label, state, kind)| Some(Live { id, label, state, kind: CardKind::find(&kind)? })))
}

impl Turn<'_, '_> {
    /// Pay a blocker's price to clear it from the hand.
    pub(super) async fn clear_blocker(&mut self, instance: i64) -> Result<()> {
        let Live { id, label, state, .. } = live(self.tx, self.game, self.team, instance, effect::BLOCKER, self.now)
            .await?
            .ok_or_else(|| ServerFnError::new("Nothing to clear here"))?;
        let Blocker { remove_cost_cash } = effect::params(&state)?;
        self.require_cash(remove_cost_cash).await?;
        let source = LedgerSourceType::Card(self.held(instance).await?.card.kind);
        self.charge(instance, remove_cost_cash, &format!("Cleared {label}"), source).await?;
        self.end(&[id], Ending::Cleared).await?;
        self.changes.played = Some(format!("{label} cleared."));
        Ok(())
    }

    /// Take a card that came back with an answer out of the hand. The answer
    /// stays in the team's log. A team that answers later brings the card back
    /// with just that, since nobody has seen it.
    pub(super) async fn put_away(&mut self, instance: i64) -> Result<()> {
        let rows = sqlx::query(
            "UPDATE team_intel_reports SET hand_instance_id = NULL
             WHERE game_id = ? AND team_id = ? AND hand_instance_id = ?",
        )
        .bind(self.game)
        .bind(self.team)
        .bind(instance)
        .execute(&mut **self.tx)
        .await?
        .rows_affected();
        if rows == 0 {
            return Err(ServerFnError::new("Card already left the hand"));
        }
        self.changes.changed = true;
        Ok(())
    }
}
