//! The Gamemaster's review queue: evidence the Decision Model was unsure of or
//! couldn't check, cards only the Gamemaster reviews, and appeals. Rulings go
//! to [`proof::api::admin_review_submission`].
use card_studio::card_table::CardFace;
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

#[cfg(feature = "ssr")]
use crate::{
    api::{app_state, auth::require_admin},
    server::cards::queued,
};

/// One attempt waiting for the Gamemaster, and the card it's for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReviewItem {
    pub attempt: proof::model::ReviewItem,
    /// Who held The Box at the time, even if it has since changed hands.
    pub hunted_team_id: Option<i64>,
    /// The card as the team holds it.
    pub face: CardFace,
    pub card_title: String,
    /// The checkpoint's label, on a card with several.
    pub step: Option<String>,
}

/// The queue, oldest first.
#[server]
pub async fn admin_review_queue(game_id: i64) -> Result<Vec<ReviewItem>, ServerFnError> {
    require_admin().await?;
    queued(&app_state()?.proof, game_id).await
}
