//! A team's cards over the wire. Players act on their own team's table; the
//! Gamemaster reads and changes any team's. Every action returns the table it
//! produced, so the actor sees the result without waiting for the SSE refetch.
use std::collections::BTreeMap;

use card_studio::{
    card_table::{CardCatalog, InstanceId, OddsQuote, TableState},
    rules::CardGrant,
    schema::{CardActionSpec, CardDef, CardKind},
};
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

#[cfg(feature = "ssr")]
use crate::{
    api::{
        app_state,
        auth::{active_player_on, is_admin_on, require_admin},
        db,
    },
    models::GameStatus,
    server::{
        cards::{self, Action},
        cookies,
        games::game_on,
    },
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
    /// Backfire curses a reward grant gave the team, by instance.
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

/// A card in a game's snapshot that the Gamemaster can grant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GameCard {
    pub game_card_id: i64,
    pub pack_id: String,
    pub card: CardDef,
    /// Copies in the deck or discard pile, for a type that runs out.
    pub available: u32,
}

/// A backfire still in play on the team that bought it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackfireAlert {
    pub team_id: i64,
    pub instance_id: InstanceId,
    pub title: String,
}

/// The caller's seat at the table: the session that acts and where it sits.
#[cfg(feature = "ssr")]
pub(crate) struct Seat {
    pub token: String,
    pub game: i64,
    pub team: i64,
}

#[cfg(feature = "ssr")]
pub(crate) async fn seat() -> Result<Seat, ServerFnError> {
    let unauthorized = || ServerFnError::new("Unauthorized");
    let token = cookies::get_cookie(cookies::PLAYER_COOKIE)
        .await?
        .ok_or_else(unauthorized)?;
    let player = active_player_on(&db()?).await?.ok_or_else(unauthorized)?;
    if !player.number_confirmed {
        return Err(ServerFnError::new("Phone number not confirmed"));
    }
    let team = player
        .team_id
        .ok_or_else(|| ServerFnError::new("You're not on a team yet"))?;
    Ok(Seat {
        token,
        game: player.game_id,
        team,
    })
}

#[cfg(feature = "ssr")]
async fn admin_token() -> Result<String, ServerFnError> {
    cookies::get_cookie(cookies::ADMIN_COOKIE)
        .await?
        .ok_or_else(|| ServerFnError::new("Unauthorized"))
}

/// A team's table in one read transaction, or `None` before the game starts.
#[cfg(feature = "ssr")]
pub(crate) async fn read_table(game: i64, team: i64) -> Result<Option<TableState>, ServerFnError> {
    let mut tx = db()?.begin().await?;
    match game_on(&mut *tx, game).await? {
        Some(session) if session.status != GameStatus::Setup => {
            Ok(Some(cards::table(&mut tx, &session, team).await?))
        }
        _ => Ok(None),
    }
}

#[cfg(feature = "ssr")]
async fn read_gm_table(game: i64, team: i64) -> Result<Option<GmTable>, ServerFnError> {
    let mut tx = db()?.begin().await?;
    match game_on(&mut *tx, game).await? {
        Some(session) if session.status != GameStatus::Setup => Ok(Some(GmTable {
            table: {
                // An answer that came back is the team's own to look at.
                let mut table = cards::table(&mut tx, &session, team).await?;
                table.cards.retain(|card| !card.returned());
                table
            },
            definitions: cards::definitions(&mut tx, game, team).await?,
        })),
        _ => Ok(None),
    }
}

#[cfg(feature = "ssr")]
async fn act(action: Action) -> Result<TableState, ServerFnError> {
    let seat = seat().await?;
    cards::execute(&app_state()?, &seat.token, seat.game, seat.team, action).await?;
    read_table(seat.game, seat.team)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))
}

#[cfg(feature = "ssr")]
async fn gm_act(
    game_id: i64,
    team_id: i64,
    action: Action,
) -> Result<GmCardOutcome, ServerFnError> {
    let token = admin_token().await?;
    let changes = cards::execute(&app_state()?, &token, game_id, team_id, action).await?;
    let table = read_gm_table(game_id, team_id)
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
    let mut conn = db()?.acquire().await?;
    let allowed = is_admin_on(&mut *conn).await?
        || active_player_on(&mut *conn)
            .await?
            .is_some_and(|player| player.game_id == game_id);
    if !allowed {
        return Err(ServerFnError::new("Unauthorized"));
    }
    cards::catalog(&mut conn, game_id).await
}

/// The calling player's team table, or `None` before the game starts.
#[server]
pub async fn get_team_table() -> Result<Option<TableState>, ServerFnError> {
    let seat = seat().await?;
    read_table(seat.game, seat.team).await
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

/// Lock in the challenge that unlocks claiming The Box, for the claim lock
/// (`ClaimLock::id`) it was chosen for.
#[server]
pub async fn pick_mandatory_challenge(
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
    let seat = seat().await?;
    let mut tx = db()?.begin().await?;
    let session = game_on(&mut *tx, seat.game)
        .await?
        .ok_or_else(|| ServerFnError::new("Game not found"))?;
    cards::mystery_preview(&mut tx, &session, seat.team, kind, spend).await
}

/// Any team's table with the full card definitions, or `None` before the game
/// starts.
#[server]
pub async fn admin_get_team_table(
    game_id: i64,
    team_id: i64,
) -> Result<Option<GmTable>, ServerFnError> {
    require_admin().await?;
    read_gm_table(game_id, team_id).await
}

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
    .fetch_all(&db()?)
    .await?)
}

#[server]
pub async fn admin_acknowledge_card_notice(game_id: i64, id: i64) -> Result<(), ServerFnError> {
    require_admin().await?;
    sqlx::query(
        "UPDATE game_card_notices SET acknowledged_at = unixepoch()
        WHERE game_id = ? AND id = ? AND acknowledged_at IS NULL",
    )
    .bind(game_id)
    .bind(id)
    .execute(&db()?)
    .await?;
    crate::api::events()?.emit_admins(crate::models::ServerEvent::CardNoticesChanged { game_id });
    Ok(())
}

/// Backfires still in effect on any team.
#[server]
pub async fn admin_list_backfires(game_id: i64) -> Result<Vec<BackfireAlert>, ServerFnError> {
    require_admin().await?;
    cards::backfires(&mut *db()?.acquire().await?, game_id).await
}

/// Every card in a started game's snapshot, for the grant picker.
#[server]
pub async fn admin_list_game_cards(game_id: i64) -> Result<Vec<GameCard>, ServerFnError> {
    require_admin().await?;
    cards::game_cards(&mut *db()?.acquire().await?, game_id).await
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
