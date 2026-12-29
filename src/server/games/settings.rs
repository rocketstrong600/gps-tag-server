use card_studio::{card_type::sentence_start, schema::CardKind};
use leptos::prelude::ServerFnError;
use sqlx::{types::Json, SqliteConnection, SqlitePool};

use crate::{
    api::games::MAX_HAND_LIMIT,
    models::{CardTypeSettings, GameSession, GameSettings},
};

/// Read the GM-only fields in the same transaction as the public game data.
pub(crate) async fn load(
    conn: &mut SqliteConnection,
    game: &GameSession,
) -> Result<(GameSettings, String, String), sqlx::Error> {
    let (spectator_code, claim_code) =
        sqlx::query_as("SELECT spectator_code, claim_code FROM game_sessions WHERE id = ?")
            .bind(game.id)
            .fetch_one(&mut *conn)
            .await?;
    let settings = GameSettings {
        time_zone: game.time_zone.clone(),
        cards: cards(conn, game.id).await?,
    };
    Ok((settings, spectator_code, claim_code))
}

/// A game's numbers for each of its card types, in their order.
pub(crate) async fn cards(conn: &mut SqliteConnection, game: i64) -> Result<Vec<CardTypeSettings>, sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct Row {
        kind: String,
        hand_limit: Option<i64>,
        starting: i64,
        discard_fee: Option<i64>,
        odds_json: Option<Json<card_studio::rules::MysteryOdds>>,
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
pub(crate) async fn store(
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
fn check(set: &CardTypeSettings) -> Result<(), String> {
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

pub(crate) async fn save(
    pool: &SqlitePool,
    game_id: i64,
    settings: GameSettings,
    default_zone: &str,
) -> Result<bool, ServerFnError> {
    let cards: Vec<_> = CardKind::all().map(|kind| settings.of(kind)).collect();
    cards.iter().try_for_each(check).map_err(ServerFnError::new)?;
    let time_zone = settings
        .time_zone
        .as_deref()
        .map(str::trim)
        .filter(|tz| !tz.is_empty())
        .unwrap_or(default_zone);
    crate::server::config::check_time_zone(time_zone).map_err(ServerFnError::new)?;

    // Test the status in the write itself so a simultaneous game start cannot
    // leave the dealt hand and its settings out of sync.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let active = sqlx::query_scalar(
        "UPDATE game_sessions SET time_zone = ? WHERE id = ? AND status = 'setup' RETURNING is_active",
    )
    .bind(time_zone)
    .bind(game_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ServerFnError::new("Game settings can only change during setup"))?;
    store(&mut tx, game_id, cards).await?;
    tx.commit().await?;
    Ok(active)
}

#[cfg(test)]
mod tests {
    use super::*;
    use card_studio::rules::{MysteryOdds, MysteryStep};

    fn set<'a>(settings: &'a mut GameSettings, kind: &str) -> &'a mut CardTypeSettings {
        settings.cards.iter_mut().find(|s| s.kind.id == kind).unwrap()
    }

    async fn read(pool: &SqlitePool) -> GameSettings {
        let game = crate::server::games::game_on(pool, 1).await.unwrap().unwrap();
        let mut conn = pool.acquire().await.unwrap();
        load(&mut conn, &game).await.unwrap().0
    }

    #[tokio::test]
    async fn card_settings_use_the_shared_defaults_and_lock_on_start() {
        let pool = crate::server::test_pool().await;
        sqlx::query("INSERT INTO game_sessions (game_name, spectator_code, claim_code) VALUES ('Test','s','c')")
            .execute(&pool).await.unwrap();
        let mut settings = read(&pool).await;
        let numbers: Vec<_> =
            settings.cards.iter().map(|s| (s.kind.id.as_str(), s.hand_limit, s.starting, s.discard_fee)).collect();
        assert_eq!(numbers, [
            ("challenge", Some(5), 3, Some(20)),
            ("curse", Some(3), 0, Some(20)),
            ("powerup", None, 0, None),
        ]);
        let odds = set(&mut settings, "curse").odds.clone().unwrap();
        assert_eq!((odds.min_spend(), odds.max_spend(), odds.rarity_sigma), (50, 350, 22.0));
        let challenge = set(&mut settings, "challenge");
        challenge.starting = 0;
        challenge.discard_fee = Some(-1);
        challenge.hand_limit = Some(2);
        set(&mut settings, "powerup").hand_limit = Some(3);
        settings.time_zone = Some("Australia/Brisbane".into());
        set(&mut settings, "curse").discard_fee = Some(35);
        set(&mut settings, "curse").odds = Some(MysteryOdds {
            steps: vec![
                MysteryStep {
                    spend: 65,
                    rarity: 16.5,
                    backfire: 0.07,
                },
                MysteryStep {
                    spend: 185,
                    rarity: 70.0,
                    backfire: 0.65,
                },
            ],
            rarity_sigma: 18.5,
        });
        assert!(!save(&pool, 1, settings.clone(), "UTC").await.unwrap());
        assert_eq!(read(&pool).await, settings);

        type Change = fn(&mut CardTypeSettings);
        let refused: [(&str, Change, &str); 9] = [
            ("curse", |s| s.odds.as_mut().unwrap().steps[0].spend = 185, "different spend"),
            ("challenge", |s| s.starting = 3, "Starting challenges must be between zero and the challenge hand limit"),
            ("challenge", |s| s.discard_fee = Some(-2), "non-negative discard fee"),
            ("curse", |s| s.discard_fee = Some(-2), "non-negative discard fee"),
            ("powerup", |s| s.hand_limit = Some(51), "between 1 and 50"),
            ("curse", |s| s.hand_limit = None, "Curses need a hand limit"),
            ("curse", |s| s.starting = 1, "Starting curses"),
            ("curse", |s| s.odds = None, "Curse odds are missing"),
            ("powerup", |s| s.discard_fee = Some(5), "Power-ups can't be discarded"),
        ];
        for (kind, change, problem) in refused {
            let mut bad = settings.clone();
            change(set(&mut bad, kind));
            let error = save(&pool, 1, bad, "UTC").await.unwrap_err().to_string();
            assert!(error.contains(problem), "{error}");
        }

        for status in ["running", "paused", "completed"] {
            sqlx::query("UPDATE game_sessions SET status = ?")
                .bind(status)
                .execute(&pool)
                .await
                .unwrap();
            let mut changed = settings.clone();
            set(&mut changed, "challenge").starting = 1;
            assert!(save(&pool, 1, changed, "UTC").await.is_err());
            assert_eq!(read(&pool).await, settings);
        }
    }
}
