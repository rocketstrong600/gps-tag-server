//! The Gamemaster's review queue: evidence the Decision Model was unsure of or
//! couldn't check, cards only the Gamemaster reviews, and appeals. Rulings go
//! to [`proof::api::admin_review_submission`].
use card_studio::model::CardReview;
use leptos::prelude::*;

#[cfg(feature = "ssr")]
use crate::{
    api::{app_state, auth::require_admin},
    server::cards::queued,
};

/// The queue, oldest first.
#[server]
pub async fn admin_review_queue(game_id: i64) -> Result<Vec<CardReview>, ServerFnError> {
    require_admin().await?;
    let state = app_state()?;
    queued(&*state.cards.rules, &state.proof, game_id).await
}
