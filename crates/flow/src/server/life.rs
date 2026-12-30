//! A game's life: made active, started, paused, resumed, ended and deleted.
//! Each is one change to the database. Flow keeps the status, teams, timers
//! and starting cash, and the rules do their part inside the same change.
use leptos::prelude::ServerFnError;

use super::{
    games::{active_game_on, game_on},
    ledger,
    rules::{After, Tx},
    teams::auto_assign_teams_tx,
    timers, unix_now, Flow, Result,
};
use crate::{
    events::FlowEvent,
    model::{Game, GameStatus, TeamAllocRule},
};

async fn find(tx: &mut Tx, id: i64) -> Result<Game> {
    game_on(&mut **tx, id).await?.ok_or_else(|| ServerFnError::new("Game not found"))
}

async fn set_status(tx: &mut Tx, id: i64, status: GameStatus) -> Result<()> {
    sqlx::query("UPDATE game_sessions SET status = ? WHERE id = ?")
        .bind(status)
        .bind(id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

impl Flow {
    /// Make `game` the one players see, or no game at all. One still running
    /// is paused first, so its clocks don't run on where nobody sees them.
    pub async fn activate(&self, game: Option<i64>) -> Result<()> {
        let mut tx = self.begin().await?;
        if let Some(id) = game {
            game_on(&mut *tx, id).await?.ok_or_else(|| ServerFnError::new("Target game not found"))?;
        }
        let previous = active_game_on(&mut *tx).await?;
        let switched = previous.as_ref().map(|g| g.id) != game;
        let paused = match &previous {
            Some(old) if switched && old.status == GameStatus::Running => Some(self.pause(&mut tx, old.id).await?),
            _ => None,
        };
        sqlx::query("UPDATE game_sessions SET is_active = 0 WHERE is_active = 1 AND id IS NOT ?")
            .bind(game)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE game_sessions SET is_active = 1 WHERE id = ?").bind(game).execute(&mut *tx).await?;
        let activated = self.rules.activated(&mut tx, game, switched).await?;
        tx.commit().await?;

        if let Some(paused) = paused {
            paused(self);
        }
        activated(self);
        if switched {
            let previous = previous.map(|g| g.id);
            self.events.emit_all(FlowEvent::ActiveGameChanged { previous, current: game });
        }
        Ok(())
    }

    /// Start the active game: put anyone without a team on one if teams are
    /// drawn, let the rules set play up, then hand out the starting cash.
    pub async fn start_game(&self, id: i64) -> Result<Game> {
        let mut tx = self.begin().await?;
        let game = find(&mut tx, id).await?;
        if !game.is_active {
            return Err(ServerFnError::new("Activate this game before starting it"));
        }
        if game.status != GameStatus::Setup {
            return Err(ServerFnError::new("Game has already started"));
        }
        if game.team_alloc_rule == TeamAllocRule::Auto {
            // Keep the teams drawn in the lobby for photos. Only draw anyone left over.
            auto_assign_teams_tx(&mut tx, &game, false).await?;
        }
        set_status(&mut tx, id, GameStatus::Running).await?;
        let started = self.rules.started(&mut tx, &game).await?;
        let teams: Vec<i64> = sqlx::query_scalar("SELECT id FROM teams WHERE game_id = ? ORDER BY id")
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
        let now = unix_now();
        for team in teams {
            ledger::starting_cash(&mut tx, &game, team, now).await?;
        }
        self.save(tx, id, started).await
    }

    /// Pause a running game, with every timer in it.
    pub async fn pause_game(&self, id: i64) -> Result<Game> {
        let mut tx = self.begin().await?;
        if find(&mut tx, id).await?.status != GameStatus::Running {
            return Err(ServerFnError::new("Only a running game can be paused"));
        }
        let paused = self.pause(&mut tx, id).await?;
        self.save(tx, id, paused).await
    }

    /// Carry on with the active game after a pause.
    pub async fn resume_game(&self, id: i64) -> Result<Game> {
        let mut tx = self.begin().await?;
        let game = find(&mut tx, id).await?;
        if !game.is_active {
            return Err(ServerFnError::new("Activate this game before resuming it"));
        }
        if game.status != GameStatus::Paused {
            return Err(ServerFnError::new("Only a paused game can be resumed"));
        }
        let now = unix_now();
        set_status(&mut tx, id, GameStatus::Running).await?;
        let resumed = self.rules.resumed(&mut tx, id, now).await?;
        let restarted = timers::restart(&mut tx, id, now).await?;
        let after = Box::new(move |flow: &Flow| {
            resumed(flow);
            if restarted {
                flow.timers_changed(id);
            }
        });
        self.save(tx, id, after).await
    }

    /// End a game for good, and call off whatever timers it has left.
    pub async fn complete_game(&self, id: i64) -> Result<Game> {
        let mut tx = self.begin().await?;
        if !find(&mut tx, id).await?.status.under_way() {
            return Err(ServerFnError::new("Only a running or paused game can be completed"));
        }
        let now = unix_now();
        set_status(&mut tx, id, GameStatus::Completed).await?;
        let completed = self.rules.completed(&mut tx, id, now).await?;
        let expired = self.rules.expire(&mut tx, id, now).await?;
        let cancelled = timers::cancel(&mut tx, id, now).await?;
        self.save(tx, id, stopped(id, expired, completed, cancelled)).await
    }

    /// Delete a game with everything in it.
    pub async fn delete_game(&self, id: i64) -> Result<()> {
        sqlx::query("DELETE FROM game_sessions WHERE id = ?").bind(id).execute(&self.pool).await?;
        self.rules.deleted(id).await;
        self.events.emit_all(FlowEvent::GameChanged { game_id: id });
        Ok(())
    }

    /// Tell everyone who can see `game` that it changed. The active game is
    /// also what visitors who aren't signed in see.
    pub fn game_changed(&self, game: i64, is_active: bool) {
        let event = FlowEvent::GameChanged { game_id: game };
        match is_active {
            true => self.events.emit_all(event),
            false => self.events.emit_game(game, event),
        }
    }

    /// A change that takes the write lock at once, so what it reads stays true.
    async fn begin(&self) -> Result<Tx> {
        Ok(self.pool.begin_with("BEGIN IMMEDIATE").await?)
    }

    async fn pause(&self, tx: &mut Tx, id: i64) -> Result<After> {
        let now = unix_now();
        set_status(tx, id, GameStatus::Paused).await?;
        let paused = self.rules.paused(tx, id, now).await?;
        let expired = self.rules.expire(tx, id, now).await?;
        let froze = timers::freeze(tx, id, now).await?;
        Ok(stopped(id, expired, paused, froze))
    }

    /// Save the change, do what follows from it, then say the game changed.
    async fn save(&self, mut tx: Tx, id: i64, after: After) -> Result<Game> {
        let game = find(&mut tx, id).await?;
        let game = self.show(&mut tx, game).await?;
        tx.commit().await?;
        after(self);
        self.game_changed(id, game.is_active);
        Ok(game)
    }
}

/// What follows once `game`'s clocks have stopped: what ran out at the last
/// moment comes first, then the rules' part, then any timers that were stopped.
fn stopped(game: i64, expired: After, rules: After, timers: bool) -> After {
    Box::new(move |flow| {
        expired(flow);
        rules(flow);
        if timers {
            flow.timers_changed(game);
        }
    })
}
