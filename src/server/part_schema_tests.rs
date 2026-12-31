//! GPS Tag's migrations make each part's first tables, from before the split.
//! They have to be what the part's own first migration makes.
use std::collections::BTreeMap;

use sqlx::{Connection, SqliteConnection};

use super::tables;

/// Each column's type, whether it can be empty and its default, by table and name.
type Columns = BTreeMap<(String, String), (String, bool, Option<String>)>;

async fn columns(db: &mut SqliteConnection) -> Columns {
    let rows: Vec<(String, String, String, bool, Option<String>)> = sqlx::query_as(
        "SELECT t.name, c.name, c.type, c.\"notnull\", c.dflt_value
         FROM sqlite_master t, pragma_table_info(t.name) c WHERE t.type = 'table' AND t.name NOT LIKE 'sqlite_%'",
    )
    .fetch_all(db)
    .await
    .unwrap();
    rows.into_iter().map(|(table, name, kind, required, default)| ((table, name), (kind, required, default))).collect()
}

/// Triggers and unique indexes, by name, with their spacing evened out.
async fn guards(db: &mut SqliteConnection) -> BTreeMap<String, String> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT name, sql FROM sqlite_master
         WHERE type = 'trigger' OR type = 'index' AND sql LIKE 'CREATE UNIQUE%'",
    )
    .fetch_all(db)
    .await
    .unwrap();
    rows.into_iter().map(|(name, sql)| (name, sql.split_whitespace().collect::<Vec<_>>().join(" "))).collect()
}

#[tokio::test]
async fn the_migrations_make_every_table_the_parts_use() {
    let mut parts = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    for part in tables::parts() {
        part.run(&mut parts).await.unwrap();
    }
    let mut ours = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    tables::migrate(&mut ours).await.unwrap();

    let have = columns(&mut ours).await;
    for (column, (kind, required, default)) in columns(&mut parts).await {
        let ours = have.get(&column).unwrap_or_else(|| panic!("no {column:?}"));
        assert_eq!((&ours.0, ours.1), (&kind, required), "{column:?}");
        // A column added to rows that were already there had to have one.
        assert!(ours.2 == default || default.is_none(), "{column:?} defaults to {:?}", ours.2);
    }
    let have = guards(&mut ours).await;
    for (name, wanted) in guards(&mut parts).await {
        assert_eq!(have.get(&name), Some(&wanted), "{name}");
    }
}

#[tokio::test]
async fn every_start_after_the_first_changes_nothing() {
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    tables::migrate(&mut db).await.unwrap();
    let first = columns(&mut db).await;
    tables::migrate(&mut db).await.unwrap();
    assert_eq!(columns(&mut db).await, first);
}
