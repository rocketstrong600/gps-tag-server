//! Flow's tables were GPS Tag's before the split, so GPS Tag's migrations make
//! them. They have to stay what Flow says it reads and writes.
use std::collections::BTreeMap;

use sqlx::{Connection, SqliteConnection};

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
async fn the_migrations_make_every_table_flow_uses() {
    let mut flow = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    sqlx::raw_sql(flow::server::SCHEMA).execute(&mut flow).await.unwrap();
    let mut ours = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    sqlx::migrate!().run(&mut ours).await.unwrap();

    let have = columns(&mut ours).await;
    for (column, wanted) in columns(&mut flow).await {
        assert_eq!(have.get(&column), Some(&wanted), "{column:?}");
    }
    let have = guards(&mut ours).await;
    for (name, wanted) in guards(&mut flow).await {
        assert_eq!(have.get(&name), Some(&wanted), "{name}");
    }
}
