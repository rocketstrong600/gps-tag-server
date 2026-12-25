//! What a Gamemaster may want to fix before a game starts. None of it stops
//! the start; what does is refused by `admin_start_game` itself.
use sqlx::SqlitePool;

use crate::models::TeamAllocRule;

/// Names in a sentence: "A", "A and B", "A, B and C", then a count.
fn list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] if names.len() <= 4 => format!("{} and {last}", rest.join(", ")),
        [a, b, c, rest @ ..] => format!("{a}, {b}, {c} and {} more", rest.len()),
        _ => names.join(" and "),
    }
}

/// The problems with starting `game_id` now, each a sentence.
pub async fn problems(pool: &SqlitePool, game_id: i64, box_online: bool) -> Result<Vec<String>, sqlx::Error> {
    let rule: TeamAllocRule = sqlx::query_scalar("SELECT team_alloc_rule FROM game_sessions WHERE id = ?")
        .bind(game_id)
        .fetch_one(pool)
        .await?;
    let names = |sql: &'static str| sqlx::query_scalar::<_, String>(sql).bind(game_id).fetch_all(pool);
    let empty = names(
        "SELECT team_name FROM teams t WHERE game_id = ?
         AND NOT EXISTS(SELECT 1 FROM players p WHERE p.team_id = t.id) ORDER BY team_name",
    )
    .await?;
    let loose =
        names("SELECT player_name FROM players WHERE game_id = ? AND team_id IS NULL ORDER BY player_name").await?;
    let unverified =
        names("SELECT player_name FROM players WHERE game_id = ? AND number_confirmed = 0 ORDER BY player_name")
            .await?;
    let missing_photos = names(
        "SELECT team_name FROM teams t WHERE game_id = ? AND photo_jpeg IS NULL
         AND EXISTS(SELECT 1 FROM players p WHERE p.team_id = t.id AND p.number_confirmed)
         ORDER BY team_name",
    ).await?;
    let packs: i64 = sqlx::query_scalar("SELECT count(*) FROM game_enabled_packs WHERE game_id = ?")
        .bind(game_id)
        .fetch_one(pool)
        .await?;

    let mut problems = Vec::new();
    if !box_online {
        problems.push("The Box isn't connected, so claims and Box curses won't work yet.".to_string());
    }
    if packs == 0 {
        problems.push("No card pack is switched on, so nobody will have cards.".to_string());
    }
    // A random draw fills the teams as the game starts.
    if rule != TeamAllocRule::Auto {
        if !empty.is_empty() {
            problems.push(format!("Nobody is on {}.", list(&empty)));
        }
        if !loose.is_empty() {
            let verb = if loose.len() == 1 { "isn't" } else { "aren't" };
            problems.push(format!("{} {verb} on a team.", list(&loose)));
        }
    }
    // Only verified players enter the draw. Names are unique within a game.
    if rule == TeamAllocRule::Auto && loose.iter().any(|name| !unverified.contains(name)) {
        problems.push("Shuffle teams before taking photos. Placing players at the start can clear team photos.".into());
    }
    if !missing_photos.is_empty() {
        problems.push(format!("Missing team photos for {}.", list(&missing_photos)));
    }
    if !unverified.is_empty() {
        let verb = if unverified.len() == 1 { "hasn't" } else { "haven't" };
        problems.push(format!("{} {verb} verified a phone number.", list(&unverified)));
    }
    Ok(problems)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_lists_are_cut_short() {
        let names = |n: usize| (1..=n).map(|i| format!("P{i}")).collect::<Vec<_>>();
        assert_eq!(list(&names(1)), "P1");
        assert_eq!(list(&names(2)), "P1 and P2");
        assert_eq!(list(&names(4)), "P1, P2, P3 and P4");
        assert_eq!(list(&names(6)), "P1, P2, P3 and 3 more");
    }

    #[tokio::test]
    async fn a_start_lists_what_is_not_ready() {
        let pool = crate::server::test_pool().await;
        sqlx::raw_sql(
            "INSERT INTO game_sessions (id, game_name, is_active, status, team_alloc_rule, spectator_code, claim_code)
                 VALUES (1, 'G', 1, 'setup', 'user', 'S', 'C');
             INSERT INTO teams (id, game_id, team_name) VALUES (1, 1, 'Red'), (2, 1, 'Blue');
             INSERT INTO players (id, game_id, team_id, player_name, phone_number, pin, confirmation_code, number_confirmed)
                 VALUES (1, 1, 1, 'Alex', '1', 'x', '', 1), (2, 1, NULL, 'Robin', '2', 'x', '', 0);",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(
            problems(&pool, 1, false).await.unwrap(),
            [
                "The Box isn't connected, so claims and Box curses won't work yet.",
                "No card pack is switched on, so nobody will have cards.",
                "Nobody is on Blue.",
                "Robin isn't on a team.",
                "Missing team photos for Red.",
                "Robin hasn't verified a phone number.",
            ]
        );
        sqlx::raw_sql(
            "UPDATE game_sessions SET team_alloc_rule = 'auto';
             INSERT INTO game_enabled_packs (game_id, pack_id) VALUES (1, 'p');",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(
            problems(&pool, 1, true).await.unwrap(),
            ["Missing team photos for Red.", "Robin hasn't verified a phone number."],
        );
        sqlx::query("UPDATE players SET number_confirmed = 1").execute(&pool).await.unwrap();
        let warnings = problems(&pool, 1, true).await.unwrap();
        assert!(warnings[0].starts_with("Shuffle teams"));
        assert_eq!(warnings[1], "Missing team photos for Red.");
        sqlx::raw_sql("UPDATE players SET team_id = 1; UPDATE teams SET photo_jpeg = x'01' WHERE id = 1;")
            .execute(&pool).await.unwrap();
        assert!(problems(&pool, 1, true).await.unwrap().is_empty());
    }
}
