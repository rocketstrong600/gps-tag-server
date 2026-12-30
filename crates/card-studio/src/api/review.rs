//! The Gamemaster's review queue: evidence the Decision Model was unsure of or
//! couldn't check, cards only the Gamemaster reviews, and appeals. Rulings go
//! to [`proof::api::admin_review_submission`].
use leptos::prelude::*;

use crate::model::CardReview;

#[cfg(feature = "ssr")]
use crate::server::{cards, queued};
#[cfg(feature = "ssr")]
use flow::api::auth::require_admin;
#[cfg(feature = "ssr")]
use proof::server::proof;

/// The queue, oldest first.
#[server]
pub async fn admin_review_queue(game_id: i64) -> Result<Vec<CardReview>, ServerFnError> {
    require_admin().await?;
    queued(&*cards()?.rules, &proof()?, game_id).await
}
