pub mod audio;
pub mod box_keys;
pub mod box_ota;
pub mod comms;
pub mod config;
pub mod effects;
pub mod games;
pub mod gps_tag;
pub mod ledger;
pub mod magnetic;
pub mod map_indicators;
pub mod mqtt;
pub mod packs;
pub mod places;
pub mod roads;
pub mod sectors;
pub mod state;

pub use card_studio::server as cards;
pub use flow::server::{cookies, events, team_photos, teams, unix_now};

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
mod decision_tests;
#[cfg(test)]
mod card_schema_tests;
#[cfg(test)]
mod card_tests;
#[cfg(test)]
mod pack_snapshot_tests;
#[cfg(test)]
mod part_schema_tests;
#[cfg(test)]
mod submission_schema_tests;
#[cfg(test)]
mod submission_tests;
#[cfg(test)]
mod test_proof;
