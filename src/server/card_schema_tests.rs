//! Storage guarantees the game service can rely on when dealing and approving.
use sqlx::{Connection, SqliteConnection};

async fn database() -> SqliteConnection {
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    crate::server::tables::migrate(&mut db).await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO game_sessions (id, game_name, spectator_code, claim_code)
            VALUES (1,'One','s','c'), (2,'Two','s2','c2');
         INSERT INTO teams (id, game_id, team_name) VALUES (1,1,'Red'), (2,1,'Blue'), (3,2,'Green');
         INSERT INTO game_cards (id, game_id, pack_id, card_key, kind, category, template_key, definition_json)
            VALUES (1,1,'test','walk','challenge','Tourist','t','{}');
         INSERT INTO game_card_copies (id, game_id, game_card_id, kind, location)
            VALUES (1,1,1,'challenge','held');
         INSERT INTO game_card_instances (id, game_id, copy_id, team_id, vars_json, acquired_via)
            VALUES (1,1,1,1,'{\"item\":\"postbox\"}','deal');",
    ).execute(&mut db).await.unwrap();
    db
}

async fn rejected(db: &mut SqliteConnection, sql: &'static str) {
    let error = sqlx::query(sql).execute(db).await.unwrap_err();
    let code = error.as_database_error().unwrap().code().unwrap();
    // SQLite extended result codes have SQLITE_CONSTRAINT (19) in the low byte.
    assert_eq!(code.parse::<i32>().unwrap() & 255, 19, "{error}");
}

#[tokio::test]
async fn a_reshuffled_copy_gets_new_vars_and_no_approvals() {
    let mut db = database().await;
    let draw = "INSERT INTO game_card_instances (game_id, copy_id, team_id, acquired_via) VALUES (1,1,2,'draw')";
    rejected(&mut db, draw).await;
    let approve = "INSERT INTO checkpoint_approvals (instance_id, checkpoint_id, approved_by)
                   VALUES (1,'clock','gm') ON CONFLICT(instance_id, checkpoint_id) DO NOTHING";
    for count in [1, 0] {
        assert_eq!(
            sqlx::query(approve)
                .execute(&mut db)
                .await
                .unwrap()
                .rows_affected(),
            count
        );
    }
    rejected(
        &mut db,
        "UPDATE game_card_instances SET closed_at = unixepoch()",
    )
    .await;
    sqlx::query(
        "UPDATE game_card_instances SET closed_at = unixepoch(), closed_reason = 'completed'",
    )
    .execute(&mut db)
    .await
    .unwrap();
    rejected(&mut db, "INSERT INTO game_card_instances (game_id,copy_id,team_id,acquired_via) VALUES (1,1,3,'draw')").await;
    rejected(&mut db, "INSERT INTO game_card_instances (game_id,copy_id,team_id,acquired_via) VALUES (2,1,3,'draw')").await;
    let id = sqlx::query(draw)
        .execute(&mut db)
        .await
        .unwrap()
        .last_insert_rowid();
    assert_ne!(id, 1);
    let fresh: (String, i64) = sqlx::query_as(
        "SELECT vars_json, count(a.checkpoint_id) FROM game_card_instances i
         LEFT JOIN checkpoint_approvals a ON a.instance_id = i.id WHERE i.id = ? GROUP BY i.id",
    )
    .bind(id)
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(fresh, ("{}".into(), 0));
}

#[tokio::test]
async fn locks_and_effects_stay_in_their_game() {
    let mut db = database().await;
    let lock = "INSERT INTO team_challenge_locks (game_id,team_id,reason) VALUES (1,1,'claim')";
    sqlx::query(lock).execute(&mut db).await.unwrap();
    rejected(&mut db, lock).await;
    rejected(
        &mut db,
        "UPDATE team_challenge_locks SET instance_id = 1, team_id = 2",
    )
    .await;
    rejected(&mut db, "UPDATE game_card_copies SET kind = 'curse'").await;
    rejected(&mut db, "UPDATE game_card_instances SET vars_json = '[]'").await;
    sqlx::raw_sql(
        "UPDATE team_challenge_locks SET instance_id = 1, cleared_at = unixepoch();
         INSERT INTO timed_effects (game_id,kind,effect_type,label,duration_secs,remaining_secs,card_instance_id)
             VALUES (1,'other','deadline','Finish',60,60,1);
         INSERT INTO team_ledger (game_id,team_id,currency,delta,reason,source_type,source_id)
             VALUES (1,1,'cash',-20,'Discard challenge','discard',1);",
    ).execute(&mut db).await.unwrap();
    sqlx::query(lock).execute(&mut db).await.unwrap();
    rejected(&mut db, "UPDATE timed_effects SET game_id = 2").await;
    sqlx::query("DELETE FROM game_sessions WHERE id = 1")
        .execute(&mut db)
        .await
        .unwrap();
    let remaining: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM game_card_copies) + (SELECT count(*) FROM game_card_instances)
              + (SELECT count(*) FROM timed_effects) + (SELECT count(*) FROM team_challenge_locks)"
    ).fetch_one(&mut db).await.unwrap();
    assert_eq!(remaining, 0);
}
