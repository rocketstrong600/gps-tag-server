//! What the Gamemaster sets for each of a game's card types.
use flow::{
    model::Game,
    server::{
        games::{check_time_zone, set_time_zone},
        Flow,
    },
};
use leptos::prelude::ServerFnError;
use sqlx::{types::Json, SqliteConnection};

use crate::{
    card_type::sentence_start,
    model::{CardSettings, CardTypeSettings, GameSettings, MAX_HAND_LIMIT},
    rules::MysteryOdds,
    schema::CardKind,
};

/// Everything the Gamemaster sets for `game`'s cards.
pub async fn of_game(conn: &mut SqliteConnection, game: &Game) -> Result<GameSettings, sqlx::Error> {
    Ok(GameSettings { time_zone: game.time_zone.clone(), cards: load(conn, game.id).await? })
}

/// Save what the Gamemaster set, and say if it's the active game. One that has
/// started is refused, so the hands dealt and its settings stay in step.
pub async fn save(flow: &Flow, game: i64, new: GameSettings) -> Result<bool, ServerFnError> {
    let cards: Vec<_> = CardKind::all().map(|kind| new.cards.of(kind)).collect();
    cards.iter().try_for_each(check).map_err(ServerFnError::new)?;
    let time_zone = new.time_zone.as_deref().map(str::trim).filter(|zone| !zone.is_empty());
    let time_zone = time_zone.unwrap_or(&flow.config.time_zone);
    check_time_zone(time_zone).map_err(ServerFnError::new)?;

    let mut tx = flow.pool.begin_with("BEGIN IMMEDIATE").await?;
    let active = set_time_zone(&mut tx, game, time_zone).await?;
    store(&mut tx, game, cards).await?;
    tx.commit().await?;
    Ok(active)
}

/// A game's numbers for each of its card types, in their order.
pub async fn load(conn: &mut SqliteConnection, game: i64) -> Result<CardSettings, sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct Row {
        kind: String,
        hand_limit: Option<i64>,
        starting: i64,
        discard_fee: Option<i64>,
        odds_json: Option<Json<MysteryOdds>>,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT kind, hand_limit, starting, discard_fee, odds_json FROM game_card_types WHERE game_id = ?",
    )
    .bind(game)
    .fetch_all(conn)
    .await?;
    Ok(CardKind::all()
        .map(|kind| {
            let Some(row) = rows.iter().find(|row| row.kind == kind.id) else {
                // Added to the file since the game was made.
                return CardTypeSettings::new(kind);
            };
            CardTypeSettings {
                kind,
                hand_limit: row.hand_limit,
                starting: row.starting,
                discard_fee: row.discard_fee,
                odds: row.odds_json.as_ref().filter(|_| kind.is_mystery()).map(|odds| odds.0.clone()),
            }
        })
        .collect())
}

/// Store a game's numbers for its card types: the types' own for a new game,
/// then what the Gamemaster sets.
pub async fn store(
    conn: &mut SqliteConnection,
    game: i64,
    cards: impl IntoIterator<Item = CardTypeSettings>,
) -> Result<(), sqlx::Error> {
    for set in cards {
        sqlx::query(
            "INSERT OR REPLACE INTO game_card_types (game_id, kind, hand_limit, starting, discard_fee, odds_json)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(game)
        .bind(&set.kind.id)
        .bind(set.hand_limit)
        .bind(set.starting)
        .bind(set.discard_fee)
        .bind(set.odds.map(Json))
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Problems with one type's numbers, for the Gamemaster.
pub fn check(set: &CardTypeSettings) -> Result<(), String> {
    let kind = set.kind;
    match set.hand_limit {
        Some(limit) if !(1..=MAX_HAND_LIMIT).contains(&limit) => {
            let empty = match kind.runs_out() {
                true => String::new(),
                false => format!(". Leave the {} limit empty for no limit", kind.one()),
            };
            return Err(format!("Hand limits must be between 1 and {MAX_HAND_LIMIT}{empty}"));
        }
        None if kind.runs_out() => return Err(format!("{} need a hand limit", sentence_start(&kind.many()))),
        _ => {}
    }
    if set.starting != 0 && !kind.is_drawn() || !(0..=set.hand_limit.unwrap_or(MAX_HAND_LIMIT)).contains(&set.starting) {
        return Err(format!("Starting {} must be between zero and the {} hand limit", kind.many(), kind.one()));
    }
    if set.discard_fee.is_some_and(|fee| fee < -1) {
        return Err("Enter a non-negative discard fee or -1 to disable discarding".into());
    }
    if kind.discard_fee.is_none() && set.discard_fee.is_some() {
        return Err(format!("{} can't be discarded", kind.plural));
    }
    match (&set.odds, kind.is_mystery()) {
        (Some(odds), true) => odds.validate(&kind),
        (None, false) => Ok(()),
        _ => Err(format!("{} odds are missing or not needed", kind.name)),
    }
}
