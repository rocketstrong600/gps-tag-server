//! What GPS Tag does as a game goes along: who holds The Box, the claim code on
//! it, the cards and what they do when a clock runs out.
use std::sync::Arc;

use async_trait::async_trait;
use card_studio::proving::CARD;
use flow::server::{
    log::Log,
    rules::{After, Tx},
    timers::NewTimer,
    unix_now,
    view::Viewer,
    Flow, Rules,
};
use leptos::{config::LeptosOptions, prelude::ServerFnError};
use proof::server::{media::remove_game_uploads, Proof, Worker};
use rand::{rngs::StdRng, SeedableRng};
use serde_json::{Map, Value};
use sqlx::{SqliteConnection, SqlitePool};

use super::{box_curses::BoxOp, scores, BoxReport, Result};
use crate::{
    duration,
    models::{to_extra, BoxGame, Game, HoldEndReason, HoldStartReason, Scoreboard, TimedEffectKind, TimerStatus},
    server::{
        cards::{self, asker::CardAsker, snapshot::snapshot_game_packs_tx, Cards, Changes},
        comms::{cancel_verification_tx, queue_verification_tx, CommsQueue},
        config::ServerConfig,
        games::{generate_claim_code, settings::gm_only},
        ledger::{capped, close_open_hold_tx, ensure_holder_tx, held_secs, open_hold_tx},
        mqtt::BoxManager,
        state::AppState,
        teams::pick_random_team_tx,
    },
};

/// GPS Tag's rules, and what they reach outside the database.
#[derive(Clone)]
pub struct GpsTag {
    pub leptos_options: LeptosOptions,
    pub server_config: ServerConfig,
    pub boxes: BoxManager,
    pub comms: CommsQueue,
    /// Judges the proof teams send.
    pub worker: Worker,
}

impl GpsTag {
    /// GPS Tag with no Box, no messages and nothing to judge proof.
    #[cfg(test)]
    pub(crate) async fn offline(pool: &SqlitePool) -> Self {
        Self {
            leptos_options: LeptosOptions::builder().output_name("test").build(),
            server_config: ServerConfig::default(),
            boxes: BoxManager::offline(pool).await,
            comms: CommsQueue::new(pool.clone(), flow::server::EventBus::new()),
            worker: Worker::default(),
        }
    }

    /// The whole app's state: these rules' part of it, Flow's and Proof's.
    pub fn state(&self, flow: &Flow) -> AppState {
        AppState {
            leptos_options: self.leptos_options.clone(),
            flow: flow.clone(),
            server_config: self.server_config.clone(),
            boxes: self.boxes.clone(),
            comms: self.comms.clone(),
            proof: self.proof(flow),
            cards: Cards::new(flow.clone(), self.clone(), &self.server_config.packs_dir),
        }
    }

    /// Proof, asked for by the cards.
    fn proof(&self, flow: &Flow) -> Proof {
        let cards = CardAsker::new(Arc::new(self.clone()));
        Proof::new(flow.clone(), self.server_config.proof(), self.worker.clone()).asked_by(CARD, cards)
    }

    /// Tell pages and The Box what `changes` touched, once they're saved.
    fn publish(&self, game: i64, changes: Changes) -> After {
        let rules = self.clone();
        Box::new(move |flow| cards::publish_game(flow, &rules, game, &changes))
    }

    /// Tell The Box, once the change is saved.
    fn tell_the_box(&self, op: BoxOp) -> After {
        let boxes = self.boxes.clone();
        Box::new(move |_| boxes.report(BoxReport::Curses(vec![op])))
    }

    /// Wake the message queue once the change is saved.
    fn comms_changed(&self) -> After {
        let comms = self.comms.clone();
        Box::new(move |_| comms.notify_changed())
    }
}

/// Nothing counts while a game is paused or over, so the hold closes. Returns
/// what The Box has to hear: it stops enforcing its curses.
pub(crate) async fn stop_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    game: i64,
    now: i64,
    reason: HoldEndReason,
) -> Result<BoxOp> {
    close_open_hold_tx(tx, game, now, reason).await?;
    Ok(BoxOp::Resync)
}

/// The Hunted holds The Box again, with its curses and the time they have left.
pub(crate) async fn resume_tx(tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>, game: i64, now: i64) -> Result<BoxOp> {
    let hunted: Option<i64> = sqlx::query_scalar("SELECT hunted_team_id FROM game_sessions WHERE id = ?")
        .bind(game)
        .fetch_one(&mut **tx)
        .await?;
    let hunted = match hunted {
        Some(team) => team,
        None => pick_random_team_tx(tx, game).await?,
    };
    // The Gamemaster may have handed The Box to another team during the pause.
    // That team starts afresh, with its own immunity and capture count.
    let last: Option<i64> =
        sqlx::query_scalar("SELECT team_id FROM box_holds WHERE game_id = ? ORDER BY id DESC LIMIT 1")
            .bind(game)
            .fetch_optional(&mut **tx)
            .await?;
    let reason = match last == Some(hunted) {
        true => HoldStartReason::Resume,
        false => HoldStartReason::AdminOverride,
    };
    open_hold_tx(tx, game, hunted, now, reason, HoldEndReason::AdminOverride).await?;
    ensure_holder_tx(tx, game).await?;
    let paused: Option<i64> =
        sqlx::query_scalar("SELECT max(ended_at) FROM box_holds WHERE game_id = ? AND end_reason = 'paused'")
            .bind(game)
            .fetch_one(&mut **tx)
            .await?;
    if let Some(paused) = paused {
        proof::server::resumed(tx, game, paused, now).await?;
    }
    Ok(BoxOp::Resync)
}

#[async_trait]
impl Rules for GpsTag {
    async fn extra(&self, conn: &mut SqliteConnection, game: &Game) -> Result<Map<String, Value>> {
        let (hunted_team_id, tag_immunity_secs) =
            sqlx::query_as("SELECT hunted_team_id, tag_immunity_secs FROM game_sessions WHERE id = ?")
                .bind(game.id)
                .fetch_one(conn)
                .await?;
        Ok(to_extra(&BoxGame { hunted_team_id, tag_immunity_secs }))
    }

    async fn private(&self, conn: &mut SqliteConnection, game: &Game) -> Result<Map<String, Value>> {
        Ok(to_extra(&gm_only(conn, game).await?))
    }

    async fn not_ready(&self, conn: &mut SqliteConnection, game: i64) -> Result<Vec<String>> {
        let online = self.boxes.list_boxes().iter().any(|b| b.online);
        not_ready(conn, game, online).await
    }

    async fn activated(&self, tx: &mut Tx, game: Option<i64>, switched: bool) -> Result<After> {
        let code: Option<String> = sqlx::query_scalar("SELECT claim_code FROM game_sessions WHERE id = ?")
            .bind(game)
            .fetch_optional(&mut **tx)
            .await?;
        let (boxes, comms) = (self.boxes.clone(), self.comms.clone());
        Ok(Box::new(move |_| {
            if switched {
                // Spectators of the new game must never see what happened in the old one.
                boxes.clear_recent_events();
                comms.notify_changed();
            }
            if let Some(code) = code {
                boxes.sync_claim_nfc_all(&code);
            }
        }))
    }

    /// Pick the first Hunted, freeze the packs in play, deal, and start the
    /// first hold.
    async fn started(&self, tx: &mut Tx, game: &Game) -> Result<After> {
        let hunted = pick_random_team_tx(tx, game.id).await?;
        let code = generate_claim_code();
        sqlx::query("UPDATE game_sessions SET claim_code = ? WHERE id = ?")
            .bind(&code)
            .bind(game.id)
            .execute(&mut **tx)
            .await?;
        snapshot_game_packs_tx(tx, game.id, &self.server_config.packs_dir)
            .await
            .map_err(ServerFnError::new)?;
        cards::deal_tx(self, tx, game.id, unix_now(), &mut StdRng::from_os_rng()).await?;
        // Pack loading and dealing must not count towards the first hold.
        let now = unix_now();
        open_hold_tx(tx, game.id, hunted, now, HoldStartReason::GameStart, HoldEndReason::AdminOverride).await?;
        let boxes = self.boxes.clone();
        Ok(Box::new(move |_| boxes.sync_claim_nfc_all(&code)))
    }

    async fn paused(&self, tx: &mut Tx, game: i64, now: i64) -> Result<After> {
        Ok(self.tell_the_box(stop_tx(tx, game, now, HoldEndReason::Paused).await?))
    }

    async fn resumed(&self, tx: &mut Tx, game: i64, now: i64) -> Result<After> {
        let resumed = self.tell_the_box(resume_tx(tx, game, now).await?);
        let worker = self.worker.clone();
        Ok(Box::new(move |flow| {
            resumed(flow);
            // Evidence waits while a game is paused.
            worker.notify();
        }))
    }

    async fn completed(&self, tx: &mut Tx, game: i64, now: i64) -> Result<After> {
        let completed = self.tell_the_box(stop_tx(tx, game, now, HoldEndReason::Completed).await?);
        sqlx::query(
            "UPDATE comms_queue SET status = 'failed', last_error = 'Game completed'
             WHERE game_id = ? AND purpose = 'verify' AND status IN ('pending', 'sending')",
        )
        .bind(game)
        .execute(&mut **tx)
        .await?;
        let comms = self.comms_changed();
        Ok(Box::new(move |flow| {
            comms(flow);
            completed(flow);
        }))
    }

    async fn deleted(&self, game: i64) {
        remove_game_uploads(&self.server_config.uploads_dir, game).await;
        // Its curses went with it, so a Box still enforcing one should stop.
        self.boxes.report(BoxReport::Curses(vec![BoxOp::Resync]));
    }

    /// A team scores a point for each second it holds The Box.
    async fn earned(&self, conn: &mut SqliteConnection, game: i64, team: i64, now: i64) -> Result<i64> {
        held_secs(conn, game, team, now).await
    }

    async fn scores(&self, conn: &mut SqliteConnection, game: &Game, board: &mut Scoreboard) -> Result<()> {
        scores::add(conn, game, board).await
    }

    async fn log(&self, conn: &mut SqliteConnection, game: &Game, viewer: Viewer, log: &mut Log) -> Result<()> {
        super::log::add(conn, game, viewer, log).await
    }

    fn points(&self, points: i64) -> String {
        duration::short(points)
    }

    fn capped(&self, asked: i64, applied: i64) -> String {
        capped(asked, applied)
    }

    /// Each ending runs its card's hooks, so it goes through the card engine.
    async fn expire(&self, tx: &mut Tx, game: i64, now: i64) -> Result<After> {
        Ok(self.publish(game, cards::expire_due(self, tx, &mut StdRng::from_os_rng(), game, now).await?))
    }

    async fn games_due(&self, pool: &SqlitePool, now: i64) -> Result<Vec<i64>> {
        cards::games_due(pool, now).await
    }

    /// An effect waiting for its notice has no clock yet, and a deadline whose
    /// proof is being decided waits for the verdict.
    async fn next_due(&self, pool: &SqlitePool) -> Result<Option<i64>> {
        cards::next_due(pool).await
    }

    fn check_timer(&self, timer: &NewTimer<'_>) -> Result<()> {
        let refused = match TimedEffectKind::find(timer.kind) {
            Some(TimedEffectKind::Immunity) => "Tag immunity comes from the game settings and starts on capture",
            Some(TimedEffectKind::Hostile) if timer.target.is_none() => "Select a team for this curse",
            Some(_) => return Ok(()),
            None => "Unknown kind of effect",
        };
        Err(ServerFnError::new(refused))
    }

    async fn end_timer(&self, tx: &mut Tx, game: i64, timer: i64, status: TimerStatus, now: i64) -> Result<Option<After>> {
        let ended = cards::end_by_hand(self, tx, game, timer, status, now).await?;
        Ok(ended.map(|changes| self.publish(game, changes)))
    }

    async fn check_teams(&self, tx: &mut Tx, game: i64) -> Result<()> {
        ensure_holder_tx(tx, game).await
    }

    /// A late team holds the standing cards too, such as photo tag.
    async fn team_added(&self, tx: &mut Tx, game: &Game, _team: i64) -> Result<()> {
        cards::deal_standing_tx(tx, game.id, unix_now()).await
    }

    async fn send_code(&self, tx: &mut Tx, player: i64) -> Result<After> {
        queue_verification_tx(tx, player).await?;
        Ok(self.comms_changed())
    }

    async fn drop_code(&self, tx: &mut Tx, player: i64) -> Result<After> {
        cancel_verification_tx(tx, player).await?;
        Ok(self.comms_changed())
    }
}

async fn not_ready(conn: &mut SqliteConnection, game: i64, box_online: bool) -> Result<Vec<String>> {
    let packs: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM game_enabled_packs WHERE game_id = ?)")
        .bind(game)
        .fetch_one(conn)
        .await?;
    let mut problems = Vec::new();
    if !box_online {
        problems.push("The Box isn't connected, so claims and Box curses won't work yet.".into());
    }
    if !packs {
        problems.push("No card pack is switched on, so nobody will have cards.".into());
    }
    Ok(problems)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_start_wants_the_box_and_a_card_pack() {
        let pool = crate::server::test_pool().await;
        sqlx::raw_sql(
            "INSERT INTO game_sessions (id, game_name, is_active, status, spectator_code, claim_code)
             VALUES (1, 'G', 1, 'setup', 'S', 'C');",
        )
        .execute(&pool)
        .await
        .unwrap();
        let mut conn = pool.acquire().await.unwrap();
        assert_eq!(
            not_ready(&mut conn, 1, false).await.unwrap(),
            [
                "The Box isn't connected, so claims and Box curses won't work yet.",
                "No card pack is switched on, so nobody will have cards.",
            ]
        );
        sqlx::query("INSERT INTO game_enabled_packs (game_id, pack_id) VALUES (1, 'p')")
            .execute(&mut *conn)
            .await
            .unwrap();
        assert!(not_ready(&mut conn, 1, true).await.unwrap().is_empty());
    }
}
