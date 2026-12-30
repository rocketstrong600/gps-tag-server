//! What Flow asks GPS Tag as a game goes along.
use async_trait::async_trait;
use flow::server::{
    rules::{After, Tx},
    unix_now, Rules,
};
use serde_json::{json, Map, Value};
use sqlx::SqliteConnection;

use super::Result;
use crate::{
    models::Game,
    server::{
        cards,
        comms::{cancel_verification_tx, queue_verification_tx, CommsQueue},
        ledger::ensure_holder_tx,
    },
};

/// GPS Tag's rules, and what they reach outside the database.
pub struct GpsTag {
    pub comms: CommsQueue,
}

#[async_trait]
impl Rules for GpsTag {
    async fn extra(&self, conn: &mut SqliteConnection, game: &Game) -> Result<Map<String, Value>> {
        let (hunted, immunity): (Option<i64>, i64) =
            sqlx::query_as("SELECT hunted_team_id, tag_immunity_secs FROM game_sessions WHERE id = ?")
                .bind(game.id)
                .fetch_one(conn)
                .await?;
        Ok(Map::from_iter([
            ("hunted_team_id".into(), json!(hunted)),
            ("tag_immunity_secs".into(), json!(immunity)),
        ]))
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

impl GpsTag {
    /// Wake the message queue once the change is saved.
    fn comms_changed(&self) -> After {
        let comms = self.comms.clone();
        Box::new(move |_| comms.notify_changed())
    }
}
