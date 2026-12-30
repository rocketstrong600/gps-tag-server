//! A team's cards over the wire. Players act on their own team's table; the
//! Gamemaster reads and changes any team's. Every action returns the table it
//! produced, so the actor sees the result without waiting for the SSE refetch.
use std::collections::BTreeMap;

use leptos::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{
    card_table::{CardCatalog, InstanceId, OddsQuote, TableState},
    model::{BackfireAlert, GameCard},
    rules::CardGrant,
    schema::{CardActionSpec, CardDef, CardKind},
};

#[cfg(feature = "ssr")]
use crate::{
    events::CardEvent,
    server::{self, cards, Action, Cards, Session},
};
#[cfg(feature = "ssr")]
use flow::{
    api::auth::{active_player_on, is_admin_on, require_admin, seat},
    model::GameStatus,
    server::cookies,
};

/// A team's table as the Gamemaster sees it: the player view plus the full
/// definitions behind each open card. The only place GM notes are sent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GmTable {
    pub table: TableState,
    pub definitions: BTreeMap<InstanceId, CardDef>,
}

/// What a Gamemaster's change did beyond the table itself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GmCardOutcome {
    pub table: GmTable,
    /// Backfires a reward gave the team, by instance.
    pub backfires: Vec<InstanceId>,
    /// Reward grants the stock couldn't fully cover.
    pub shortfalls: Vec<GrantShortfall>,
    /// Custom actions the server can't run, for the Gamemaster to run by hand.
    pub deferred: Vec<CardActionSpec>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrantShortfall {
    pub grant: CardGrant,
    pub missing: u16,
}

#[cfg(feature = "ssr")]
impl Cards {
    /// A team's table in one read transaction, or `None` before the game starts.
    pub async fn table(&self, game: i64, team: i64) -> Result<Option<TableState>, ServerFnError> {
        let mut tx = self.flow.pool.begin().await?;
        let session = Session::load(&*self.rules, &mut tx, game).await?;
        match session.status {
            GameStatus::Setup => Ok(None),
            _ => Ok(Some(server::table(&mut tx, &session, team).await?)),
        }
    }

    /// The table a change left its team with.
    pub(super) async fn table_after(&self, game: i64, team: i64) -> Result<TableState, ServerFnError> {
        self.table(game, team).await?.ok_or_else(|| ServerFnError::new("Game not found"))
    }
}

#[cfg(feature = "ssr")]
async fn read_gm_table(cards: &Cards, game: i64, team: i64) -> Result<Option<GmTable>, ServerFnError> {
    let mut tx = cards.flow.pool.begin().await?;
    let session = Session::load(&*cards.rules, &mut tx, game).await?;
    if session.status == GameStatus::Setup {
        return Ok(None);
    }
    let mut table = server::table(&mut tx, &session, team).await?;
    // An answer that came back is the team's own to look at.
    table.cards.retain(|card| !card.returned());
    let definitions = server::definitions(&mut tx, game, team).await?;
    Ok(Some(GmTable { table, definitions }))
}

#[cfg(feature = "ssr")]
async fn act(action: Action) -> Result<TableState, ServerFnError> {
    let (seat, cards) = (seat().await?, cards()?);
    cards.execute(&seat.token, seat.game, seat.team, action).await?;
    cards.table_after(seat.game, seat.team).await
}

#[cfg(feature = "ssr")]
async fn gm_act(
    game_id: i64,
    team_id: i64,
    action: Action,
) -> Result<GmCardOutcome, ServerFnError> {
    let token = cookies::get_cookie(cookies::ADMIN_COOKIE)
        .await?
        .ok_or_else(|| ServerFnError::new("Unauthorized"))?;
    let cards = cards()?;
    let changes = cards.execute(&token, game_id, team_id, action).await?;
    let table = read_gm_table(&cards, game_id, team_id)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    Ok(GmCardOutcome {
        table,
        backfires: changes.backfires,
        shortfalls: changes
            .shortfalls
            .into_iter()
            .map(|(grant, missing)| GrantShortfall { grant, missing })
            .collect(),
        deferred: changes.deferred,
    })
}

/// Templates, fonts and channels for a started game's packs. They never change
/// once the game starts, so clients fetch this once per game.
#[server]
pub async fn get_card_catalog(game_id: i64) -> Result<CardCatalog, ServerFnError> {
    let mut conn = cards()?.flow.pool.acquire().await?;
    let allowed = is_admin_on(&mut *conn).await?
        || active_player_on(&mut *conn)
            .await?
            .is_some_and(|player| player.game_id == game_id);
    if !allowed {
        return Err(ServerFnError::new("Unauthorized"));
    }
    server::catalog(&mut conn, game_id).await
}

/// The calling player's team table, or `None` before the game starts.
#[server]
pub async fn get_team_table() -> Result<Option<TableState>, ServerFnError> {
    let seat = seat().await?;
    cards()?.table(seat.game, seat.team).await
}

/// Draw one card of `kind` from its pile, for free.
#[server]
pub async fn draw_card(kind: CardKind) -> Result<TableState, ServerFnError> {
    act(Action::Draw(kind)).await
}

/// Buy a card unseen, for the spend and at the odds quoted.
#[server(input = leptos::server_fn::codec::Json)]
pub async fn buy_unseen(quote: OddsQuote) -> Result<TableState, ServerFnError> {
    act(Action::BuyUnseen(quote)).await
}

/// Buy a card face up. `card_id` is a `ShopOffer::card_id` from the team's
/// table.
#[server]
pub async fn buy_card(card_id: String) -> Result<TableState, ServerFnError> {
    let game_card_id = card_id
        .parse()
        .map_err(|_| ServerFnError::new("Unknown card"))?;
    act(Action::Buy { game_card_id }).await
}

/// Throw away a card the team doesn't have to do, or hasn't played, for the
/// game's fee for its type.
#[server]
pub async fn discard_card(instance_id: InstanceId) -> Result<TableState, ServerFnError> {
    act(Action::Discard { instance_id }).await
}

/// Put away a card that came back with an answer. The answer stays in the
/// team's log.
#[server]
pub async fn put_away_card(instance_id: InstanceId) -> Result<TableState, ServerFnError> {
    act(Action::PutAway { instance_id }).await
}

/// Lock in the card that lets the team claim again once it's done, for the
/// claim lock (`ClaimLock::id`) it was chosen for.
#[server]
pub async fn pick_mandatory_card(
    instance_id: InstanceId,
    lock_id: i64,
) -> Result<TableState, ServerFnError> {
    act(Action::PickMandatory { instance_id, lock_id }).await
}

/// A mystery shop's rarity and backfire bands for `spend` against the live
/// deck, pricing anything below the minimum at the minimum, quoted with the
/// spend and the shop revision they hold for.
#[server]
pub async fn preview_odds(kind: CardKind, spend: i64) -> Result<OddsQuote, ServerFnError> {
    let (seat, cards) = (seat().await?, cards()?);
    let mut tx = cards.flow.pool.begin().await?;
    let session = Session::load(&*cards.rules, &mut tx, seat.game).await?;
    server::mystery_preview(&mut tx, &session, seat.team, kind, spend).await
}

/// Any team's table with the full card definitions, or `None` before the game
/// starts.
#[server]
pub async fn admin_get_team_table(
    game_id: i64,
    team_id: i64,
) -> Result<Option<GmTable>, ServerFnError> {
    require_admin().await?;
    read_gm_table(&cards()?, game_id, team_id).await
}

/// Something the Gamemaster is asked to look at.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::FromRow))]
pub struct CardNotice {
    pub id: i64,
    pub team_id: i64,
    pub reason: String,
    pub message: String,
}

#[server]
pub async fn admin_card_notices(game_id: i64) -> Result<Vec<CardNotice>, ServerFnError> {
    require_admin().await?;
    Ok(sqlx::query_as(
        "SELECT id, team_id, reason, message FROM game_card_notices
        WHERE game_id = ? AND acknowledged_at IS NULL ORDER BY id",
    )
    .bind(game_id)
    .fetch_all(&cards()?.flow.pool)
    .await?)
}

#[server]
pub async fn admin_acknowledge_card_notice(game_id: i64, id: i64) -> Result<(), ServerFnError> {
    require_admin().await?;
    let flow = cards()?.flow;
    sqlx::query(
        "UPDATE game_card_notices SET acknowledged_at = unixepoch()
        WHERE game_id = ? AND id = ? AND acknowledged_at IS NULL",
    )
    .bind(game_id)
    .bind(id)
    .execute(&flow.pool)
    .await?;
    flow.events.emit_admins(CardEvent::CardNoticesChanged { game_id });
    Ok(())
}

/// Backfires still in effect on any team.
#[server]
pub async fn admin_list_backfires(game_id: i64) -> Result<Vec<BackfireAlert>, ServerFnError> {
    require_admin().await?;
    server::backfires(&mut *cards()?.flow.pool.acquire().await?, game_id).await
}

/// Every card in a started game's snapshot, for the grant picker.
#[server]
pub async fn admin_list_game_cards(game_id: i64) -> Result<Vec<GameCard>, ServerFnError> {
    require_admin().await?;
    server::game_cards(&mut *cards()?.flow.pool.acquire().await?, game_id).await
}

/// Give a team a specific card, even past its hand limit.
#[server]
pub async fn admin_grant_card(
    game_id: i64,
    team_id: i64,
    game_card_id: i64,
) -> Result<GmCardOutcome, ServerFnError> {
    gm_act(game_id, team_id, Action::Grant { game_card_id }).await
}

/// Take a card out of a team's hand.
#[server]
pub async fn admin_remove_card(
    game_id: i64,
    team_id: i64,
    instance_id: InstanceId,
) -> Result<GmCardOutcome, ServerFnError> {
    gm_act(game_id, team_id, Action::Remove { instance_id }).await
}

/// Approve a checkpoint and pay its reward; approving the last one also
/// completes the card. With no `checkpoint`, complete a card that has no
/// checkpoints left to approve. The options answer the checkpoint's and the
/// card's choices. Repeating an approval changes nothing.
#[server]
pub async fn admin_approve_card(
    game_id: i64,
    team_id: i64,
    instance_id: InstanceId,
    checkpoint: Option<String>,
    checkpoint_option: Option<String>,
    completion_option: Option<String>,
) -> Result<GmCardOutcome, ServerFnError> {
    let action = Action::Approve {
        instance_id,
        checkpoint,
        checkpoint_option,
        completion_option,
    };
    gm_act(game_id, team_id, action).await
}
