//! How each part keeps its tables. A part has migrations of its own, so a later
//! version of it can change its tables in every game that uses it.
//!
//! A game runs them as it opens its database, Flow's first, and then its own.
//! Once a game has run one, don't edit it: add another. A game, or a part above,
//! may have added columns to a table, so add to it rather than making it again.
use sqlx::migrate::Migrator;

/// The migrations of the part called `part`. It keeps its own count of which
/// have run, so the parts and the game can each number theirs from 1.
pub fn of(part: &str, mut migrations: Migrator) -> Migrator {
    migrations.dangerous_set_table_name(format!("_{part}_migrations"));
    migrations
}
