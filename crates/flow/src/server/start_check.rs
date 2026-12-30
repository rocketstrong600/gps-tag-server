//! What a Gamemaster may want to fix before a game starts. None of it stops
//! the start; what does is refused by `Flow::start_game` itself.
use sqlx::SqlitePool;

use super::{Flow, Result};
use crate::model::TeamAllocRule;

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

impl Flow {
    /// The problems with starting `game` now, each a sentence: the rules' own
    /// first, then those with its teams and players.
    pub async fn problems(&self, game: i64) -> Result<Vec<String>> {
        let mut conn = self.pool.acquire().await?;
        let mut problems = self.rules.not_ready(&mut conn, game).await?;
        drop(conn);
        problems.extend(lineup(&self.pool, game).await?);
        Ok(problems)
    }
}

async fn lineup(pool: &SqlitePool, game_id: i64) -> Result<Vec<String>> {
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

    let mut problems = Vec::new();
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
    use crate::server::{tests::test_flow, Rules};

    #[test]
    fn long_lists_are_cut_short() {
        let names = |n: usize| (1..=n).map(|i| format!("P{i}")).collect::<Vec<_>>();
        assert_eq!(list(&names(1)), "P1");
        assert_eq!(list(&names(2)), "P1 and P2");
        assert_eq!(list(&names(4)), "P1, P2, P3 and P4");
        assert_eq!(list(&names(6)), "P1, P2, P3 and 3 more");
    }

    /// A game that needs something of its own too.
    struct Wet;
    #[async_trait::async_trait]
    impl Rules for Wet {
        async fn not_ready(&self, _: &mut sqlx::SqliteConnection, _: i64) -> Result<Vec<String>> {
            Ok(vec!["It's raining.".into()])
        }
    }

    #[tokio::test]
    async fn a_start_lists_what_is_not_ready() {
        let flow = test_flow(Wet).await;
        let run = |sql: &'static str| sqlx::raw_sql(sql).execute(&flow.pool);
        let warnings = || async { flow.problems(1).await.unwrap() };
        run(
            "INSERT INTO game_sessions (id, game_name, is_active, status, team_alloc_rule, spectator_code)
                 VALUES (1, 'G', 1, 'setup', 'user', 'S');
             INSERT INTO teams (id, game_id, team_name) VALUES (1, 1, 'Red'), (2, 1, 'Blue');
             INSERT INTO players (id, game_id, team_id, player_name, phone_number, pin, confirmation_code, number_confirmed)
                 VALUES (1, 1, 1, 'Alex', '1', 'x', '', 1), (2, 1, NULL, 'Robin', '2', 'x', '', 0);",
        )
        .await
        .unwrap();
        assert_eq!(
            warnings().await,
            [
                "It's raining.",
                "Nobody is on Blue.",
                "Robin isn't on a team.",
                "Missing team photos for Red.",
                "Robin hasn't verified a phone number.",
            ]
        );
        run("UPDATE game_sessions SET team_alloc_rule = 'auto'").await.unwrap();
        assert_eq!(
            warnings().await,
            ["It's raining.", "Missing team photos for Red.", "Robin hasn't verified a phone number."],
        );
        run("UPDATE players SET number_confirmed = 1").await.unwrap();
        let shuffle = warnings().await;
        assert!(shuffle[1].starts_with("Shuffle teams"));
        assert_eq!(shuffle[2], "Missing team photos for Red.");
        run("UPDATE players SET team_id = 1; UPDATE teams SET photo_jpeg = x'01' WHERE id = 1;").await.unwrap();
        assert_eq!(warnings().await, ["It's raining."]);
    }
}
