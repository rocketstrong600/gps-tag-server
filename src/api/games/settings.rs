use card_studio::rules::ShopSettings;
use leptos::prelude::ServerFnError;
use sqlx::{Row, SqliteConnection, SqlitePool};

use super::{GameSession, GameSettings, MAX_HAND_LIMIT};

/// Read the GM-only fields in the same transaction as the public game data.
pub(crate) async fn load(
    conn: &mut SqliteConnection,
    game: &GameSession,
) -> Result<(GameSettings, String, String), sqlx::Error> {
    let row = sqlx::query(
        "SELECT spectator_code, claim_code, starting_challenges, challenge_discard_fee,
                min_curse_cost, curse_spend_scale, curse_rarity_floor, curse_rarity_sigma,
                curse_backfire_base, curse_backfire_max, curse_backfire_rate
         FROM game_sessions WHERE id = ?",
    )
    .bind(game.id)
    .fetch_one(conn)
    .await?;
    let settings = GameSettings {
        challenge_hand_limit: game.challenge_hand_limit,
        curse_hand_limit: game.curse_hand_limit,
        powerup_hand_limit: game.powerup_hand_limit,
        time_zone: game.time_zone.clone(),
        starting_challenges: row.try_get("starting_challenges")?,
        challenge_discard_fee: row.try_get("challenge_discard_fee")?,
        shop: ShopSettings {
            min_curse_cost: row.try_get("min_curse_cost")?,
            curse_spend_scale: row.try_get("curse_spend_scale")?,
            curse_rarity_floor: row.try_get("curse_rarity_floor")?,
            curse_rarity_sigma: row.try_get("curse_rarity_sigma")?,
            curse_backfire_base: row.try_get("curse_backfire_base")?,
            curse_backfire_max: row.try_get("curse_backfire_max")?,
            curse_backfire_rate: row.try_get("curse_backfire_rate")?,
        },
    };
    Ok((
        settings,
        row.try_get("spectator_code")?,
        row.try_get("claim_code")?,
    ))
}

pub(super) async fn save(
    pool: &SqlitePool,
    game_id: i64,
    settings: GameSettings,
    default_zone: &str,
) -> Result<bool, ServerFnError> {
    let limit_ok = |n: i64| (1..=MAX_HAND_LIMIT).contains(&n);
    if !limit_ok(settings.challenge_hand_limit)
        || !limit_ok(settings.curse_hand_limit)
        || settings.powerup_hand_limit.is_some_and(|n| !limit_ok(n))
    {
        return Err(ServerFnError::new(format!(
            "Hand limits must be between 1 and {MAX_HAND_LIMIT}. Leave the power-up limit empty for no limit."
        )));
    }
    if !(0..=settings.challenge_hand_limit).contains(&settings.starting_challenges) {
        return Err(ServerFnError::new(
            "Starting challenges must be between zero and the challenge hand limit",
        ));
    }
    if settings.challenge_discard_fee < -1 {
        return Err(ServerFnError::new(
            "Enter a non-negative discard fee or -1 to disable discarding",
        ));
    }
    let time_zone = settings
        .time_zone
        .as_deref()
        .map(str::trim)
        .filter(|tz| !tz.is_empty())
        .unwrap_or(default_zone);
    crate::server::config::check_time_zone(time_zone).map_err(ServerFnError::new)?;
    let shop = settings.shop;
    shop.validate().map_err(ServerFnError::new)?;

    // Test the status in the write itself so a simultaneous game start cannot
    // leave the dealt hand and its settings out of sync.
    sqlx::query_scalar(
        "UPDATE game_sessions
         SET challenge_hand_limit = ?, curse_hand_limit = ?, powerup_hand_limit = ?,
             time_zone = ?, starting_challenges = ?, challenge_discard_fee = ?,
             min_curse_cost = ?, curse_spend_scale = ?, curse_rarity_floor = ?,
             curse_rarity_sigma = ?, curse_backfire_base = ?, curse_backfire_max = ?,
             curse_backfire_rate = ?
         WHERE id = ? AND status = 'setup' RETURNING is_active",
    )
    .bind(settings.challenge_hand_limit)
    .bind(settings.curse_hand_limit)
    .bind(settings.powerup_hand_limit)
    .bind(time_zone)
    .bind(settings.starting_challenges)
    .bind(settings.challenge_discard_fee)
    .bind(shop.min_curse_cost)
    .bind(shop.curse_spend_scale)
    .bind(shop.curse_rarity_floor)
    .bind(shop.curse_rarity_sigma)
    .bind(shop.curse_backfire_base)
    .bind(shop.curse_backfire_max)
    .bind(shop.curse_backfire_rate)
    .bind(game_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| ServerFnError::new("Game settings can only change during setup"))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn read(pool: &SqlitePool) -> GameSettings {
        let game = crate::api::games::game_on(pool, 1).await.unwrap().unwrap();
        let mut conn = pool.acquire().await.unwrap();
        load(&mut conn, &game).await.unwrap().0
    }

    #[tokio::test]
    async fn card_settings_use_the_shared_defaults_and_lock_on_start() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
        sqlx::query("INSERT INTO game_sessions (game_name, spectator_code, claim_code) VALUES ('Test','s','c')")
            .execute(&pool).await.unwrap();
        let mut settings = read(&pool).await;
        assert_eq!(settings.starting_challenges, 3);
        assert_eq!(settings.challenge_discard_fee, 20);
        assert_eq!(settings.shop, ShopSettings::default());
        settings.starting_challenges = 0;
        settings.challenge_discard_fee = -1;
        settings.challenge_hand_limit = 2;
        settings.powerup_hand_limit = Some(3);
        settings.time_zone = Some("Australia/Brisbane".into());
        settings.shop = ShopSettings {
            min_curse_cost: 65,
            curse_spend_scale: 120,
            curse_rarity_floor: 16.5,
            curse_rarity_sigma: 18.5,
            curse_backfire_base: 0.05,
            curse_backfire_max: 0.65,
            curse_backfire_rate: 1.25,
        };
        assert!(!save(&pool, 1, settings.clone(), "UTC").await.unwrap());
        assert_eq!(read(&pool).await, settings);

        let mut bad = settings.clone();
        bad.shop.curse_backfire_base = 0.9;
        assert!(save(&pool, 1, bad, "UTC").await.is_err());
        let mut bad = settings.clone();
        bad.starting_challenges = 3;
        assert!(save(&pool, 1, bad, "UTC").await.is_err());
        let mut bad = settings.clone();
        bad.challenge_discard_fee = -2;
        assert!(save(&pool, 1, bad, "UTC").await.is_err());

        for status in ["running", "paused", "completed"] {
            sqlx::query("UPDATE game_sessions SET status = ?")
                .bind(status)
                .execute(&pool)
                .await
                .unwrap();
            let mut changed = settings.clone();
            changed.starting_challenges = 1;
            assert!(save(&pool, 1, changed, "UTC").await.is_err());
            assert_eq!(read(&pool).await, settings);
        }
    }
}
