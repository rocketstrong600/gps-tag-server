//! What GPS Tag decides about its cards. The team holding The Box is the
//! Hunted, and everyone else hunts it.
use async_trait::async_trait;
use card_studio::{
    card_table::{Countdown, InPlay, Seal},
    schema::{CardDef, CardEffectSpec},
};
use flow::{gps::Position, server::{unix_now, Flow}};
use leptos::prelude::ServerFnError;
use map::server::{places, sectors};
use messages::server::{queue_team_tx, Outgoing};
use serde_json::Value;
use sqlx::SqliteConnection;

use super::{box_curses::box_ops, effects, latest_box_fix, readings, BoxFix, BoxReport, GpsTag, Place, Result, SPOOFS};
use crate::{
    models::GameStatus,
    server::{
        cards::{Areas, CardRules, Changes, Found, Message, Playing, Turn},
        games::game_on,
        ledger::immunity_secs,
    },
};

/// What the server knows beyond the database when a card is played, looked up
/// before its transaction: The Box's position and, for *Take-Out*, the
/// nearest place to the signature.
#[derive(Clone, Debug, Default)]
pub struct Field {
    pub box_fix: Option<BoxFix>,
    pub place: Option<Place>,
}

impl Field {
    /// Nothing, for a card that works without being played from a hand.
    pub fn of(found: &Found) -> Self {
        found.get().cloned().unwrap_or_default()
    }
}

#[async_trait]
impl CardRules for GpsTag {
    async fn holder(&self, conn: &mut SqliteConnection, game: i64, at: Option<i64>) -> Result<Option<i64>> {
        let Some(at) = at else {
            let holder: Option<Option<i64>> = sqlx::query_scalar("SELECT hunted_team_id FROM game_sessions WHERE id = ?")
                .bind(game)
                .fetch_optional(conn)
                .await?;
            return Ok(holder.flatten());
        };
        Ok(sqlx::query_scalar(
            "SELECT team_id FROM box_holds
             WHERE game_id = ?1 AND started_at <= ?2 AND (ended_at IS NULL OR ended_at > ?2)
             ORDER BY started_at DESC, id DESC LIMIT 1",
        )
        .bind(game)
        .bind(at)
        .fetch_optional(conn)
        .await?)
    }

    /// Ignoring the restarts a pause makes.
    async fn last_taken(&self, conn: &mut SqliteConnection, game: i64) -> Result<Option<(i64, i64)>> {
        Ok(sqlx::query_as(
            "SELECT team_id, started_at FROM box_holds
             WHERE game_id = ? AND start_reason != 'resume' ORDER BY id DESC LIMIT 1",
        )
        .bind(game)
        .fetch_optional(conn)
        .await?)
    }

    async fn thing_at(&self, _flow: &Flow) -> Option<(Position, i64)> {
        latest_box_fix(&self.boxes)
    }

    async fn immunity(&self, conn: &mut SqliteConnection, game: i64, now: i64) -> Result<i64> {
        match game_on(&mut *conn, game).await? {
            Some(game) => immunity_secs(conn, &game, now).await,
            None => Ok(0),
        }
    }

    /// Holds stop while the game is paused.
    async fn secs_played(&self, conn: &mut SqliteConnection, game: i64, since: i64, now: i64) -> Result<i64> {
        Ok(sqlx::query_scalar(
            "SELECT coalesce(sum(max(0, min(coalesce(ended_at, ?), ?) - max(started_at, ?))), 0)
             FROM box_holds WHERE game_id = ?",
        )
        .bind(now)
        .bind(now)
        .bind(since)
        .bind(game)
        .fetch_one(conn)
        .await?)
    }

    async fn areas(&self, conn: &mut SqliteConnection, game: i64) -> Result<Areas> {
        let drawn = sectors::list(conn, game).await?;
        if drawn.is_empty() {
            return Ok(Areas::NoneDrawn);
        }
        Ok(Areas::Sectors(Box::new(move |at| sectors::on_top(&drawn, at).map(|sector| sector.name.clone()))))
    }

    async fn send(
        &self,
        conn: &mut SqliteConnection,
        game: i64,
        team: i64,
        message: Message<'_>,
        notice: Option<i64>,
    ) -> Result<bool> {
        let message = match message {
            Message::Sms(text) => Outgoing::Sms(text),
            Message::Call { clip, fallback } => Outgoing::Call { clip, fallback },
        };
        Ok(queue_team_tx(conn, game, team, "card", message, notice).await? > 0)
    }

    fn lasts(&self, effect: &CardEffectSpec, card: &CardDef) -> Result<bool> {
        effects::lasts(effect, card)
    }

    /// *Take-Out* may have to ask an outside service for the nearest place to
    /// the signature.
    async fn look_up(&self, flow: &Flow, game: i64, _team: i64, card: Option<&CardDef>) -> Result<Found> {
        let box_fix = super::box_fix(&self.boxes);
        let mut place = None;
        if let Some(kind) = card.and_then(readings::place_type) {
            let mut tx = flow.pool.begin().await?;
            let session = game_on(&mut *tx, game).await?.ok_or_else(|| ServerFnError::new("Game not found"))?;
            if session.status != GameStatus::Running {
                return Err(ServerFnError::new("Cards can only change while the active game is running"));
            }
            let near = super::signature::signature(&mut tx, game, box_fix, unix_now()).await?.position;
            drop(tx);
            let found = places::nearest(&flow.pool, &self.server_config.places(), near, kind)
                .await
                .map_err(|why| ServerFnError::new(readings::no_place(why, kind)))?;
            place = Some(Place { found, near });
        }
        Ok(Found::new(Field { box_fix, place }))
    }

    async fn start(&self, turn: &mut Turn<'_, '_>, play: &mut Playing<'_>, effect: &CardEffectSpec) -> Result<()> {
        effects::start(turn, play, effect).await
    }

    async fn press(&self, turn: &mut Turn<'_, '_>, instance: i64, fix: Position, found: &Found) -> Result<()> {
        readings::press(turn, instance, fix, Field::of(found).box_fix).await
    }

    fn end_with_the_hold(&self) -> &'static [&'static str] {
        &SPOOFS
    }

    fn seal(&self, effect_type: &str, params: &str) -> Result<Option<Seal>> {
        effects::seal(effect_type, params)
    }

    fn in_play(&self, effect_type: &str, params: &str, next: Option<Countdown>) -> Option<InPlay> {
        effects::in_play(effect_type, params, next)
    }

    fn finding(&self, kind: &str, payload: Value, found: Option<&Found>) -> Value {
        readings::finding(kind, payload, found)
    }

    fn changed(&self, flow: &Flow, _game: i64, changes: &Changes) {
        if changes.comms {
            self.messages.changed(flow);
        }
        let ops = box_ops(changes);
        if !ops.is_empty() {
            self.boxes.report(BoxReport::Curses(ops));
        }
    }
}
