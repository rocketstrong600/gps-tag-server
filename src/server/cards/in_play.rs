//! What a team can still do with a card that's in play: press a power-up
//! with charges again, pay off a blocker, put away an answer, read a
//! *Dowsing* bearing.
use super::*;
use card_studio::gps::Position;
use sqlx::SqliteConnection;

use super::{
    effect::{self, Blocker, Charges},
    end::Ending,
    play::{bearing_text, lethargy, signature, BoxFix, Field},
};
use crate::{
    models::{BearingReading, GameSession},
    server::magnetic,
};

/// The card's live effect of `effect_type`, if the team holds it.
async fn live(
    conn: &mut SqliteConnection,
    game: i64,
    team: i64,
    instance: i64,
    effect_type: &str,
    now: i64,
) -> Result<Option<(i64, String, String)>> {
    Ok(sqlx::query_as(
        "SELECT e.id, e.label, e.params_json FROM timed_effects e
         JOIN game_card_instances i ON i.id = e.card_instance_id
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
    .await?)
}

impl Turn<'_, '_> {
    /// Another *Thermometer* reading.
    pub(super) async fn press(&mut self, instance: i64, fix: Position, field: &Field) -> Result<()> {
        if self.lethargic().await? {
            return Err(lethargy(self.held(instance).await?.card.kind));
        }
        if !fix.is_valid() {
            return Err(ServerFnError::new("Share your location to take a reading"));
        }
        let (id, label, json) = live(self.tx, self.game, self.team, instance, effect::HOTTER_COLDER, self.now)
            .await?
            .ok_or_else(|| ServerFnError::new("This card has no readings left"))?;
        if live(self.tx, self.game, self.team, instance, effect::CHARGE_COOLDOWN, self.now).await?.is_some() {
            return Err(ServerFnError::new("Wait for the next reading"));
        }
        let mut charges: Charges = effect::params(&json)?;
        let session = self.session().await?;
        let signature = signature(self.tx, &session, field.box_fix, self.now).await?;
        let summary = signature.aged(&charges.read(fix, signature.position), self.now);
        charges.said = summary.clone();
        let payload = charges.payload(fix, signature.fixed_at);
        sqlx::query("UPDATE timed_effects SET params_json = ? WHERE id = ?")
            .bind(serde_json::to_string(&charges)?)
            .bind(id)
            .execute(&mut **self.tx)
            .await?;
        self.intel(Some(instance), "temperature", &label, &summary, payload).await?;
        if charges.used >= charges.total {
            self.end(&[id], Ending::Spent).await?;
        } else {
            let card = self.held(instance).await?.card;
            self.charge_cooldown(&card, instance, charges.cooldown_secs).await?;
        }
        self.changes.played = Some(summary);
        self.changes.changed = true;
        self.changes.effects = true;
        Ok(())
    }

    /// Pay a blocker's price to clear it from the hand.
    pub(super) async fn clear_blocker(&mut self, instance: i64) -> Result<()> {
        let (id, label, json) = live(self.tx, self.game, self.team, instance, effect::BLOCKER, self.now)
            .await?
            .ok_or_else(|| ServerFnError::new("Nothing to clear here"))?;
        let Blocker { remove_cost_cash } = effect::params(&json)?;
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

/// *Dowsing*: which way the signature is from `fix`, while the team has a
/// *Dowsing* running on `instance`. Reads only; nothing is recorded, so the
/// card's compass can keep asking.
pub async fn dowse(
    conn: &mut SqliteConnection,
    game: &GameSession,
    team: i64,
    instance: i64,
    fix: Position,
    box_fix: Option<BoxFix>,
    now: i64,
) -> Result<BearingReading> {
    if game.status != GameStatus::Running {
        return Err(ServerFnError::new("The game is paused"));
    }
    if !fix.is_valid() {
        return Err(ServerFnError::new("Share your location to read the bearing"));
    }
    if super::play::lethargic(conn, game.id, team, now).await? {
        return Err(lethargy(Held::load(conn, game.id, team, instance).await?.card.kind));
    }
    let (effect_id, _, _) = live(conn, game.id, team, instance, effect::BEARING, now)
        .await?
        .ok_or_else(|| ServerFnError::new("Dowsing has run out"))?;
    let signature = signature(conn, game, box_fix, now).await?;
    let (bearing_deg, text) = bearing_text(fix, signature.position);
    let state = effect::BearingState {
        at: fix,
        bearing_deg,
        read_at: now,
    };
    sqlx::query("UPDATE timed_effects SET params_json = ? WHERE id = ?")
        .bind(serde_json::to_string(&state)?)
        .bind(effect_id)
        .execute(conn)
        .await?;
    Ok(BearingReading {
        bearing_deg,
        declination_deg: magnetic::declination_deg(fix, now),
        text: signature.aged(&format!("The Box is {text} from you."), now),
    })
}
