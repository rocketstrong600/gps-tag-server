//! A round of Assassin on the server, from the start to the second target.
#![cfg(feature = "ssr")]
use std::path::PathBuf;

use assassin::{
    api::{CATCH, PHOTO},
    server::AppState,
};
use card_studio::{
    card_table::{PlayRequest, TableState},
    server::{new_game_tx, reports, Action, Changes, Found},
};
use flow::{
    model::LedgerCurrency,
    server::{ledger::balance, unix_now, Config, Result},
};
use leptos::config::LeptosOptions;
use proof::{
    capture::{CaptureMeta, UploadMeta},
    model::{GmRuling, Subject},
    server::{
        review,
        submissions::{self, Media},
        Ask,
    },
};

/// Where a test's game keeps its files, for as long as it runs.
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A game under way with `teams`, each with one player signed in by its name.
/// Each team has $50.
async fn playing(teams: &[&str]) -> (AppState, Folder) {
    let folder = std::env::temp_dir().join(format!("assassin-{}-{}", std::process::id(), teams.len()));
    std::fs::create_dir_all(&folder).unwrap();
    let folder = Folder(folder);
    let options = LeptosOptions::builder().output_name("assassin").build();
    let app = AppState::open(folder.0.to_str().unwrap(), Config::default(), options).await.unwrap();

    let mut tx = app.flow.pool.begin().await.unwrap();
    let game = "INSERT INTO game_sessions (id, game_name, spectator_code, starting_cash) VALUES (1, 'Office', 's', 50)";
    sqlx::query(game).execute(&mut *tx).await.unwrap();
    for team in teams {
        for insert in [
            "INSERT INTO teams (game_id, team_name) VALUES (1, ?)",
            "INSERT INTO players (game_id, team_id, player_name, phone_number, pin, number_confirmed, confirmation_code)
             SELECT 1, id, team_name, team_name, 'x', 1, '' FROM teams WHERE team_name = ?",
            "INSERT INTO auth_sessions (token, player_id) SELECT player_name, id FROM players WHERE player_name = ?",
        ] {
            sqlx::query(insert).bind(team).execute(&mut *tx).await.unwrap();
        }
    }
    sqlx::query("INSERT INTO auth_sessions (token, is_admin) VALUES ('gm', 1)").execute(&mut *tx).await.unwrap();
    new_game_tx(&mut tx, 1, &app.cards.packs_dir).await.unwrap();
    tx.commit().await.unwrap();
    app.flow.activate(Some(1)).await.unwrap();
    app.flow.start_game(1).await.unwrap();
    (app, folder)
}

/// Everyone's target now: `(hunt, team, target)`, by team.
async fn hunts(app: &AppState) -> Vec<(i64, i64, i64)> {
    let open = "SELECT id, team_id, target_id FROM hunts WHERE caught_at IS NULL ORDER BY team_id";
    sqlx::query_as(open).fetch_all(&app.flow.pool).await.unwrap()
}

async fn name(app: &AppState, team: i64) -> String {
    sqlx::query_scalar("SELECT team_name FROM teams WHERE id = ?").bind(team).fetch_one(&app.flow.pool).await.unwrap()
}

/// The team `team` is after, to prove by `step`.
async fn catching(app: &AppState, team: i64, step: &str) -> Ask {
    let (hunt, ..) = hunts(app).await.into_iter().find(|hunt| hunt.1 == team).unwrap();
    Ask { game: 1, team, subject: Subject { asked_by: CATCH.into(), id: hunt, step: step.into() } }
}

/// Send a photo of the team `team` is after, and have the Gamemaster rule on it.
async fn send_photo(app: &AppState, team: i64, ruling: GmRuling) -> Result<()> {
    let ask = catching(app, team, PHOTO).await;
    let (session, now) = (name(app, team).await, unix_now());
    let ticket = submissions::issue_token(&app.proof, &session, &ask, now).await?;
    let capture = CaptureMeta { width: Some(1600), height: Some(1200), ..CaptureMeta::default() };
    let meta = UploadMeta { capture, ..UploadMeta::default() };
    submissions::claim(&app.proof, &session, &ticket.token, &meta, now).await?;
    let media = Media { path: format!("1/{}.jpg", ticket.token), mime: "image/jpeg", bytes: 600_000, meta, sent_at: now };
    let sent = submissions::record_upload(&app.proof, &session, &ticket.token, &media, now).await?;
    let id = sent.id;
    app.proof.announce(sent);
    judge(app, id, ruling).await
}

/// Wait for `submission` to reach the Gamemaster, then rule on it.
async fn judge(app: &AppState, submission: i64, ruling: GmRuling) -> Result<()> {
    let reached = async {
        let waiting = "SELECT status = 'needs_review' FROM submissions WHERE id = ?";
        while !sqlx::query_scalar::<_, bool>(waiting).bind(submission).fetch_one(&app.flow.pool).await.unwrap() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), reached).await.expect("it reaches the Gamemaster");
    app.proof.publish(review::settle(&app.proof, 1, submission, ruling, unix_now()).await?);
    Ok(())
}

async fn holds(app: &AppState, team: i64, currency: LedgerCurrency) -> i64 {
    balance(&mut app.flow.pool.acquire().await.unwrap(), 1, team, currency).await.unwrap()
}

async fn table(app: &AppState, team: i64) -> TableState {
    app.cards.table(1, team).await.unwrap().expect("the game has started")
}

/// Buy the gadget called `title` and play it, on another team if it needs one.
async fn use_gadget(app: &AppState, team: i64, title: &str, on: Option<i64>) -> Result<Changes> {
    let session = name(app, team).await;
    let shop = table(app, team).await.supplies.into_iter().flat_map(|supply| supply.offers);
    let offer = shop.into_iter().find(|offer| offer.face.card().title == title).unwrap();
    app.cards.execute(&session, 1, team, Action::Buy { game_card_id: offer.card_id.parse().unwrap() }).await?;
    let held = table(app, team).await.cards.into_iter().find(|card| card.face.card().title == title).unwrap();
    let request = PlayRequest { instance_id: held.instance_id, target_team_id: on, ..Default::default() };
    app.cards.execute(&session, 1, team, Action::Play(request, Found::default())).await
}

#[tokio::test]
async fn a_catch_is_a_point_and_another_team_to_go_after() {
    let (app, _folder) = playing(&["Red", "Blue", "Green", "Gold"]).await;
    // Every team is after one, and has one after it.
    let start = hunts(&app).await;
    let mut hunted: Vec<_> = start.iter().map(|hunt| hunt.2).collect();
    hunted.sort();
    assert_eq!(hunted, start.iter().map(|hunt| hunt.1).collect::<Vec<_>>());

    // A photo that isn't them changes nothing.
    let (_, red, target) = start[0];
    let wrong = GmRuling::Reject { reason: "Who's that?".into() };
    send_photo(&app, red, wrong).await.unwrap();
    assert_eq!((hunts(&app).await, holds(&app, red, LedgerCurrency::Score).await), (start.clone(), 0));

    // One that is counts, after a pause too.
    app.flow.pause_game(1).await.unwrap();
    app.flow.resume_game(1).await.unwrap();
    send_photo(&app, red, GmRuling::Approve { option: None }).await.unwrap();
    assert_eq!(holds(&app, red, LedgerCurrency::Score).await, 1);
    let next = hunts(&app).await[0].2;
    assert!(next != target && next != red, "someone new");

    // Nobody is after the team they caught now, so it's the next one drawn for
    // whoever catches theirs.
    let (_, other, theirs) = *hunts(&app).await.iter().find(|hunt| hunt.1 != red && hunt.1 != target).unwrap();
    send_photo(&app, other, GmRuling::Approve { option: None }).await.unwrap();
    let drawn = hunts(&app).await.iter().find(|hunt| hunt.1 == other).unwrap().2;
    assert_eq!(drawn, target, "not {theirs}, who they just caught");
}

#[tokio::test]
async fn two_teams_keep_going_after_each_other() {
    let (app, _folder) = playing(&["Red", "Blue"]).await;
    for points in 1..3 {
        send_photo(&app, 1, GmRuling::Approve { option: None }).await.unwrap();
        assert_eq!(holds(&app, 1, LedgerCurrency::Score).await, points);
        assert_eq!(hunts(&app).await[0].2, 2);
    }
    // One catch can't be sent twice under another name.
    let again = catching(&app, 1, "again").await;
    assert!(submissions::issue_token(&app.proof, "Red", &again, unix_now()).await.is_err());
}

#[tokio::test]
async fn missions_pay_for_gadgets() {
    let (app, _folder) = playing(&["Red", "Blue", "Green"]).await;
    let red = 1;
    let done = Action::Approve {
        instance_id: table(&app, red).await.cards[0].instance_id,
        checkpoint: None,
        checkpoint_option: None,
        completion_option: None,
    };
    app.cards.execute("gm", 1, red, done).await.unwrap();
    assert!(holds(&app, red, LedgerCurrency::Cash).await > 50);

    let hunter = hunts(&app).await.into_iter().find(|hunt| hunt.2 == red).unwrap().1;
    let told = format!("After you: {}", name(&app, hunter).await);
    let played = use_gadget(&app, red, "Rear-view Mirror", None).await.unwrap();
    assert_eq!(played.played, Some(told.clone()));
    let mut conn = app.flow.pool.acquire().await.unwrap();
    let kept = reports(&*app.cards.rules, &mut conn, 1, red, None, None).await.unwrap();
    assert_eq!(kept.iter().map(|report| &report.summary).collect::<Vec<_>>(), [&told]);
    drop(conn);

    use_gadget(&app, red, "Jammer", Some(2)).await.unwrap();
    let refused = use_gadget(&app, 2, "Rear-view Mirror", None).await.map(|_| ()).unwrap_err().to_string();
    assert!(refused.contains("can't use gadgets"), "{refused}");
}
