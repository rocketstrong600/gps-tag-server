use card_studio::{schema::CardKind, server::settings};
use flow::server::games::{check_time_zone, set_time_zone};
use leptos::prelude::ServerFnError;
use sqlx::{SqliteConnection, SqlitePool};

use crate::models::{GameSession, GameSettings};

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
        cards: settings::load(conn, game.id).await?,
    };
    Ok((settings, spectator_code, claim_code))
}

pub(crate) async fn save(
    pool: &SqlitePool,
    game_id: i64,
    new: GameSettings,
    default_zone: &str,
) -> Result<bool, ServerFnError> {
    let cards: Vec<_> = CardKind::all().map(|kind| new.cards.of(kind)).collect();
    cards.iter().try_for_each(settings::check).map_err(ServerFnError::new)?;
    let time_zone = new
        .time_zone
        .as_deref()
        .map(str::trim)
        .filter(|tz| !tz.is_empty())
        .unwrap_or(default_zone);
    check_time_zone(time_zone).map_err(ServerFnError::new)?;

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    // This refuses a game that has started, so the hand dealt and its settings
    // stay in step.
    let active = set_time_zone(&mut tx, game_id, time_zone).await?;
    settings::store(&mut tx, game_id, cards).await?;
    tx.commit().await?;
    Ok(active)
}

#[cfg(test)]
mod tests {
    use super::*;
    use card_studio::{model::CardTypeSettings, rules::{MysteryOdds, MysteryStep}};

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
