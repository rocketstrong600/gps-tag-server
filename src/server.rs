pub mod ai;
pub mod audio;
pub mod box_keys;
pub mod box_ota;
pub mod cards;
pub mod comms;
pub mod config;
pub mod cookies;
pub mod effects;
pub mod events;
pub mod games;
pub mod gps_tag;
pub mod ledger;
pub mod login;
pub mod magnetic;
pub mod map_indicators;
pub mod media;
pub mod mqtt;
pub mod pack_snapshot;
pub mod packs;
pub mod places;
pub mod roads;
pub mod review;
pub mod sectors;
pub mod start_check;
pub mod state;
pub mod submissions;
pub mod team_photos;
pub mod teams;

/// The time now, in Unix seconds, as every ledger and clock stores it.
pub(crate) fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// An empty in-memory database with the schema in place. One connection:
/// each connection to `:memory:` would get a database of its own.
#[cfg(test)]
pub(crate) async fn test_pool() -> sqlx::SqlitePool {
    crate::card_packs::install_card_game();
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    sqlx::migrate!().run(&pool).await.unwrap();
    pool
}

#[cfg(test)]
mod ai_tests;
#[cfg(test)]
mod card_schema_tests;
#[cfg(test)]
mod submission_schema_tests;
#[cfg(test)]
mod submission_tests;
