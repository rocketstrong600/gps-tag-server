//! The database's tables. Each part looks after its own (see
//! [`flow::server::tables`]), and GPS Tag's own migrations add the rest.
use sqlx::{migrate::MigrateError, SqliteConnection};

/// Bring the database up to date: each part after the ones it needs, then the game.
pub async fn migrate(db: &mut SqliteConnection) -> Result<(), MigrateError> {
    for part in [
        flow::server::tables(),
        proof::server::tables(),
        card_studio::server::tables(),
        map::server::tables(),
        messages::server::tables(),
    ] {
        part.run(&mut *db).await?;
    }
    sqlx::migrate!().run(db).await
}
