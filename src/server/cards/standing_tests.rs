//! Standing cards, which every team holds and plays by sending a proof. Photo
//! tag is one: a photo of the Hunted with The Box, approved within two
//! minutes, outside tag immunity. Blue holds The Box, and has for ten minutes.
use super::*;
use crate::server::gps_tag::{BoxOp, Field};
use card_studio::{
    card_table::{AttemptStage, Countdown, PlayBlock, TableState, Wait, WaitKind},
    schema::SINGLE_STEP_CHECKPOINT,
};

const CHANNELS: &str = "INSERT INTO game_curse_channels
    (game_id, channel_key, name, description, color, applies_to, max_active, cooldown_secs, clears_on_handoff)
    VALUES (1, 'box_movement', 'Box Movement', '', 'red', 'hunted', 1, 180, 1);
    INSERT INTO box_holds (game_id, team_id, started_at, start_reason)
    VALUES (1, 2, unixepoch() - 600, 'game_start');";

fn photo_tag() -> Value {
    card(
        "photo-tag",
        "curse",
        json!({"title": "Photo Tag", "standing": true, "play_verb": "Tag", "channel": "box_movement",
            "targeting": {"target": "hunted", "not_during_tag_immunity": true},
            "verify": {"capture": "photo", "reviewer": "gm_only", "lands_within_secs": 120},
            "effects": [{"type": "box_dont_move", "warmup_secs": 15, "duration_secs": 60, "max_accel_mg": 250}]}),
    )
}

fn fragile() -> Value {
    curse(
        "fragile",
        50,
        json!({"channel": "box_movement", "targeting": {"target": "hunted"},
            "effects": [{"type": "box_fragile", "duration_secs": 60, "max_accel_mg": 1200}]}),
    )
}

async fn tagging() -> Game {
    start(&[photo_tag(), fragile()], CHANNELS).await
}

impl Game {
    async fn run_sql_str(&self, sql: &str) {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned())).execute(&self.pool).await.unwrap();
    }

    /// `team`'s own photo tag card.
    async fn photo_tag(&self, team: i64) -> i64 {
        self.dealt(team, "photo-tag").await
    }

    /// `team`'s own copy of standing card `key`.
    async fn dealt(&self, team: i64, key: &str) -> i64 {
        self.hand(team)
            .await
            .into_iter()
            .find(|c| c.1 == key && c.2 == "deal")
            .unwrap()
            .0
    }

    async fn can_tag(&self, team: i64) -> Result<()> {
        let instance = self.photo_tag(team).await;
        let mut conn = self.pool.acquire().await.unwrap();
        require_playable(&mut conn, 1, team, instance, unix_now()).await
    }

    async fn cant_tag(&self, team: i64, message: &str) {
        let error = self.can_tag(team).await.unwrap_err().to_string();
        assert!(error.contains(message), "expected {message:?}, got {error:?}");
    }

    /// `team`'s photo, taken `ago` seconds back, waiting for the Gamemaster.
    async fn snap(&self, team: i64, ago: i64) -> i64 {
        self.prove(team, "photo-tag", ago).await
    }

    /// `team`'s proof for standing card `key`, sent `ago` seconds back,
    /// waiting for the Gamemaster.
    async fn prove(&self, team: i64, key: &str, ago: i64) -> i64 {
        sqlx::query_scalar(
            "INSERT INTO submissions(game_id, team_id, subject_id, step_id, capture, status,
                created_at, media_path, mime_type, bytes)
             VALUES (1, ?, ?, ?, 'photo', 'needs_review', ?, ?, 'image/jpeg', 10) RETURNING id",
        )
        .bind(team)
        .bind(self.dealt(team, key).await)
        .bind(SINGLE_STEP_CHECKPOINT)
        .bind(unix_now() - ago)
        .bind(format!("{}.jpg", uuid::Uuid::new_v4()))
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// The Gamemaster approves photo `id`: what changed, and what the team is told.
    async fn approve_photo(&self, id: i64) -> (Changes, Option<String>) {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        let settled = settle_tx(&mut tx, &mut StdRng::seed_from_u64(5), id, "gm", Settle::Approve { option: None }, unix_now())
            .await
            .unwrap()
            .unwrap();
        tx.commit().await.unwrap();
        let note = sqlx::query_scalar("SELECT reason FROM submissions WHERE id = ?")
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .unwrap();
        (settled.changes, note)
    }

    async fn view(&self, team: i64) -> TableState {
        let mut conn = self.pool.acquire().await.unwrap();
        let session = games::game_on(&mut *conn, 1).await.unwrap().unwrap();
        table(&mut conn, &session, team).await.unwrap()
    }

    async fn block(&self, team: i64) -> Option<PlayBlock> {
        let instance = self.photo_tag(team).await;
        self.view(team).await.card(instance).unwrap().status.blocked.clone()
    }

    async fn run_effects(&self, secs: i64) {
        sqlx::query(
            "UPDATE timed_effects SET started_at = started_at - ? WHERE status = 'active' AND started_at IS NOT NULL",
        )
        .bind(secs)
        .execute(&self.pool)
        .await
        .unwrap();
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        expire_due(&mut tx, &mut StdRng::seed_from_u64(9), 1, unix_now()).await.unwrap();
        tx.commit().await.unwrap();
    }
}

#[tokio::test]
async fn every_team_holds_photo_tag_outside_the_deck_and_the_hand_limits() {
    let game = tagging().await;
    for team in [RED, BLUE, GREEN] {
        let tags: Vec<_> = game.hand(team).await.into_iter().filter(|c| c.1 == "photo-tag").collect();
        assert!(matches!(tags.as_slice(), [(_, _, via, at)] if via == "deal" && at == "held"), "{tags:?}");
        let view = game.view(team).await;
        assert_eq!(view.supply(kind("curse")).held, 0, "a standing card fills no curse slot");
        assert_eq!(view.supply(kind("curse")).left.unwrap(), 1, "only Fragile Box is in the deck");
    }

    let photo_tag = game.id_of("photo-tag").await;
    game.refused("gm", RED, Action::Grant { game_card_id: photo_tag }, "Every team already holds this card").await;
    let red = game.photo_tag(RED).await;
    game.refused("gm", RED, Action::Remove { instance_id: red }, "Every team holds this card").await;
    game.refused("red", RED, Action::Play(PlayRequest { instance_id: red, ..PlayRequest::default() }, Field::default()),
        "played by sending its proof").await;
    game.refused("gm", RED, Action::Approve { instance_id: red, checkpoint: None, checkpoint_option: None, completion_option: None },
        "nothing to mark complete").await;

    // A team added later gets one too, and dealing again changes nothing.
    game.run_sql_str("INSERT INTO teams (id, game_id, team_name) VALUES (4, 1, 'Gold')").await;
    for _ in 0..2 {
        let mut tx = game.pool.begin().await.unwrap();
        deal_standing_tx(&mut tx, 1, unix_now()).await.unwrap();
        tx.commit().await.unwrap();
    }
    assert_eq!(game.keys(4).await, ["photo-tag"]);
    assert_eq!(game.keys(RED).await.iter().filter(|k| *k == "photo-tag").count(), 1);
}

#[tokio::test]
async fn an_approved_photo_freezes_the_hunted_and_the_card_stays_in_hand() {
    let game = tagging().await;
    game.cant_tag(BLUE, "Your team holds The Box").await;
    game.can_tag(RED).await.unwrap();

    let photo = game.snap(RED, 20).await;
    assert_eq!(game.view(RED).await.play_check(game.photo_tag(RED).await, unix_now()),
        Some(Err(PlayBlock::new("Waiting for a decision"))));
    let (changes, note) = game.approve_photo(photo).await;
    assert_eq!(note.as_deref(), Some("Photo Tag landed on Blue."));
    assert!(matches!(changes.boxes.as_slice(), [BoxOp::Start(_)]), "{:?}", changes.boxes);
    assert!(changes.teams.contains(&BLUE));

    // Blue have Don't Move on their table; Red still hold their card, which
    // says how the tag went.
    let on_blue: Vec<_> = game.hand(BLUE).await.into_iter().filter(|c| c.2 == "incoming").collect();
    assert!(matches!(on_blue.as_slice(), [(_, key, _, at)] if key == "photo-tag" && at == "active"), "{on_blue:?}");
    let red = game.photo_tag(RED).await;
    let view = game.view(RED).await;
    let attempt = view.card(red).unwrap().status.attempt(SINGLE_STEP_CHECKPOINT).cloned().unwrap();
    assert_eq!(attempt.stage, AttemptStage::Approved { note: Some("Photo Tag landed on Blue.".into()) });

    // It shares Box Movement with the deck's curses.
    game.cant_tag(GREEN, "Box Movement is busy").await;
    let fragile = game.grant(GREEN, "fragile").await;
    let error = game.act("green", GREEN, Action::Play(PlayRequest { instance_id: fragile, target_team_id: Some(BLUE), ..PlayRequest::default() }, Field::default()))
        .await.unwrap_err().to_string();
    assert!(error.contains("Box Movement is busy"), "{error}");

    // When the freeze ends its copy is spent, never shuffled into the deck,
    // and the channel cools down until a clock says it's over.
    let copy = on_blue[0].0;
    game.run_effects(76).await;
    let spent: (String, Option<String>) = sqlx::query_as(
        "SELECT c.location, i.closed_reason FROM game_card_instances i JOIN game_card_copies c ON c.id = i.copy_id WHERE i.id = ?",
    )
    .bind(copy)
    .fetch_one(&game.pool)
    .await
    .unwrap();
    assert_eq!(spent, ("spent".into(), Some("expired".into())));
    let block = game.block(GREEN).await.unwrap();
    assert_eq!((block.reason.as_str(), block.wait.unwrap().kind), ("Box Movement", WaitKind::Cooldown));
    assert!(block.wait.unwrap().secs(unix_now()).is_some_and(|s| s > 170), "{block:?}");
    game.run_effects(181).await;
    assert_eq!(game.block(GREEN).await, None);
    game.can_tag(GREEN).await.unwrap();
}

#[tokio::test]
async fn a_photo_tag_lands_only_within_two_minutes_of_game_time() {
    let game = tagging().await;

    // More than two minutes of game time after the photo is too late.
    let late = game.snap(RED, 130).await;
    let (changes, note) = game.approve_photo(late).await;
    assert_eq!(note.as_deref(), Some("Approved, but it didn't land: It was approved more than 2 minutes after the proof was sent."));
    assert!(changes.boxes.is_empty());
    game.can_tag(RED).await.unwrap();

    // Time paused doesn't count: 10 s before the pause and 20 s since.
    game.run_sql_str(
        "UPDATE box_holds SET ended_at = unixepoch() - 200, end_reason = 'paused';
         INSERT INTO box_holds (game_id, team_id, started_at, start_reason) VALUES (1, 2, unixepoch() - 20, 'resume');",
    )
    .await;
    let paused = game.snap(GREEN, 210).await;
    assert_eq!(game.approve_photo(paused).await.1.as_deref(), Some("Photo Tag landed on Blue."));
}

#[tokio::test]
async fn a_photo_tag_misses_once_the_box_has_changed_hands() {
    // Even if it came back to the team in the photo.
    let game = tagging().await;
    let photo = game.snap(RED, 60).await;
    game.run_sql_str(
        "UPDATE box_holds SET ended_at = unixepoch() - 40, end_reason = 'claimed';
         INSERT INTO box_holds (game_id, team_id, started_at, ended_at, start_reason, end_reason)
            VALUES (1, 3, unixepoch() - 40, unixepoch() - 30, 'claim', 'claimed');
         INSERT INTO box_holds (game_id, team_id, started_at, start_reason) VALUES (1, 2, unixepoch() - 30, 'claim');",
    )
    .await;
    let (changes, note) = game.approve_photo(photo).await;
    assert_eq!(note.as_deref(), Some("Approved, but it didn't land: The Box changed hands after the proof was sent."));
    assert!(changes.boxes.is_empty());
}

#[tokio::test]
async fn tag_immunity_holds_off_a_photo_tag_until_it_runs_out() {
    let game = tagging().await;
    game.run_sql_str("UPDATE game_sessions SET tag_immunity_secs = 900").await;
    let block = game.block(RED).await.unwrap();
    assert_eq!(block.reason, "Tag immunity");
    let Some(Wait { kind: WaitKind::Immunity, ends: Some(Countdown::Running { ends_at: until }), .. }) = block.wait else {
        panic!("{block:?}");
    };
    assert!((until - (unix_now() + 300)).abs() <= 1, "{until}");
    game.cant_tag(RED, "Tag immunity").await;
    // The table counts it down without asking the server again.
    let red = game.photo_tag(RED).await;
    assert!(game.view(RED).await.play_check(red, until).unwrap().is_ok());

    // Nobody holding The Box means nobody to tag.
    game.run_sql_str("UPDATE game_sessions SET hunted_team_id = NULL").await;
    game.cant_tag(RED, "Nobody holds The Box").await;
}

#[tokio::test]
async fn a_standing_card_holds_back_only_for_what_it_says() {
    crate::card_packs::install_card_game();
    // A standing card with no window and no word on immunity, beside a deck
    // curse that waits out tag immunity like a tag.
    let spotted = card(
        "spotted",
        "curse",
        json!({"title": "Spotted", "standing": true, "targeting": {"target": "hunted"},
            "verify": {"capture": "photo", "reviewer": "gm_only"},
            "effects": [{"type": "box_dont_move", "duration_secs": 30}]}),
    );
    let frozen = curse(
        "frozen",
        50,
        json!({"targeting": {"target": "hunted", "not_during_tag_immunity": true},
            "effects": [{"type": "box_fragile", "duration_secs": 60, "max_accel_mg": 1200}]}),
    );
    let frozen_card: CardDef = serde_json::from_value(frozen.clone()).unwrap();
    let game = start(&[spotted, frozen], CHANNELS).await;
    game.run_sql_str("UPDATE game_sessions SET tag_immunity_secs = 900").await;
    // Nor can it backfire on the immune Hunted.
    let mut conn = game.pool.acquire().await.unwrap();
    let blue = super::stock::Buyer::load(&mut conn, 1, BLUE).await.unwrap();
    assert!(!blue.can_take(game.id_of("frozen").await, &frozen_card));
    drop(conn);

    let red = game.dealt(RED, "spotted").await;
    assert_eq!(game.view(RED).await.card(red).unwrap().status.blocked, None);
    let frozen = game.grant(GREEN, "frozen").await;
    let error = game
        .act("green", GREEN, Action::Play(PlayRequest { instance_id: frozen, ..PlayRequest::default() }, Field::default()))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("Tag immunity"), "{error}");

    // With no window, a proof approved long after it was sent still lands.
    let late = game.prove(RED, "spotted", 500).await;
    let (changes, note) = game.approve_photo(late).await;
    assert_eq!(note.as_deref(), Some("Spotted landed on Blue."));
    assert!(matches!(changes.boxes.as_slice(), [BoxOp::Start(_)]), "{:?}", changes.boxes);
}
