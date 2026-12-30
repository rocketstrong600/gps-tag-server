//! Playing cards, and using them while they're in play. Each
//! action returns the table it produced and what it did in words, so the
//! player sees the result without waiting for the SSE refetch.
use flow::gps::Position;
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{
    card_table::{InstanceId, PlayRequest, TableState},
    model::Report,
};

#[cfg(feature = "ssr")]
use crate::server::{self, cards, Action, Found};
#[cfg(feature = "ssr")]
use flow::api::auth::{seat, Seat};

/// What a play or press did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlayOutcome {
    pub table: TableState,
    /// What happened, in words for the player.
    pub message: Option<String>,
    /// What the team learned from it, to draw on the card.
    #[serde(default)]
    pub learned: Option<Report>,
}

#[cfg(feature = "ssr")]
async fn act(seat: &Seat, action: Action) -> Result<PlayOutcome, ServerFnError> {
    let cards = cards()?;
    let found = action.found().cloned();
    let changes = cards.execute(&seat.token, seat.game, seat.team, action).await?;
    let table = cards.table_after(seat.game, seat.team).await?;
    let learned = match changes.learned {
        Some(id) => {
            let mut conn = cards.flow.pool.acquire().await?;
            let (only, found) = (Some(id), found.as_ref());
            server::reports(&*cards.rules, &mut conn, seat.game, seat.team, only, found).await?.pop()
        }
        None => None,
    };
    Ok(PlayOutcome {
        table,
        message: changes.played,
        learned,
    })
}

/// Play a card from the calling player's hand.
#[server(input = leptos::server_fn::codec::Json)]
pub async fn play_card(req: PlayRequest) -> Result<PlayOutcome, ServerFnError> {
    let (seat, cards) = (seat().await?, cards()?);
    let card = server::in_hand(&mut *cards.flow.pool.acquire().await?, seat.game, seat.team, req.instance_id).await?;
    let found = match card {
        Some(card) => cards.look_up(seat.game, seat.team, Some(&card)).await?,
        None => Found::default(),
    };
    act(&seat, Action::Play(req, found)).await
}

/// Use one charge of a card in play.
#[server(input = leptos::server_fn::codec::Json)]
pub async fn press_card(instance_id: InstanceId, fix: Position) -> Result<PlayOutcome, ServerFnError> {
    let seat = seat().await?;
    let found = cards()?.look_up(seat.game, seat.team, None).await?;
    act(&seat, Action::Press { instance_id, fix, found }).await
}

/// Pay off a card that's blocking a slot in the hand.
#[server]
pub async fn clear_blocker(instance_id: InstanceId) -> Result<PlayOutcome, ServerFnError> {
    let seat = seat().await?;
    act(&seat, Action::ClearBlocker { instance_id }).await
}

/// A player has card `instance_id` on screen, so the team has seen what it
/// asks: start any deadline on it that was waiting to be seen. The page calls
/// this only while it's visible.
#[server]
pub async fn acknowledge_card(instance_id: InstanceId) -> Result<(), ServerFnError> {
    let seat = seat().await?;
    let notice = server::Notice::OnScreen {
        team: seat.team,
        instance: instance_id,
    };
    server::notice(&cards()?, seat.game, notice).await
}

/// What the calling player's team has learned from its cards, newest first.
#[server]
pub async fn get_team_intel() -> Result<Vec<Report>, ServerFnError> {
    let (seat, cards) = (seat().await?, cards()?);
    let mut conn = cards.flow.pool.acquire().await?;
    server::reports(&*cards.rules, &mut conn, seat.game, seat.team, None, None).await
}
