//! The database's tables. Each part looks after its own (see
//! [`flow::server::tables`]). GPS Tag had all of them before the parts were
//! made, so its own migrations make each part's first ones.
use sqlx::{
    migrate::{MigrateError, Migrator},
    SqliteConnection,
};

/// The parts' migrations, each after the parts it needs.
pub(crate) fn parts() -> [Migrator; 5] {
    [
        flow::server::tables(),
        proof::server::tables(),
        card_studio::server::tables(),
        map::server::tables(),
        messages::server::tables(),
    ]
}

/// Bring the database up to date.
pub async fn migrate(db: &mut SqliteConnection) -> Result<(), MigrateError> {
    sqlx::migrate!().run(&mut *db).await?;
    for part in parts() {
        part.skip(&mut *db, Some(1)).await?;
        part.run(&mut *db).await?;
    }
    Ok(())
}
