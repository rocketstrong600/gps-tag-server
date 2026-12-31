use super::*;
use rand::seq::SliceRandom;

#[derive(Debug, PartialEq, Eq)]
pub enum Lock {
    Pending,
    Picked(i64),
}

pub async fn open_lock(
    conn: &mut sqlx::SqliteConnection,
    game: i64,
    team: i64,
) -> Result<Option<Lock>> {
    Ok(open_lock_row(conn, game, team).await?.map(|(_, lock)| lock))
}

/// An active effect blocking `team` from claiming what the holder has (e.g. a card with
/// `targeting.blocks_claim = true`), returning `(card_instance_id, label)`.
/// Uses `status = 'active'` rather than comparing the nominal deadline so a
/// timed claim block stays locked while an on-time submission awaits review
/// or appeal until the effect settles.
pub async fn claim_block(
    conn: &mut sqlx::SqliteConnection,
    game: i64,
    team: i64,
) -> Result<Option<(Option<i64>, String)>> {
    Ok(sqlx::query_as(
        "SELECT card_instance_id, label FROM timed_effects
         WHERE game_id = ? AND target_team_id = ? AND status = 'active'
           AND json_extract(params_json, '$.blocks_claim') = 1
         ORDER BY id LIMIT 1",
    )
    .bind(game)
    .bind(team)
    .fetch_optional(conn)
    .await?)
}

/// The team's open lock with its ID, which tells one handoff's from the next.
pub(super) async fn open_lock_row(
    conn: &mut sqlx::SqliteConnection,
    game: i64,
    team: i64,
) -> Result<Option<(i64, Lock)>> {
    let row: Option<(i64, Option<i64>)> = sqlx::query_as(
        "SELECT id, instance_id FROM team_challenge_locks WHERE game_id = ? AND team_id = ? AND cleared_at IS NULL"
    ).bind(game).bind(team).fetch_optional(conn).await?;
    Ok(row.map(|(id, picked)| (id, picked.map_or(Lock::Pending, Lock::Picked))))
}

/// Run after the claim or override, before committing the new holder.
/// Publish what it returns once the transaction commits.
pub async fn handoff_tx(
    rules: &dyn CardRules,
    tx: &mut Tx<'_>,
    game: i64,
    holder: i64,
    now: i64,
    reason: &str,
    rng: &mut StdRng,
) -> Result<Changes> {
    // Cards and cooldowns on channels that clear on handoff end without a
    // new cooldown, and so do the old holder's effects that only it can have.
    let ending: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM timed_effects WHERE game_id = ? AND status = 'active' AND (
            (kind IN ('curse', 'channel_cooldown') AND channel_key IN (
                SELECT channel_key FROM game_curse_channels WHERE game_id = ? AND clears_on_handoff))
            OR (effect_type IN (SELECT value FROM json_each(?)) AND source_team_id IS NOT ?))
         ORDER BY id",
    )
    .bind(game)
    .bind(game)
    .bind(serde_json::to_string(rules.end_with_the_hold())?)
    .bind(holder)
    .fetch_all(&mut **tx)
    .await?;
    // Settling a card's last active effect also returns its copy to discard.
    let changes = end(rules, tx, rng, game, now, &ending, Ending::Handoff).await?;
    let mut teams: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM teams t WHERE game_id = ? AND id <> ? AND EXISTS (
            SELECT 1 FROM players p WHERE p.game_id = t.game_id AND p.team_id = t.id AND p.number_confirmed = 1
        ) AND NOT EXISTS (
            SELECT 1 FROM team_challenge_locks WHERE game_id = t.game_id AND team_id = t.id AND cleared_at IS NULL)"
    ).bind(game).bind(holder).fetch_all(&mut **tx).await?;
    teams.shuffle(rng);
    for team in teams {
        let mut turn = Turn::new(rules, tx, rng, game, team, now);
        let Some(lock) = turn.next_lock(None).await? else {
            continue;
        };
        let picked = match lock {
            Lock::Pending => None,
            Lock::Picked(id) => Some(id),
        };
        sqlx::query("INSERT INTO team_challenge_locks(game_id,team_id,instance_id,reason,created_at) VALUES (?,?,?,?,?)")
            .bind(game).bind(team).bind(picked).bind(reason).bind(now).execute(&mut **tx).await?;
    }
    // Which cards can work on a buyer depends on who holds it, and so do the shop's odds.
    sqlx::query("UPDATE game_sessions SET shop_revision = shop_revision + 1 WHERE id = ?")
        .bind(game)
        .execute(&mut **tx)
        .await?;
    bump(tx, game).await?;
    Ok(changes)
}

impl Turn<'_, '_> {
    /// Whether the team holds a card to do, which can be its mandatory one.
    async fn has_card_to_do(&mut self, excluding: Option<i64>) -> Result<bool> {
        Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM game_card_instances i JOIN game_card_copies c ON c.id = i.copy_id
            WHERE i.game_id = ? AND i.team_id = ? AND i.closed_at IS NULL
            AND c.kind IN (SELECT value FROM json_each(?))
            AND c.location = 'held' AND i.id IS NOT ?)")
            .bind(self.game).bind(self.team).bind(kinds_like(CardType::is_proved)).bind(excluding)
            .fetch_one(&mut **self.tx).await?)
    }

    async fn next_lock(&mut self, excluding: Option<i64>) -> Result<Option<Lock>> {
        if self.has_card_to_do(excluding).await? {
            return Ok(Some(Lock::Pending));
        }
        let Some(kind) = CardKind::first(|t| t.is_proved() && t.is_drawn()) else {
            return Ok(None);
        };
        Ok(self.draw(kind, "draw").await?.map(Lock::Picked))
    }

    /// Move the team's open lock on to `next`, or clear it. A cleared one
    /// keeps the card it was on.
    async fn set_lock(&mut self, next: Option<Lock>) -> Result<()> {
        let (cleared, picked) = match next {
            None => (Some(self.now), None),
            Some(Lock::Pending) => (None, None),
            Some(Lock::Picked(id)) => (None, Some(id)),
        };
        sqlx::query(
            "UPDATE team_challenge_locks SET
                instance_id = CASE WHEN ?1 IS NULL THEN ?2 ELSE instance_id END, cleared_at = ?1
            WHERE game_id = ?3 AND team_id = ?4 AND cleared_at IS NULL",
        )
        .bind(cleared)
        .bind(picked)
        .bind(self.game)
        .bind(self.team)
        .execute(&mut **self.tx)
        .await?;
        self.changes.changed = true;
        Ok(())
    }

    /// After a turn took cards out of `team`'s hand: if the team still
    /// owed a pick and has nothing left to pick from, it draws its mandatory
    /// card, or is let off when there's nothing to draw.
    pub(super) async fn repick(&mut self, team: i64) -> Result<()> {
        if open_lock(self.tx, self.game, team).await? != Some(Lock::Pending) {
            return Ok(());
        }
        let mut turn = Turn::new(self.rules, self.tx, self.rng, self.game, team, self.now);
        let next = turn.next_lock(None).await?;
        if next != Some(Lock::Pending) {
            turn.set_lock(next).await?;
        }
        let changes = turn.changes;
        self.changes.absorb((team != self.team).then_some(team), changes);
        Ok(())
    }

    /// Lock in the card that lets the team claim again. The first
    /// teammate's choice stands, and one that was held up on its way never
    /// answers a later handoff.
    pub(super) async fn pick(&mut self, id: i64, lock_id: i64) -> Result<()> {
        self.held(id).await?.require_to_do()?;
        match open_lock_row(self.tx, self.game, self.team).await? {
            Some((open, Lock::Pending)) if open == lock_id => self.set_lock(Some(Lock::Picked(id))).await,
            Some((_, Lock::Pending)) => Err(ServerFnError::new(format!(
                "{} has changed hands since. Choose again",
                sentence_start(held_thing())
            ))),
            Some((_, Lock::Picked(_))) => Err(ServerFnError::new("Your team has already locked one in")),
            None => Err(ServerFnError::new(format!("Your team doesn't owe a mandatory {}", one_of(CardType::is_proved)))),
        }
    }

    /// Throw away a card the team doesn't have to do, or hasn't played, for
    /// what its type costs.
    pub(super) async fn discard(&mut self, id: i64, settings: &CardSettings) -> Result<()> {
        let held = self.held(id).await?;
        let kind = held.card.kind;
        if kind.is_proved() {
            self.may_leave_undone(&held).await?;
        } else {
            held.require_unplayed()?;
        }
        let fee = settings.of(kind).fee().ok_or_else(|| ServerFnError::new("Discarding is disabled"))?;
        self.require_cash(fee).await?;
        self.charge(id, fee, &format!("Discard {}", kind.one()), DISCARD).await?;
        self.close(&held, "discarded").await
    }

    /// Refuse a card the team has to do.
    async fn may_leave_undone(&mut self, held: &Held) -> Result<()> {
        held.require_to_do()?;
        let kind = held.card.kind.one();
        match open_lock(self.tx, self.game, self.team).await? {
            Some(Lock::Pending) => {
                return Err(ServerFnError::new(format!("Pick a mandatory {kind} first")))
            }
            Some(Lock::Picked(picked)) if picked == held.id => {
                return Err(ServerFnError::new(format!("Mandatory {kind}")))
            }
            _ => {}
        }
        let assigned: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM timed_effects WHERE card_instance_id = ? AND status = 'active')")
            .bind(held.id).fetch_one(&mut **self.tx).await?;
        if assigned {
            return Err(ServerFnError::new(format!("Assigned {kind}")));
        }
        Ok(())
    }

    pub(super) async fn remove(&mut self, id: i64) -> Result<()> {
        let held = self.held(id).await?;
        if held.closed.is_some() || !matches!(held.location.as_str(), "held" | "active") {
            return Err(ServerFnError::new("Card is no longer in play"));
        }
        if held.card.standing && held.location == "held" {
            return Err(ServerFnError::new(
                "Every team holds this card all game; switch it off in Setup to leave it out",
            ));
        }
        if held.card.kind.is_proved() {
            let lock = open_lock(self.tx, self.game, self.team).await?;
            if lock == Some(Lock::Picked(id)) || lock == Some(Lock::Pending) {
                // Find a replacement before discarding, so removal can't instantly
                // re-deal the same card. An exhausted deck can't block a claim.
                let next = self.next_lock(Some(id)).await?;
                self.set_lock(next).await?;
            }
        }
        self.close(&held, "removed").await?;
        // Its effects end the way the Gamemaster ending them would, so the
        // channel cools down.
        let effects: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM timed_effects WHERE card_instance_id = ? AND status = 'active' ORDER BY id",
        )
        .bind(id)
        .fetch_all(&mut **self.tx)
        .await?;
        self.end(&effects, Ending::Cancelled).await
    }

    /// Before a finished card leaves the hand. The mandatory one clears the
    /// lock, and any other leaves it. A team that still owes a pick and has
    /// just finished its last such card gets a new one to do, or is let off
    /// when there's nothing to draw: the finished card isn't back in the deck
    /// yet, so it can't be the one drawn.
    pub(super) async fn finish_lock(&mut self, id: i64) -> Result<()> {
        match open_lock(self.tx, self.game, self.team).await? {
            Some(Lock::Picked(picked)) if picked == id => self.set_lock(None).await,
            Some(Lock::Pending) => {
                let next = self.next_lock(Some(id)).await?;
                self.set_lock(next).await
            }
            _ => Ok(()),
        }
    }
}
