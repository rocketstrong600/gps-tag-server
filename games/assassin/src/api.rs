//! What Assassin's own pages ask the server, and what tells them to ask again.
//! Everything else on them comes from Flow, Proof and Cards.
use card_studio::model::CardReview;
use flow::{
    events::LiveEvent,
    live::FeedKey,
    model::{Game, TeamAllocRule},
};
use leptos::prelude::*;
use proof::model::ReviewItem;
use serde::{Deserialize, Serialize};

#[cfg(feature = "ssr")]
use card_studio::server::{cards, new_game_tx, queued};
#[cfg(feature = "ssr")]
use flow::{
    api::auth::{require_admin, seat},
    events::FlowEvent,
    server::{
        flow,
        games::{create, game_on, NewGame},
    },
};
#[cfg(feature = "ssr")]
use proof::server::{proof, review};

/// What the proof of a catch is asked for by.
pub const CATCH: &str = "catch";
/// The one step of it. Proof approves each step of something once.
pub const PHOTO: &str = "photo";

/// Who a team is after, for that team.
#[cfg_attr(feature = "ssr", derive(sqlx::FromRow))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hunt {
    pub id: i64,
    pub target_id: i64,
    pub target: String,
    /// The last photo they sent of it waits for the Gamemaster.
    pub waiting: bool,
    /// Why that one was turned down.
    pub refused: Option<String>,
}

/// The team the player's is after.
#[server]
pub async fn get_hunt() -> Result<Hunt, ServerFnError> {
    let seat = seat().await?;
    let hunt = sqlx::query_as(
        "SELECT h.id, h.target_id, t.team_name AS target,
            coalesce(s.status IN ('pending', 'needs_review'), 0) AS waiting,
            CASE s.status WHEN 'rejected' THEN s.reason END AS refused
         FROM hunts h JOIN teams t ON t.id = h.target_id
         LEFT JOIN submissions s ON s.id =
            (SELECT max(id) FROM submissions WHERE asked_by = ? AND subject_id = h.id)
         WHERE h.team_id = ? AND h.caught_at IS NULL",
    )
    .bind(CATCH)
    .bind(seat.team)
    .fetch_optional(&flow()?.pool)
    .await?;
    hunt.ok_or_else(|| ServerFnError::new("Your team isn't after anyone"))
}

/// Every team, and the one it's after.
#[server]
pub async fn get_hunts(game_id: i64) -> Result<Vec<(String, String)>, ServerFnError> {
    require_admin().await?;
    let hunts = sqlx::query_as(
        "SELECT t.team_name, target.team_name
         FROM hunts h JOIN teams t ON t.id = h.team_id JOIN teams target ON target.id = h.target_id
         WHERE t.game_id = ? AND h.caught_at IS NULL ORDER BY t.team_name",
    );
    Ok(hunts.bind(game_id).fetch_all(&flow()?.pool).await?)
}

/// Something for the Gamemaster to check.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ToReview {
    Catch(ReviewItem),
    Card(CardReview),
}

/// What waits for the Gamemaster, oldest first.
#[server]
pub async fn get_review_queue(game_id: i64) -> Result<Vec<ToReview>, ServerFnError> {
    require_admin().await?;
    let proof = proof()?;
    let mut queue: Vec<_> =
        queued(&*cards()?.rules, &proof, game_id).await?.into_iter().map(ToReview::Card).collect();
    let mut conn = proof.flow.pool.acquire().await?;
    let sent = review::queue(&proof, &mut conn, game_id).await?;
    queue.extend(sent.into_iter().filter(|item| item.subject.asked_by == CATCH).map(ToReview::Catch));
    queue.sort_by_key(|item| match item {
        ToReview::Catch(item) => item.id,
        ToReview::Card(card) => card.attempt.id,
    });
    Ok(queue)
}

#[server]
pub async fn create_game(
    game_name: String,
    team_alloc_rule: TeamAllocRule,
    max_teams_rule: Option<i64>,
    starting_cash: Option<i64>,
) -> Result<Game, ServerFnError> {
    require_admin().await?;
    let flow = flow()?;
    let new = NewGame {
        name: &game_name,
        team_alloc_rule,
        max_teams: max_teams_rule,
        starting_cash: starting_cash.unwrap_or(0),
        time_zone: &flow.config.time_zone,
    };
    let mut tx = flow.pool.begin().await?;
    let id = create(&mut tx, new, &[]).await?;
    new_game_tx(&mut tx, id, &cards()?.packs_dir).await?;
    let game = game_on(&mut *tx, id).await?.ok_or_else(|| ServerFnError::new("Game not found"))?;
    tx.commit().await?;
    flow.events.emit_admins(FlowEvent::GameCreated { game_id: id });
    Ok(game)
}

/// What pages are told about hunts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HuntEvent {
    /// A team is after another one, or its photo was sent or judged. Only that
    /// team and the Gamemaster hear of it.
    HuntChanged { game_id: i64 },
}

impl From<HuntEvent> for LiveEvent {
    fn from(event: HuntEvent) -> Self {
        Self::new(&event)
    }
}

/// What a page reads of the hunts in a game.
pub fn hunts(game: i64) -> FeedKey {
    FeedKey("hunts", game, 0)
}

/// What each message makes stale, beside what Flow reads.
pub fn stale(event: &LiveEvent) -> Vec<FeedKey> {
    let ours = event.read().map(|HuntEvent::HuntChanged { game_id }| hunts(game_id));
    let parts = [card_studio::events::stale, proof::events::stale].map(|stale| stale(event));
    ours.into_iter().chain(parts.into_iter().flatten()).collect()
}
