//! Playing curses and power-ups, using them in play, and how their effects
//! end. Blue holds The Box.
use super::*;
use crate::{
    models::{Finding, GooglePlace, HoldEndReason, IntelReport},
    server::{
        gps_tag::{self, dowse, resume_tx, signature, stop_tx, BoxFix, BoxOp, Field, Place},
        places::Found,
    },
};
use card_studio::{
    card_table::{AcquiredVia, Countdown, Heat, InPlay, Missed, PlayBlock, ReturnedProof, SealKind, TableCard, TableState, Wait, WaitKind},
    schema::CaptureMode,
};
use proof::decision::CheckOutcome;
use flow::gps::{self, Position};
use flow::server::timers;

const CHANNELS: &str = "INSERT INTO game_curse_channels
    (game_id, channel_key, name, description, color, applies_to, max_active, cooldown_secs, clears_on_handoff)
    VALUES (1, 'box_movement', 'Box Movement', '', 'red', 'hunted', 1, 180, 1),
           (1, 'disruption', 'Disruption', '', 'blue', 'hunted', 1, 120, 0),
           (1, 'task_prompt', 'Photo & Task', '', 'green', 'all', 1, 60, 0);";

const THE_BOX: Position = Position {
    lat: -16.9186,
    lon: 145.7781,
    accuracy_m: 5.0,
};

/// The Box's fix at `position`, taken just now.
fn fixed(position: Position) -> Option<BoxFix> {
    Some(BoxFix {
        position,
        fixed_at: unix_now(),
    })
}

/// A reading's `summary` from a fix taken just now.
fn fresh(summary: &str) -> String {
    format!("{summary} Based on where The Box was 1 s ago.")
}

fn at(lat: f64, lon: f64) -> Position {
    Position {
        lat,
        lon,
        accuracy_m: 5.0,
    }
}

fn power(id: &str, used_by: &str, extra: Value) -> Value {
    let mut extra = extra;
    extra["used_by"] = used_by.into();
    extra["economy"] = json!({ "cost_cash": 10 });
    card(id, "powerup", extra)
}

fn play(instance_id: i64, target: Option<i64>) -> PlayRequest {
    PlayRequest {
        instance_id,
        target_team_id: target,
        ..PlayRequest::default()
    }
}

fn located(instance_id: i64, fix: Position) -> PlayRequest {
    PlayRequest {
        fix: Some(fix),
        ..play(instance_id, None)
    }
}

/// Pause game 1 at `now` in Flow's order, and say what that changed.
async fn pause(tx: &mut Tx<'_>, now: i64) -> Changes {
    let mut changes = stop_tx(tx, 1, now, HoldEndReason::Paused).await.unwrap();
    changes.absorb_ending(expire_due(tx, &mut StdRng::seed_from_u64(1), 1, now).await.unwrap());
    changes.effects |= timers::freeze(tx, 1, now).await.unwrap();
    changes
}

/// Resume it at `now`.
async fn resume(tx: &mut Tx<'_>, now: i64) -> Changes {
    let mut changes = resume_tx(tx, 1, now).await.unwrap();
    changes.effects |= timers::restart(tx, 1, now).await.unwrap();
    changes
}

fn token(team: i64) -> &'static str {
    match team {
        RED => "red",
        BLUE => "blue",
        _ => "green",
    }
}

impl Game {
    async fn play_with(&self, team: i64, req: PlayRequest, field: Field) -> Result<Changes> {
        self.act(token(team), team, Action::Play(req, field)).await
    }

    async fn play(&self, team: i64, req: PlayRequest) -> Result<Changes> {
        let field = Field {
            box_fix: fixed(THE_BOX),
            place: None,
        };
        self.play_with(team, req, field).await
    }

    async fn played(&self, team: i64, req: PlayRequest) -> String {
        self.play(team, req).await.unwrap().played.unwrap()
    }

    async fn play_refused(&self, team: i64, req: PlayRequest, message: &str) {
        let error = self.play(team, req).await.unwrap_err().to_string();
        assert!(error.contains(message), "expected {message:?}, got {error:?}");
    }

    async fn play_refused_with(&self, team: i64, req: PlayRequest, field: Field, message: &str) {
        let error = self.play_with(team, req, field).await.unwrap_err().to_string();
        assert!(error.contains(message), "expected {message:?}, got {error:?}");
    }

    async fn run_sql(&self, sql: &str) {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned())).execute(&self.pool).await.unwrap();
    }

    async fn table_of(&self, team: i64) -> TableState {
        let mut conn = self.pool.acquire().await.unwrap();
        let session = games::game_on(&mut *conn, 1).await.unwrap().unwrap();
        table(&mut conn, &session, team).await.unwrap()
    }

    /// What holds back card `id` in `team`'s hand, as its table says.
    async fn blocked(&self, team: i64, id: i64) -> Option<PlayBlock> {
        self.table_of(team).await.card(id).unwrap().status.blocked.clone()
    }

    /// Run every clock `secs` further on, then expire what's due, as the
    /// scheduler would.
    async fn run_clock(&self, secs: i64) -> Changes {
        self.run_sql(&format!(
            "UPDATE timed_effects SET started_at = started_at - {secs} WHERE status = 'active' AND started_at IS NOT NULL;
             UPDATE capture_tokens SET sending_at = sending_at - {secs};
             UPDATE submissions SET created_at = created_at - {secs}, appeal_until = appeal_until - {secs};"
        ))
        .await;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        let changes = expire_due(&mut tx, &mut StdRng::seed_from_u64(9), 1, unix_now())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        changes
    }

    /// Active effects as (effect type, target team), oldest first.
    async fn active(&self) -> Vec<(String, Option<i64>)> {
        sqlx::query_as(
            "SELECT effect_type, target_team_id FROM timed_effects WHERE status = 'active' ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn effect_id(&self, effect_type: &str, team: i64) -> i64 {
        sqlx::query_scalar(
            "SELECT id FROM timed_effects WHERE effect_type = ? AND target_team_id = ?
             AND status = 'active'",
        )
        .bind(effect_type)
        .bind(team)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// Where an instance's copy is now, and why it closed.
    async fn fate(&self, instance: i64) -> (String, Option<String>) {
        sqlx::query_as(
            "SELECT c.location, i.closed_reason FROM game_card_instances i
             JOIN game_card_copies c ON c.id = i.copy_id WHERE i.id = ?",
        )
        .bind(instance)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn intel(&self, team: i64) -> Vec<String> {
        sqlx::query_scalar("SELECT summary FROM team_intel_reports WHERE team_id = ? ORDER BY id")
            .bind(team)
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }

    /// The report a play made, as the team reads it.
    async fn learned(&self, team: i64, changes: &Changes) -> IntelReport {
        let mut conn = self.pool.acquire().await.unwrap();
        let mut found = reports(&mut conn, 1, team, changes.learned).await.unwrap();
        assert_eq!(found.len(), 1);
        found.remove(0)
    }
}

#[tokio::test]
async fn channels_limit_curses_by_scope_and_cool_down_after_the_last_one() {
    let game = start(
        &[
            curse("fragile", 50, json!({"channel": "box_movement", "copies": 2,
                "targeting": {"target": "hunted"},
                "effects": [{"type": "box_fragile", "warmup_secs": 10, "duration_secs": 60, "max_accel_mg": 1200}]})),
            curse("lethargy", 30, json!({"channel": "disruption", "copies": 2,
                "effects": [{"type": "lethargy", "duration_secs": 60}]})),
            curse("lava", 40, json!({"channel": "task_prompt", "copies": 2,
                "targeting": {"target": "any_team", "deadline_secs": 120},
                "verify": {"capture": "photo", "reviewer": "gm_only"}})),
        ],
        CHANNELS,
    )
    .await;

    // Box Movement protects the Hunted: one curse at a time on Blue.
    let first = game.grant(RED, "fragile").await;
    let second = game.grant(GREEN, "fragile").await;
    let changes = game.play(RED, play(first, Some(BLUE))).await.unwrap();
    let mut conn = game.pool.acquire().await.unwrap();
    let jobs = gps_tag::box_curses::jobs_for(&mut conn, None, unix_now()).await.unwrap();
    drop(conn);
    assert!(matches!((changes.boxes.as_slice(), jobs.as_slice()),
        ([BoxOp::Start(id)], [job]) if *id == job.curse_id && job.warmup_secs == 10));
    assert_eq!(changes.teams, [BLUE].into());
    game.play_refused(GREEN, play(second, Some(BLUE)), "Box Movement is busy")
        .await;

    // Green's card says so before they swipe it, with the whole wait (the
    // warm-up, the curse and the cooldown), but not with what or by whom.
    let block = game.blocked(GREEN, second).await.unwrap();
    assert_eq!(block.reason, "Box Movement");
    assert!(matches!(block.wait, Some(Wait { kind: WaitKind::Busy, then_secs: 180, .. })), "{block:?}");
    let secs = block.wait.unwrap().secs(unix_now()).unwrap();
    assert!((245..=250).contains(&secs), "{secs}");
    let json = serde_json::to_string(&block).unwrap();
    assert!(!json.contains("ragile") && !json.contains("Red"), "{json}");

    // Disruption only protects the Hunted, so curses stack on a Hunter.
    for caster in [RED, BLUE] {
        let lethargy = game.grant(caster, "lethargy").await;
        game.play(caster, play(lethargy, Some(GREEN))).await.unwrap();
    }

    // Photo & Task protects everyone.
    let lava = game.grant(BLUE, "lava").await;
    let again = game.grant(GREEN, "lava").await;
    game.play(BLUE, play(lava, Some(RED))).await.unwrap();
    game.play_refused(GREEN, play(again, Some(RED)), "Photo & Task is busy")
        .await;

    // Once the curse runs out its card is discarded, The Box isn't told
    // twice, and the channel cools down.
    let fragile_on_blue = game.hand(BLUE).await.into_iter().find(|c| c.1 == "fragile").unwrap().0;
    let curse_id = game.effect_id("box_fragile", BLUE).await;
    let changes = game.run_clock(71).await;
    assert!(changes.effects && changes.teams.contains(&BLUE));
    // The Box also times it, but its clock may lag the server's.
    assert!(matches!(changes.boxes.as_slice(), [BoxOp::Cancel(id)] if *id == curse_id));
    assert_eq!(game.fate(fragile_on_blue).await, ("discard".into(), Some("expired".into())));
    game.play_refused(GREEN, play(second, Some(BLUE)), "Box Movement is cooling down")
        .await;
    game.run_clock(180).await;
    game.play(GREEN, play(second, Some(BLUE))).await.unwrap();
}

#[tokio::test]
async fn a_card_in_the_hand_says_whom_it_waits_for_and_how_long() {
    let game = start(
        &[
            curse("fragile", 50, json!({"channel": "box_movement", "copies": 3,
                "targeting": {"target": "hunted", "not_during_tag_immunity": true},
                "effects": [{"type": "box_fragile", "duration_secs": 60}]})),
            curse("lethargy", 30, json!({"channel": "task_prompt", "copies": 3,
                "targeting": {"target": "any_team"},
                "effects": [{"type": "lethargy", "duration_secs": 60}]})),
            curse("lava", 40, json!({"channel": "task_prompt",
                "targeting": {"target": "any_team", "deadline_secs": 120},
                "verify": {"capture": "photo", "reviewer": "gm_only"}})),
        ],
        CHANNELS,
    )
    .await;
    let kind = |block: &Option<PlayBlock>| block.as_ref().and_then(|b| Some(b.wait?.kind));

    // A curse for the Hunted is no use to them, nor while nobody is.
    let fragile = game.grant(RED, "fragile").await;
    let own = game.grant(BLUE, "fragile").await;
    assert_eq!(game.blocked(RED, fragile).await, None);
    assert_eq!(game.blocked(BLUE, own).await, Some(PlayBlock::new("Your team holds The Box")));

    // With one team busy the other can still take the curse.
    let mine = game.grant(RED, "lethargy").await;
    let on_blue = game.grant(GREEN, "lethargy").await;
    game.play(GREEN, play(on_blue, Some(BLUE))).await.unwrap();
    let status = game.table_of(RED).await.card(mine).unwrap().status.clone();
    assert_eq!(status.blocked, None);
    assert!(matches!(status.team_waits.as_slice(), [(BLUE, Wait { kind: WaitKind::Busy, ends: Some(_), then_secs: 60 })]), "{status:?}");

    // With both busy it waits for the first to come free. Green haven't seen
    // their curse yet, which nobody else is told: only that it can't be timed.
    let on_green = game.grant(BLUE, "lava").await;
    game.play(BLUE, play(on_green, Some(GREEN))).await.unwrap();
    let table = game.table_of(RED).await;
    let status = &table.card(mine).unwrap().status;
    let on_team = |team| status.team_wait(team, unix_now()).unwrap();
    assert_eq!(on_team(GREEN), Wait { kind: WaitKind::Busy, ends: None, then_secs: 60 });
    assert_eq!(status.blocked, Some(PlayBlock { reason: "Photo & Task".into(), wait: Some(on_team(BLUE)) }));
    game.run_clock(61).await;
    let cooling = game.blocked(RED, mine).await;
    assert_eq!(kind(&cooling), Some(WaitKind::Cooldown));

    // Immunity and a channel can both be in the way: the longer one shows.
    game.play(RED, play(fragile, Some(BLUE))).await.unwrap();
    let again = game.grant(RED, "fragile").await;
    game.run_sql(
        "INSERT INTO box_holds (game_id, team_id, started_at, start_reason) VALUES (1, 2, unixepoch() - 100, 'game_start');
         UPDATE game_sessions SET tag_immunity_secs = 100000;",
    )
    .await;
    assert_eq!(kind(&game.blocked(RED, again).await), Some(WaitKind::Immunity));
    game.play_refused(RED, play(again, Some(BLUE)), "Tag immunity is running").await;
    game.run_sql("UPDATE game_sessions SET tag_immunity_secs = 110").await;
    assert_eq!(kind(&game.blocked(RED, again).await), Some(WaitKind::Busy));

    // A handoff during a pause gives the new Hunted all of it, as their hold
    // only starts on resume.
    game.run_sql("UPDATE game_sessions SET status = 'paused', hunted_team_id = 3").await;
    let fresh = Some(Countdown::Paused { remaining_secs: 110 });
    assert_eq!(game.blocked(RED, again).await.unwrap().wait, Some(Wait { kind: WaitKind::Immunity, ends: fresh, then_secs: 0 }));

    game.run_sql("UPDATE game_sessions SET hunted_team_id = NULL").await;
    assert_eq!(game.blocked(RED, again).await, Some(PlayBlock::new("Nobody holds The Box")));
}

#[tokio::test]
async fn a_cooldown_that_ran_out_lets_a_play_in_before_its_row_expires() {
    let game = start(
        &[
            curse("fragile", 50, json!({"channel": "box_movement", "targeting": {"target": "hunted"},
                "effects": [{"type": "box_fragile", "duration_secs": 60}]})),
            power("radar", "hunter", json!({"channel": "box_movement", "targeting": {"target": "hunted"},
                "effects": [{"type": "lethargy", "duration_secs": 60}]})),
        ],
        CHANNELS,
    )
    .await;
    let fragile = game.grant(RED, "fragile").await;
    let radar = game.grant(RED, "radar").await;
    let cooldown = |left: i64| format!(
        "DELETE FROM timed_effects;
         INSERT INTO timed_effects (game_id, kind, effect_type, label, channel_key, target_team_id, duration_secs,
            remaining_secs, started_at, status, created_at)
         VALUES (1, 'channel_cooldown', 'channel_cooldown', 'Cooldown', 'box_movement', 2, 180, 180,
            unixepoch() - 180 + {left}, 'active', unixepoch());");
    game.run_sql(&cooldown(60)).await;
    game.play_refused(RED, play(fragile, Some(BLUE)), "Box Movement is cooling down · ").await;
    assert_eq!(game.blocked(RED, radar).await, None, "channels only limit curses");
    game.run_sql(&cooldown(0)).await;
    assert_eq!(game.blocked(RED, fragile).await, None);
    game.play(RED, play(fragile, Some(BLUE))).await.unwrap();
}

#[tokio::test]
async fn a_handoff_clears_box_curses_and_spoofs_but_not_proof_requests() {
    let game = start(
        &[
            curse("fragile", 50, json!({"channel": "box_movement", "targeting": {"target": "hunted"},
                "effects": [{"type": "box_fragile", "duration_secs": 300}]})),
            power("projection", "hunted", json!({
                "effects": [{"type": "box_projection", "duration_secs": 300, "bearing_deg": 90, "distance_m": 400}]})),
            power("scrying", "hunter", json!({"targeting": {"target": "hunted", "deadline_secs": 180},
                "verify": {"capture": "photo", "reviewer": "gm_only", "share_evidence_with": "caster"}})),
        ],
        CHANNELS,
    )
    .await;
    let fragile = game.grant(RED, "fragile").await;
    let projection = game.grant(BLUE, "projection").await;
    let scrying = game.grant(RED, "scrying").await;
    game.play(RED, play(fragile, Some(BLUE))).await.unwrap();
    game.play(BLUE, play(projection, None)).await.unwrap();
    game.play(RED, play(scrying, Some(BLUE))).await.unwrap();
    let curse_id = game.effect_id("box_fragile", BLUE).await;

    let mut tx = game.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let changes = handoff_tx(&mut tx, 1, RED, unix_now(), "claim", &mut StdRng::seed_from_u64(3))
        .await
        .unwrap();
    tx.commit().await.unwrap();

    assert!(matches!(changes.boxes.as_slice(), [BoxOp::Cancel(id)] if *id == curse_id));
    assert_eq!(game.fate(projection).await, ("spent".into(), Some("removed".into())));
    // No cooldown follows a handoff, and the proof request still stands.
    assert_eq!(game.active().await, [("deadline".into(), Some(BLUE))]);
    assert!(game.hand(BLUE).await.iter().any(|c| c.1 == "scrying"));
    assert!(!game.hand(BLUE).await.iter().any(|c| c.1 == "fragile"));
}

#[tokio::test]
async fn lethargy_not_it_blockers_and_swaps() {
    let game = start(
        &[
            challenge("task", json!({"copies": 6})),
            curse("lethargy", 25, json!({"channel": "disruption",
                "effects": [{"type": "lethargy", "duration_secs": 60}]})),
            power("radius", "hunter", json!({"effects": [{"type": "within_radius", "radius_m": 50}]})),
            curse("not-it", 45, json!({"channel": "task_prompt", "can_backfire": false,
                "targeting": {"target": "any_team", "deadline_secs": 180},
                "play_inputs": [{"key": "card", "label": "Challenge", "type": "own_hand_card"}],
                "effects": [{"type": "assign_challenge", "input": "card"}],
                "on_expire": [{"type": "add_time_secs", "delta": -90, "reason": "Missed Not It"}]})),
            curse("blocker", 40, json!({"targeting": {"target": "any_team"},
                "effects": [{"type": "replace_hand_card_blocker", "remove_cost_cash": 50}]})),
            power("swap", "any", json!({"targeting": {"target": "any_team"}, "effects": [{"type": "swap_hands"}]})),
        ],
        "UPDATE game_card_types SET starting = 1, hand_limit = 2 WHERE kind = 'challenge';
         INSERT INTO team_ledger (game_id, team_id, currency, delta, reason, source_type)
         VALUES (1, 3, 'time_secs', 300, 'Seed', 'admin');",
    )
    .await;
    game.sql(CHANNELS).await;

    // Lethargy stops Red's power-ups until it runs out.
    let lethargy = game.grant(BLUE, "lethargy").await;
    let radius = game.grant(RED, "radius").await;
    game.play(BLUE, play(lethargy, Some(RED))).await.unwrap();
    assert_eq!(game.table_of(RED).await.supply(kind("powerup")).blocked.as_deref(), Some("Lethargy"));
    game.play_refused(RED, located(radius, THE_BOX), "Lethargy").await;
    game.run_clock(61).await;
    assert_eq!(game.table_of(RED).await.supply(kind("powerup")).blocked, None);
    let answer = game.played(RED, located(radius, THE_BOX)).await;
    assert!(answer.starts_with("Yes"), "{answer}");
    assert_eq!(game.intel(RED).await, [answer]);

    // Not It passes Red's challenge to Green, whose clock waits to be seen.
    let task = game.hand(RED).await.into_iter().find(|c| c.1 == "task").unwrap().0;
    let not_it = game.grant(RED, "not-it").await;
    let mut req = play(not_it, Some(GREEN));
    req.inputs.insert("card".into(), task.to_string());
    game.play(RED, req).await.unwrap();
    let passed = game.table_of(GREEN).await;
    let card = passed.cards.iter().find(|c| c.face.card().title == "task" && c.status.seal.is_some()).unwrap();
    let seal = card.status.seal.as_ref().unwrap();
    let passed_by = SealKind::Assigned { by: "not-it".into(), backfired: false, cost: Some("1 min 30 s".into()) };
    assert_eq!(seal.kind, passed_by);
    assert_eq!(seal.countdown, Countdown::WaitingForNotice { duration_secs: 180 });
    // It has left Red's hand, but it isn't back in the deck yet.
    assert_eq!(game.fate(not_it).await, ("active".into(), Some("completed".into())));

    // Once seen, missing the deadline runs Not It's on_expire on Green.
    let assigned = game.effect_id("assign_challenge", GREEN).await;
    game.run_sql(&format!(
        "UPDATE timed_effects SET awaiting_notice = 0, started_at = {} WHERE id = {assigned}",
        unix_now()
    ))
    .await;
    game.run_clock(181).await;
    assert_eq!(game.balance(GREEN, "time_secs").await, 210);
    assert_eq!(game.fate(not_it).await.0, "discard");
    // The challenge stays with Green, off the clock.
    let kept = game.table_of(GREEN).await;
    let kept = kept.cards.iter().find(|c| c.instance_id == card.instance_id).unwrap();
    assert_eq!(kept.status.seal, None);
    let missed = |lost: Option<&str>| Some(Missed { by: "not-it".into(), lost: lost.map(Into::into) });
    assert_eq!(kept.status.missed, missed(Some("1 min 30 s")));

    // A blocker takes a challenge's place and fills its slot until paid off.
    let blocker = game.grant(RED, "blocker").await;
    let before = game.table_of(BLUE).await.supply(kind("challenge")).held;
    game.play(RED, play(blocker, Some(BLUE))).await.unwrap();
    let blue = game.table_of(BLUE).await;
    assert_eq!(blue.supply(kind("challenge")).held, before, "one challenge discarded, one slot blocked");
    let blocking = blue
        .cards
        .iter()
        .find(|c| c.status.in_play == Some(InPlay::Blocker { cost: 50 }))
        .unwrap()
        .instance_id;
    game.grant(BLUE, "task").await;
    game.refused("blue", BLUE, Action::Draw(kind("challenge")), "Hand limit").await;
    game.act("blue", BLUE, Action::ClearBlocker { instance_id: blocking })
        .await
        .unwrap();
    assert_eq!(game.cash(BLUE).await, 150);
    assert_eq!(game.fate(blocking).await, ("discard".into(), Some("removed".into())));
    game.act("blue", BLUE, Action::Draw(kind("challenge"))).await.unwrap();

    // Swapping trades loose challenges, even with a claim lock waiting.
    game.sql("INSERT INTO team_challenge_locks (game_id, team_id, reason, created_at) VALUES (1, 2, 'claim', 0)")
        .await;
    let red_before = game.keys(RED).await.into_iter().filter(|k| k == "task").count();
    let blue_before = game.keys(BLUE).await.into_iter().filter(|k| k == "task").count();
    assert_eq!(red_before, 0);
    let swap = game.grant(BLUE, "swap").await;
    game.play(BLUE, play(swap, Some(RED))).await.unwrap();
    assert_eq!(game.keys(RED).await.into_iter().filter(|k| k == "task").count(), blue_before);
    // Red had nothing to give, so Blue draws the challenge it owes.
    assert_eq!(game.keys(BLUE).await.into_iter().filter(|k| k == "task").count(), 1);
    assert!(matches!(game.lock(BLUE).await, Some(Lock::Picked(_))));
}

#[tokio::test]
async fn a_thermometer_rolls_its_scale_once_and_keeps_it() {
    let game = start(
        &[power("thermometer", "hunter", json!({
            "usage": {"charges": 3, "cooldown_secs": 0, "expires_after_secs": 600},
            "effects": [{"type": "hotter_colder", "hottest_m": 40, "coldest_m": 2000}]}))],
        "",
    )
    .await;
    let field = || Field { box_fix: fixed(THE_BOX), place: None };
    let scale = async |card: i64| -> (f64, f64) {
        sqlx::query_as(
            "SELECT params_json ->> '$.scale.hottest_m', params_json ->> '$.scale.coldest_m'
             FROM timed_effects WHERE card_instance_id = ? AND effect_type = 'hotter_colder'",
        )
        .bind(card)
        .fetch_one(&game.pool)
        .await
        .unwrap()
    };
    let mut rolled = Vec::new();
    for _ in 0..3 {
        let card = game.grant(RED, "thermometer").await;
        game.play_with(RED, located(card, at(-16.93, 145.7781)), field()).await.unwrap();
        let first = scale(card).await;
        assert!((26.0..=60.0).contains(&first.0) && (1333.0..=3000.0).contains(&first.1), "{first:?}");
        game.act("red", RED, Action::Press { instance_id: card, fix: THE_BOX, field: field() }).await.unwrap();
        let after = scale(card).await;
        assert!((after.0 - first.0).abs() < 1e-6 && (after.1 - first.1).abs() < 1e-6, "{first:?} became {after:?}");
        rolled.push(first);
    }
    assert!(rolled.iter().any(|&s| s != rolled[0]), "{rolled:?}");
}

#[tokio::test]
async fn spoofs_fool_location_power_ups_and_the_thermometer_counts_its_charges() {
    let game = start(
        &[
            power("decoy", "hunted", json!({
                "effects": [{"type": "box_decoy", "duration_secs": 300, "bearing_deg": 90, "distance_m": 200, "speed_mps": 2.0}]})),
            power("dowsing", "hunter", json!({"effects": [{"type": "bearing", "duration_secs": 120}]})),
            power("farsighted", "hunter", json!({"effects": [{"type": "within_radius", "radius_m": 50}]})),
            power("thermometer", "hunter", json!({
                "usage": {"charges": 2, "cooldown_secs": 60, "expires_after_secs": 600},
                "effects": [{"type": "hotter_colder", "vary_pct": 0}]})),
            power("takeout", "hunter", json!({"effects": [{"type": "nearest_place", "place_type": "restaurant"}]})),
        ],
        "",
    )
    .await;
    let decoy = game.grant(BLUE, "decoy").await;
    game.play(BLUE, play(decoy, None)).await.unwrap();

    // 50 s on, the decoy has walked 100 m east while The Box went north.
    game.run_clock(50).await;
    let north = at(-16.91, 145.7781);
    let mut conn = game.pool.acquire().await.unwrap();
    let session = games::game_on(&mut *conn, 1).await.unwrap().unwrap();
    let spot = signature(&mut conn, &session, fixed(north), unix_now()).await.unwrap().position;
    drop(conn);
    assert!((gps::distance_m(THE_BOX, spot) - 100.0).abs() < 2.0);

    // Standing on the real Box, Farsighted still says no.
    let farsighted = game.grant(RED, "farsighted").await;
    let field = || Field {
        box_fix: fixed(north),
        place: None,
    };
    let answer = game.play_with(RED, located(farsighted, north), field()).await.unwrap();
    assert!(answer.played.as_ref().unwrap().starts_with("No: The Box is more than 50 m"));
    // The answer comes back on the card, which has left the hand.
    let report = game.learned(RED, &answer).await;
    assert_eq!(
        report.finding,
        Finding::WithinRadius { radius_m: 50.0, outcome: Some(CheckOutcome::Fail) }
    );
    assert_eq!(report.face.unwrap().card().title, report.title);
    let mut conn = game.pool.acquire().await.unwrap();
    assert_eq!(reports(&mut conn, 1, BLUE, answer.learned).await.unwrap(), [], "only its own team's");
    drop(conn);

    // Dowsing gives a bearing only, and stays live to read again.
    let dowsing = game.grant(RED, "dowsing").await;
    let reading = game.play_with(RED, located(dowsing, THE_BOX), field()).await.unwrap();
    let reading = reading.played.unwrap();
    assert!(reading.contains("° E"), "{reading}");
    assert!(!reading.contains(" m"), "{reading}");
    let dowsing_card = game.table_of(RED).await.cards.into_iter().find(|c| c.instance_id == dowsing).unwrap();
    assert_eq!(dowsing_card.status.in_play, Some(InPlay::Bearing));

    // The Thermometer takes its first reading, then waits a minute.
    let thermometer = game.grant(RED, "thermometer").await;
    game.play_with(RED, located(thermometer, at(-16.93, 145.7781)), field()).await.unwrap();
    let card = game.table_of(RED).await.cards.into_iter().find(|c| c.instance_id == thermometer).unwrap();
    let Some(InPlay::Charges { used: 1, total: 2, next: Some(Countdown::Running { .. }), heats, said }) = card.status.in_play else {
        panic!("{:?}", card.status);
    };
    assert_eq!(heats, [Heat::Cold]);
    assert_eq!(said, fresh("Cold: reading 1 of 2."));
    assert!(matches!(card.status.seal, Some(ref s) if s.kind == SealKind::Benefit));
    let press = || Action::Press {
        instance_id: thermometer,
        fix: THE_BOX,
        field: field(),
    };
    game.refused("red", RED, press(), "Wait for the next reading").await;
    game.run_clock(61).await;
    let changes = game.act("red", RED, press()).await.unwrap();
    assert_eq!(changes.played.as_ref().unwrap(), &fresh("Hot: reading 2 of 2, warmer than the last one."));
    // The last reading spends the card, so its report has them all.
    let heats = vec![Heat::Cold, Heat::Hot];
    assert_eq!(game.learned(RED, &changes).await.finding, Finding::Temperature { heats, total: 2 });
    assert_eq!(game.fate(thermometer).await, ("spent".into(), Some("expired".into())));

    // Take-Out names the place looked up before the play, unless the
    // signature has moved off it since.
    let takeout = game.grant(RED, "takeout").await;
    let mut conn = game.pool.acquire().await.unwrap();
    let near = signature(&mut conn, &session, fixed(north), unix_now()).await.unwrap().position;
    drop(conn);
    let place = |near| Field {
        box_fix: fixed(north),
        place: Some(Place {
            found: Found::Osm("Coral Diner".into()),
            near,
        }),
    };
    game.play_refused_with(RED, play(takeout, None), place(north), "signature moved").await;
    let named = game.play_with(RED, play(takeout, None), place(near)).await.unwrap();
    assert_eq!(game.learned(RED, &named).await.finding, Finding::NearestPlace { name: "Coral Diner".into() });
    assert_eq!(named.played.unwrap(), fresh("The nearest restaurant to The Box is Coral Diner."));
}

#[tokio::test]
async fn googles_name_for_a_place_is_never_kept() {
    let game = start(
        &[power("takeout", "hunter", json!({"effects": [{"type": "nearest_place", "place_type": "restaurant"}]}))],
        "",
    )
    .await;
    let takeout = game.grant(RED, "takeout").await;
    let place = GooglePlace { name: "Reef Grill".into(), providers: vec![] };
    let field = Field {
        box_fix: fixed(THE_BOX),
        place: Some(Place { found: Found::Google { id: "reef-1".into(), place }, near: THE_BOX }),
    };
    let changes = game.play_with(RED, play(takeout, None), field).await.unwrap();
    assert_eq!(changes.played.as_ref().unwrap(), &fresh("The nearest restaurant to The Box."));
    let report = game.learned(RED, &changes).await;
    assert_eq!(report.finding, Finding::GooglePlace { place: None });
    assert_eq!(report.summary, fresh("The nearest restaurant to The Box."));

    // The report has only the ID, for its own team to ask with.
    let mut conn = game.pool.acquire().await.unwrap();
    assert_eq!(google_place_id(&mut conn, 1, RED, report.id).await.unwrap().as_deref(), Some("reef-1"));
    assert_eq!(google_place_id(&mut conn, 1, BLUE, report.id).await.unwrap(), None);
    let tables: Vec<String> = sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table'").fetch_all(&mut *conn).await.unwrap();
    for table in tables {
        let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info(?)").bind(&table).fetch_all(&mut *conn).await.unwrap();
        for column in columns {
            let sql = format!(r#"SELECT count(*) FROM "{table}" WHERE CAST("{column}" AS TEXT) LIKE '%Reef Grill%'"#);
            let kept: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).fetch_one(&mut *conn).await.unwrap();
            assert_eq!(kept, 0, "{table}.{column}");
        }
    }
}

#[tokio::test]
async fn a_reading_says_how_old_the_boxs_fix_was() {
    let game = start(
        &[
            power("farsighted", "hunter", json!({"effects": [{"type": "within_radius", "radius_m": 50}]})),
            power("dowsing", "hunter", json!({"effects": [{"type": "bearing", "duration_secs": 120}]})),
        ],
        "",
    )
    .await;
    // The Box last had a fix five minutes ago, say under a roof.
    let fixed_at = unix_now() - 5 * 60;
    let stale = || Field {
        box_fix: Some(BoxFix {
            position: THE_BOX,
            fixed_at,
        }),
        place: None,
    };
    let farsighted = game.grant(RED, "farsighted").await;
    let answer = game.play_with(RED, located(farsighted, THE_BOX), stale()).await.unwrap().played.unwrap();
    assert_eq!(answer, "Yes: The Box is within 50 m of you. Based on where The Box was 5 min ago.");
    assert_eq!(game.intel(RED).await, [answer]);
    let kept: i64 = sqlx::query_scalar("SELECT json_extract(payload_json, '$.box_fixed_at') FROM team_intel_reports")
        .fetch_one(&game.pool)
        .await
        .unwrap();
    assert_eq!(kept, fixed_at);

    // Dowsing's later readings say so too.
    let dowsing = game.grant(RED, "dowsing").await;
    game.play_with(RED, play(dowsing, None), stale()).await.unwrap();
    let mut conn = game.pool.acquire().await.unwrap();
    let session = games::game_on(&mut *conn, 1).await.unwrap().unwrap();
    let box_fix = stale().box_fix;
    let read = dowse(&mut conn, &session, RED, dowsing, at(-16.93, 145.7781), box_fix, unix_now()).await.unwrap();
    assert_eq!(read.text, "The Box is 0° N from you. Based on where The Box was 5 min ago.");
    assert_eq!(read.bearing_deg, 0.0);
    // A compass in Cairns points east of true north.
    assert!((6.0..8.0).contains(&read.declination_deg), "{}", read.declination_deg);
}

#[tokio::test]
async fn echo_names_the_gamemasters_sector_that_holds_the_signature() {
    let game = start(&[power("echo", "hunter", json!({"effects": [{"type": "sector"}]}))], "").await;
    let sector = |name: &str, south: f64| {
        let outline = json!([[145.777, south], [145.779, south], [145.779, south + 0.002], [145.777, south + 0.002]]);
        format!("INSERT INTO game_sectors(game_id, name, outline_json) VALUES (1, '{name}', '{outline}');")
    };
    game.run_sql(&sector("Lagoon", -16.9196)).await;

    // One sector can't tell the Hunters anything, so Echo waits.
    let echo = game.grant(RED, "echo").await;
    game.play_refused(RED, play(echo, None), "at least two sectors").await;
    assert_eq!(game.fate(echo).await.1, None);

    game.run_sql(&sector("Esplanade", -16.9176)).await;
    assert_eq!(game.played(RED, play(echo, None)).await, fresh("The Box is in Lagoon."));
    // A sector drawn over it is on top where they overlap.
    game.run_sql(&sector("Pier", -16.9190)).await;
    let echo = game.grant(RED, "echo").await;
    assert_eq!(game.played(RED, play(echo, None)).await, fresh("The Box is in Pier."));
    let away = Field {
        box_fix: fixed(at(-16.95, 145.7781)),
        place: None,
    };
    let echo = game.grant(RED, "echo").await;
    let answer = game.play_with(RED, play(echo, None), away).await.unwrap();
    assert_eq!(answer.played.unwrap(), fresh("The Box is outside every sector."));
    // The answer keeps the sector as it was drawn.
    let kept: String = sqlx::query_scalar(
        "SELECT json_extract(payload_json, '$.sectors[0].name') FROM team_intel_reports WHERE kind = 'sector' ORDER BY id LIMIT 1",
    )
    .fetch_one(&game.pool)
    .await
    .unwrap();
    assert_eq!(kept, "Lagoon");
}

#[tokio::test]
async fn each_hunters_radar_clock_waits_until_they_have_seen_it() {
    let game = start(
        &[power("radar", "hunted", json!({
            "targeting": {"target": "all_hunters", "deadline_secs": 120},
            "verify": {"capture": "gps", "reviewer": "auto_gps", "share_evidence_with": "caster"},
            "on_expire": [{"type": "add_time_secs", "delta": -60, "reason": "Ignored Radar"}]}))],
        "INSERT INTO team_ledger (game_id, team_id, currency, delta, reason, source_type)
         VALUES (1, 1, 'time_secs', 300, 'Seed', 'admin'), (1, 3, 'time_secs', 300, 'Seed', 'admin');",
    )
    .await;
    let radar = game.grant(BLUE, "radar").await;
    let changes = game.play(BLUE, play(radar, None)).await.unwrap();
    assert!(changes.comms, "each Hunter is texted");
    assert_eq!(changes.teams, [RED, GREEN].into());

    // Each Hunter gets their own copy and their own deadline, linked to
    // the text that tells them.
    let deadlines: Vec<(i64, bool, Option<i64>)> = sqlx::query_as(
        "SELECT target_team_id, awaiting_notice, started_at FROM timed_effects
         WHERE effect_type = 'deadline' ORDER BY target_team_id",
    )
    .fetch_all(&game.pool)
    .await
    .unwrap();
    assert_eq!(deadlines, [(RED, true, None), (GREEN, true, None)]);
    let linked: i64 = sqlx::query_scalar("SELECT count(DISTINCT effect_id) FROM comms_queue WHERE effect_id IS NOT NULL")
        .fetch_one(&game.pool)
        .await
        .unwrap();
    assert_eq!(linked, 2);
    for team in [RED, GREEN] {
        let table = game.table_of(team).await;
        let seal = table.cards.iter().find_map(|c| c.status.seal.clone()).unwrap();
        assert_eq!(seal.kind, SealKind::Deadline);
        assert_eq!(seal.countdown, Countdown::WaitingForNotice { duration_secs: 120 });
    }

    // A pause and resume doesn't start a clock nobody has seen.
    let mut tx = game.pool.begin().await.unwrap();
    pause(&mut tx, unix_now()).await;
    resume(&mut tx, unix_now()).await;
    tx.commit().await.unwrap();
    assert!(!game.run_clock(1000).await.effects);

    // Red sees it; only Red's clock runs out.
    let red = game.effect_id("deadline", RED).await;
    game.run_sql(&format!(
        "UPDATE timed_effects SET awaiting_notice = 0, started_at = {} WHERE id = {red}",
        unix_now()
    ))
    .await;
    game.run_clock(121).await;
    assert_eq!(game.balance(RED, "time_secs").await, 240);
    assert_eq!(game.balance(GREEN, "time_secs").await, 300);
    assert_eq!(game.active().await, [("deadline".into(), Some(GREEN))]);
}

#[tokio::test]
async fn a_text_to_every_hunter_starts_only_its_own_team_s_clock() {
    let game = start(
        &[power("radar", "hunted", json!({
            "targeting": {"target": "all_hunters", "deadline_secs": 120},
            "verify": {"capture": "gps", "reviewer": "auto_gps", "share_evidence_with": "caster"},
            "on_play": [{"type": "send_sms", "to": "all_hunters", "body": "Radar: open the website"}]}))],
        "",
    )
    .await;
    let radar = game.grant(BLUE, "radar").await;
    game.play(BLUE, play(radar, None)).await.unwrap();
    // Every message linked to a deadline went to that deadline's team.
    let linked: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT p.team_id, e.target_team_id FROM comms_queue q
         JOIN players p ON p.id = q.player_id JOIN timed_effects e ON e.id = q.effect_id
         ORDER BY q.id",
    )
    .fetch_all(&game.pool)
    .await
    .unwrap();
    assert!(!linked.is_empty());
    assert!(linked.iter().all(|(to, deadline)| to == deadline), "{linked:?}");
    for team in [RED, GREEN] {
        assert!(linked.iter().any(|&(to, _)| to == team));
    }
}

#[tokio::test]
async fn a_backfire_plays_the_curse_on_its_buyer() {
    let game = start(
        &[curse("slow", 20, json!({"channel": "disruption",
            "effects": [{"type": "lethargy", "duration_secs": 60}],
            "on_play": [{"type": "add_cash", "delta": 25, "to": "self"}]}))],
        "UPDATE game_card_types SET odds_json = json_set(odds_json, '$.steps', json('[{\"spend\":50,\"rarity\":20,\"backfire\":1},{\"spend\":300,\"rarity\":20,\"backfire\":1}]')) WHERE kind = 'curse';",
    )
    .await;
    let changes = game.act("red", RED, game.buy(RED, 60).await).await.unwrap();
    assert_eq!(changes.backfires.len(), 1);
    // No caster: nothing names one, and no caster's reward is paid.
    let source: Option<i64> = sqlx::query_scalar("SELECT source_team_id FROM timed_effects WHERE effect_type = 'lethargy'")
        .fetch_one(&game.pool)
        .await
        .unwrap();
    assert_eq!(source, None);
    assert_eq!(game.cash(RED).await, 140);
    assert_eq!(game.table_of(RED).await.supply(kind("powerup")).blocked.as_deref(), Some("Lethargy"));
}

#[tokio::test]
async fn a_backfire_makes_the_curses_choices_at_random() {
    let game = start(
        &[
            challenge("task", json!({"copies": 4})),
            curse("not-it", 45, json!({"copies": 2,
                "targeting": {"target": "any_team", "deadline_secs": 180},
                "play_inputs": [{"key": "card", "label": "Challenge", "type": "own_hand_card"}],
                "effects": [{"type": "assign_challenge", "input": "card"}]})),
            curse("note", 45, json!({"copies": 2,
                "play_inputs": [{"key": "note", "label": "Note", "type": "text"}]})),
        ],
        "UPDATE game_card_types SET odds_json = json_set(odds_json, '$.steps', json('[{\"spend\":50,\"rarity\":20,\"backfire\":1},{\"spend\":300,\"rarity\":20,\"backfire\":1}]')) WHERE kind = 'curse';
         UPDATE game_card_types SET starting = 1 WHERE kind = 'challenge';",
    )
    .await;
    // A curse with free text can't backfire, so only Not It can.
    let changes = game.act("red", RED, game.buy(RED, 60).await).await.unwrap();
    assert_eq!(changes.backfires.len(), 1);
    // Not It puts one of Red's own challenges on the clock, in Red's hand.
    let task = game.hand(RED).await.into_iter().find(|c| c.1 == "task").unwrap().0;
    let assigned: (i64, Option<i64>, bool) = sqlx::query_as(
        "SELECT card_instance_id, source_team_id, awaiting_notice FROM timed_effects
         WHERE effect_type = 'assign_challenge'",
    )
    .fetch_one(&game.pool)
    .await
    .unwrap();
    assert_eq!(assigned, (task, None, true));
    let seal = game.table_of(RED).await.card(task).unwrap().status.seal.clone().unwrap();
    assert_eq!(seal.kind, SealKind::Assigned { by: "not-it".into(), backfired: true, cost: None });

    // Red's only challenge is on the clock, and Not It is already on Red,
    // so nothing else can backfire on Red.
    let quote = game.buy(RED, 60).await;
    let changes = game.act("red", RED, quote).await.unwrap();
    assert!(changes.backfires.is_empty());
}

#[tokio::test]
async fn a_backfire_never_repeats_a_curse_already_on_the_buyer() {
    let game = start(
        &[curse("slow", 20, json!({"copies": 3, "effects": [{"type": "lethargy", "duration_secs": 60}]}))],
        "UPDATE game_card_types SET odds_json = json_set(odds_json, '$.steps', json('[{\"spend\":50,\"rarity\":20,\"backfire\":1},{\"spend\":300,\"rarity\":20,\"backfire\":1}]')) WHERE kind = 'curse';",
    )
    .await;
    assert_eq!(game.act("red", RED, game.buy(RED, 60).await).await.unwrap().backfires.len(), 1);
    let again = game.act("red", RED, game.buy(RED, 60).await).await.unwrap();
    assert!(again.backfires.is_empty(), "the second draw is a normal curse");
    assert_eq!(game.hand(RED).await.iter().filter(|c| c.3 == "held").count(), 1);
}

#[tokio::test]
async fn a_backfired_swap_trades_with_a_random_team() {
    let game = start(
        &[
            challenge("task", json!({"copies": 3})),
            curse("swap", 30, json!({"targeting": {"target": "any_team"}, "effects": [{"type": "swap_hands"}]})),
        ],
        "UPDATE game_card_types SET odds_json = json_set(odds_json, '$.steps', json('[{\"spend\":50,\"rarity\":20,\"backfire\":1},{\"spend\":300,\"rarity\":20,\"backfire\":1}]')) WHERE kind = 'curse';
         UPDATE game_card_types SET starting = 1 WHERE kind = 'challenge';",
    )
    .await;
    let mine = game.hand(RED).await.into_iter().find(|c| c.1 == "task").unwrap().0;
    let changes = game.act("red", RED, game.buy(RED, 60).await).await.unwrap();
    assert_eq!(changes.backfires.len(), 1);
    let rival = *changes.teams.iter().find(|&&t| t != RED).unwrap();
    assert!(rival == BLUE || rival == GREEN);
    assert_eq!(game.closed(mine).await.as_deref(), Some("removed"));
    assert!(game.keys(rival).await.contains(&"task".to_string()));
}

#[tokio::test]
async fn a_backfire_never_repeats_a_not_it_already_on_the_clock() {
    let game = start(
        &[
            challenge("task", json!({"copies": 4})),
            curse("not-it", 45, json!({"copies": 2,
                "targeting": {"target": "any_team", "deadline_secs": 180},
                "play_inputs": [{"key": "card", "label": "Challenge", "type": "own_hand_card"}],
                "effects": [{"type": "assign_challenge", "input": "card"}]})),
        ],
        "UPDATE game_card_types SET odds_json = json_set(odds_json, '$.steps', json('[{\"spend\":50,\"rarity\":20,\"backfire\":1},{\"spend\":300,\"rarity\":20,\"backfire\":1}]')) WHERE kind = 'curse';
         UPDATE game_card_types SET starting = 2 WHERE kind = 'challenge';",
    )
    .await;
    assert_eq!(game.act("red", RED, game.buy(RED, 60).await).await.unwrap().backfires.len(), 1);
    // Nobody holds Not It's own card, but its clock is on Red's challenge,
    // so the other copy can't backfire on Red's spare one.
    let quote = game.buy(RED, 60).await;
    assert!(game.act("red", RED, quote).await.unwrap().backfires.is_empty());
}

#[tokio::test]
async fn a_backfire_s_penalty_comes_out_of_what_the_purchase_left() {
    let game = start(
        &[curse("slow", 20, json!({"effects": [{"type": "lethargy", "duration_secs": 60}],
            "on_play": [{"type": "add_cash", "delta": -20, "to": "target"}]}))],
        "UPDATE game_card_types SET odds_json = json_set(odds_json, '$.steps', json('[{\"spend\":50,\"rarity\":20,\"backfire\":1},{\"spend\":300,\"rarity\":20,\"backfire\":1}]')) WHERE kind = 'curse';
         INSERT INTO team_ledger (game_id, team_id, currency, delta, reason, source_type)
         VALUES (1, 1, 'cash', -140, 'Spent', 'admin');",
    )
    .await;
    // Red's last $60 buys the curse, so the backfire has nothing to take.
    let changes = game.act("red", RED, game.buy(RED, 60).await).await.unwrap();
    assert_eq!(changes.backfires.len(), 1);
    assert_eq!(game.cash(RED).await, 0);
}

#[tokio::test]
async fn a_passed_challenge_keeps_the_steps_already_done() {
    let steps = json!({"checkpoints": [
        {"id": "one", "label": "One", "reward_cash": 10, "verify": {"capture": "photo"}},
        {"id": "two", "label": "Two", "verify": {"capture": "photo"}}]});
    let game = start(
        &[
            challenge("steps", steps),
            curse("not-it", 45, json!({"can_backfire": false,
                "targeting": {"target": "any_team", "deadline_secs": 180},
                "play_inputs": [{"key": "card", "label": "Challenge", "type": "own_hand_card"}],
                "effects": [{"type": "assign_challenge", "input": "card"}]})),
        ],
        "UPDATE game_card_types SET starting = 0 WHERE kind = 'challenge'",
    )
    .await;
    let task = game.grant(RED, "steps").await;
    game.approve(RED, task, Some("one")).await.unwrap();
    assert_eq!(game.cash(RED).await, 210);
    let not_it = game.grant(RED, "not-it").await;
    let mut req = play(not_it, Some(GREEN));
    req.inputs.insert("card".into(), task.to_string());
    game.play(RED, req).await.unwrap();

    // Green picks up at step two: step one shows done and doesn't pay again.
    let passed = game.hand(GREEN).await.into_iter().find(|c| c.1 == "steps").unwrap().0;
    let table = game.table_of(GREEN).await;
    let card = table.cards.iter().find(|c| c.instance_id == passed).unwrap();
    assert_eq!(card.status.checkpoint("one"), card_studio::card_table::CheckpointState::Approved);
    game.approve(GREEN, passed, Some("one")).await.unwrap();
    assert_eq!(game.cash(GREEN).await, 200);
    game.approve(GREEN, passed, Some("two")).await.unwrap();
    assert_eq!(game.closed(passed).await.as_deref(), Some("completed"));
    assert_eq!(game.cash(RED).await, 210, "Red keeps what step one paid");
}

#[tokio::test]
async fn dowsing_and_spoofs_stop_at_their_own_end_before_the_sweep() {
    let game = start(
        &[
            power("dowsing", "hunter", json!({"effects": [{"type": "bearing", "duration_secs": 120}]})),
            power("decoy", "hunted", json!({
                "effects": [{"type": "box_decoy", "duration_secs": 300, "bearing_deg": 90, "distance_m": 200, "speed_mps": 2.0}]})),
            curse("lethargy", 25, json!({"effects": [{"type": "lethargy", "duration_secs": 60}]})),
        ],
        "",
    )
    .await;
    let dowsing = game.grant(RED, "dowsing").await;
    game.play(RED, located(dowsing, THE_BOX)).await.unwrap();
    let now = unix_now();
    game.dowsed(RED, dowsing, now).await.unwrap();

    // Lethargy stops the reading, as it stops a play.
    let lethargy = game.grant(BLUE, "lethargy").await;
    game.play(BLUE, play(lethargy, Some(RED))).await.unwrap();
    let error = game.dowsed(RED, dowsing, now).await.unwrap_err().to_string();
    assert!(error.contains("Lethargy"), "{error}");
    game.dowsed(RED, dowsing, now + 61).await.unwrap();
    // Past its two minutes, Dowsing is over even if the sweep hasn't run.
    let error = game.dowsed(RED, dowsing, now + 121).await.unwrap_err().to_string();
    assert!(error.contains("run out"), "{error}");

    // A decoy past its end no longer moves the signature.
    let decoy = game.grant(BLUE, "decoy").await;
    game.play(BLUE, play(decoy, None)).await.unwrap();
    let mut conn = game.pool.acquire().await.unwrap();
    let session = games::game_on(&mut *conn, 1).await.unwrap().unwrap();
    let now = unix_now();
    let spoofed = signature(&mut conn, &session, fixed(THE_BOX), now + 50).await.unwrap().position;
    assert!(gps::distance_m(THE_BOX, spoofed) > 50.0);
    let real = signature(&mut conn, &session, fixed(THE_BOX), now + 301).await.unwrap().position;
    assert_eq!(real, THE_BOX);
}

impl Game {
    /// Read a *Dowsing* bearing at `now` from just south of The Box.
    async fn dowsed(&self, team: i64, instance: i64, now: i64) -> Result<crate::models::BearingReading> {
        let mut conn = self.pool.acquire().await.unwrap();
        let session = games::game_on(&mut *conn, 1).await.unwrap().unwrap();
        dowse(&mut conn, &session, team, instance, at(-16.93, 145.7781), fixed(THE_BOX), now).await
    }
}

mod prompts {
    //! Proof for cards played on a team, through the same submissions as a
    //! challenge's.
    use super::*;
    use crate::server::{
        cards::prompt::{notice_tx, require_in_time, Notice, APPEAL_SECS, UPLOAD_GRACE_SECS},
        submissions::{self, media_for, Media, Step, UploadMeta},
    };
    use card_studio::schema::SINGLE_STEP_CHECKPOINT;
    use proof::capture::CaptureMeta;

    const SCRYING: &str = r#"{"targeting": {"target": "hunted", "deadline_secs": 180},
        "verify": {"capture": "photo", "reviewer": "gm_only", "share_evidence_with": "caster"},
        "on_expire": [{"type": "add_time_secs", "delta": -120, "reason": "Ignored Scrying"}]}"#;

    const SEED_TIME: &str = "INSERT INTO team_ledger (game_id, team_id, currency, delta, reason, source_type)
        SELECT 1, id, 'time_secs', 300, 'Seed', 'admin' FROM teams;";

    fn photo_meta() -> UploadMeta {
        UploadMeta {
            capture: CaptureMeta {
                width: Some(1600),
                height: Some(1200),
                ..CaptureMeta::default()
            },
            ..UploadMeta::default()
        }
    }

    impl Game {
        /// The card another team played on `team`.
        async fn incoming(&self, team: i64) -> i64 {
            sqlx::query_scalar("SELECT id FROM game_card_instances WHERE team_id = ? AND acquired_via = 'incoming'")
                .bind(team)
                .fetch_one(&self.pool)
                .await
                .unwrap()
        }

        async fn notice(&self, notice: Notice) -> Changes {
            let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
            let changes = notice_tx(&mut tx, 1, notice, unix_now()).await.unwrap();
            tx.commit().await.unwrap();
            changes
        }

        /// Start `team`'s deadline on `instance` `ago` seconds back.
        async fn started(&self, instance: i64, ago: i64) {
            self.run_sql(&format!(
                "UPDATE timed_effects SET awaiting_notice = 0, started_at = {} WHERE card_instance_id = {instance}",
                unix_now() - ago
            ))
            .await;
        }

        /// A photo `team` sent for `instance` `ago` seconds back, waiting for
        /// the Gamemaster.
        async fn sent(&self, team: i64, instance: i64, ago: i64) -> i64 {
            sqlx::query_scalar(
                "INSERT INTO submissions(game_id, team_id, instance_id, checkpoint_id, capture, status,
                    created_at, media_path, mime_type, bytes)
                 VALUES (1, ?, ?, ?, 'photo', 'needs_review', ?, ?, 'image/jpeg', 10) RETURNING id",
            )
            .bind(team)
            .bind(instance)
            .bind(SINGLE_STEP_CHECKPOINT)
            .bind(unix_now() - ago)
            .bind(format!("{instance}.jpg"))
            .fetch_one(&self.pool)
            .await
            .unwrap()
        }

        /// Blue begins sending a photo for `instance` at `at`, and gets its token.
        async fn begins_sending(&self, instance: i64, at: i64) -> Result<String> {
            let step = Step {
                game: 1,
                team: BLUE,
                instance,
                checkpoint: SINGLE_STEP_CHECKPOINT,
            };
            let token = submissions::issue_token(&self.pool, "blue", step, at).await?.token;
            submissions::claim(&self.pool, "blue", &token, &photo_meta(), at).await?;
            Ok(token)
        }

        /// The photo Blue began sending at `sent_at` arrives.
        async fn lands(&self, token: &str, sent_at: i64) -> i64 {
            let media = Media {
                path: format!("1/{token}.jpg"),
                mime: "image/jpeg",
                bytes: 600_000,
                meta: photo_meta(),
                sent_at,
            };
            submissions::record_upload(&self.pool, "blue", token, &media, sent_at + 1).await.unwrap().id
        }

        async fn settle(&self, submission: i64, by: &'static str, settle: Settle) -> Changes {
            let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
            let settled = settle_tx(&mut tx, &mut StdRng::seed_from_u64(5), submission, by, settle, unix_now())
                .await
                .unwrap()
                .unwrap();
            tx.commit().await.unwrap();
            settled.changes
        }

        async fn status_of(&self, submission: i64) -> String {
            sqlx::query_scalar("SELECT status FROM submissions WHERE id = ?")
                .bind(submission)
                .fetch_one(&self.pool)
                .await
                .unwrap()
        }
    }

    #[tokio::test]
    async fn a_prompt_starts_once_seen_waits_for_its_verdict_and_shares_the_proof() {
        let game = start(&[curse("scrying", 30, serde_json::from_str(SCRYING).unwrap())], SEED_TIME).await;
        let scrying = game.grant(RED, "scrying").await;
        let sent = game.play(RED, play(scrying, Some(BLUE))).await.unwrap();
        assert!(sent.played.unwrap().ends_with("The card comes back to you with what they send."));
        let prompt = game.incoming(BLUE).await;
        assert_eq!(game.table_of(RED).await.cards, [], "it has left Red's hand");

        // Only the team it was played on sends proof for it.
        let mut conn = game.pool.acquire().await.unwrap();
        assert!(open_checkpoint(&mut conn, 1, BLUE, prompt, SINGLE_STEP_CHECKPOINT).await.is_ok());
        assert!(open_checkpoint(&mut conn, 1, RED, scrying, SINGLE_STEP_CHECKPOINT).await.is_err());
        drop(conn);

        // Red having it on screen doesn't count; Blue's does.
        assert!(!game.notice(Notice::OnScreen { team: RED, instance: prompt }).await.effects);
        let seen = game.notice(Notice::OnScreen { team: BLUE, instance: prompt }).await;
        assert_eq!(seen.teams, [BLUE].into());
        let seal = game.table_of(BLUE).await.cards.iter().find_map(|c| c.status.seal.clone()).unwrap();
        assert!(matches!(seal.countdown, Countdown::Running { .. }), "{seal:?}");

        // Proof sent in time holds the deadline past its end until it's decided.
        game.started(prompt, 181).await;
        let proof = game.sent(BLUE, prompt, 100).await;
        assert!(!game.run_clock(0).await.effects);
        assert_eq!(game.active().await, [("deadline".into(), Some(BLUE))]);
        assert_eq!(next_due(&game.pool).await.unwrap(), None, "the scheduler doesn't spin on it");
        let seal = game.table_of(BLUE).await.cards.iter().find_map(|c| c.status.seal.clone()).unwrap();
        assert_eq!(seal.countdown, Countdown::AwaitingVerdict, "the seal stops counting down");
        assert_eq!(game.table_of(RED).await.cards, [], "and it isn't back until the photo is approved");

        // Approval fulfils it: no penalty and no reward, and Red sees the proof.
        let done = game.settle(proof, "gm", Settle::Approve { option: None }).await;
        assert_eq!(done.intel, [RED].into());
        assert!(done.teams.contains(&RED), "Red's hand is told");
        assert_eq!(game.fate(prompt).await, ("discard".into(), Some("completed".into())));
        assert!(game.active().await.is_empty());
        game.run_clock(1000).await;
        assert_eq!(game.balance(BLUE, "time_secs").await, 300);
        assert_eq!(game.cash(BLUE).await, 200);
        assert_eq!(game.intel(RED).await, ["Blue did scrying in time."]);
        let shared: Option<i64> = sqlx::query_scalar("SELECT submission_id FROM team_intel_reports WHERE team_id = ?")
            .bind(RED)
            .fetch_one(&game.pool)
            .await
            .unwrap();
        assert_eq!(shared, Some(proof));
        // Red's report shows the photo, but not where Blue was with The Box.
        let mut conn = game.pool.acquire().await.unwrap();
        let report = reports(&mut conn, 1, RED, None).await.unwrap().remove(0);
        drop(conn);
        let Finding::SharedEvidence(shown) = report.finding else { panic!("{:?}", report.finding) };
        assert_eq!(shown.media, Some((proof, CaptureMode::Photo)));
        assert_eq!(shown.fix, None);
        assert_eq!(report.face.unwrap().card().title, "scrying");
        let now = unix_now();
        assert!(media_for(&game.pool, None, Some("red"), proof, now).await.unwrap().is_some());
        assert!(media_for(&game.pool, None, Some("green"), proof, now).await.unwrap().is_none());

        // The card itself is back in Red's hand, and only Red's, with the photo on it.
        let back = game.table_of(RED).await.cards;
        let [card] = back.as_slice() else { panic!("{back:?}") };
        assert_eq!((card.instance_id, card.acquired_via), (scrying, AcquiredVia::Returned));
        let photo = ReturnedProof { team: "Blue".into(), proof: shown };
        assert_eq!(card.status.in_play, Some(InPlay::Returned { proofs: vec![photo] }));
        assert_eq!(game.table_of(BLUE).await.cards, []);
        assert_eq!(game.table_of(GREEN).await.cards, []);
        // It can't be played again, and only Red can put it away.
        game.refused("red", RED, Action::Play(play(scrying, Some(BLUE)), Field::default()), "can't be played now").await;
        let away = || Action::PutAway { instance_id: scrying };
        game.refused("blue", BLUE, away(), "already left").await;
        let revision = game.table_of(RED).await.revision;
        assert!(game.act("red", RED, away()).await.unwrap().changed);
        let table = game.table_of(RED).await;
        assert_eq!(table.cards, []);
        assert!(table.revision > revision);
        game.refused("red", RED, away(), "already left").await;
        // Red's log keeps it, photo and all.
        assert_eq!(game.intel(RED).await, ["Blue did scrying in time."]);
        assert!(media_for(&game.pool, None, Some("red"), proof, now).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn a_card_played_on_everyone_comes_back_once_with_each_answer() {
        let game = start(
            &[power("radar", "hunted", json!({
                "targeting": {"target": "all_hunters", "deadline_secs": 120},
                "verify": {"capture": "photo", "reviewer": "gm_only", "share_evidence_with": "caster"}}))],
            SEED_TIME,
        )
        .await;
        let radar = game.grant(BLUE, "radar").await;
        game.play(BLUE, play(radar, None)).await.unwrap();
        let teams = |table: TableState| -> Vec<Vec<String>> {
            let proofs = |c: &TableCard| match &c.status.in_play {
                Some(InPlay::Returned { proofs }) => proofs.iter().map(|p| p.team.clone()).collect(),
                other => panic!("{other:?}"),
            };
            table.cards.iter().map(proofs).collect()
        };
        let answer = async |team| {
            let prompt = game.incoming(team).await;
            game.started(prompt, 5).await;
            let proof = game.sent(team, prompt, 1).await;
            game.settle(proof, "gm", Settle::Approve { option: None }).await;
        };
        answer(RED).await;
        assert_eq!(teams(game.table_of(BLUE).await), [["Red"]]);
        answer(GREEN).await;
        assert_eq!(teams(game.table_of(BLUE).await), [["Red", "Green"]]);
        game.act("blue", BLUE, Action::PutAway { instance_id: radar }).await.unwrap();
        assert_eq!(game.table_of(BLUE).await.cards, []);
        assert_eq!(game.intel(BLUE).await.len(), 2);
    }

    #[tokio::test]
    async fn a_card_nobody_answered_in_time_stays_gone() {
        let game = start(&[curse("scrying", 30, serde_json::from_str(SCRYING).unwrap())], SEED_TIME).await;
        let scrying = game.grant(RED, "scrying").await;
        game.play(RED, play(scrying, Some(BLUE))).await.unwrap();
        let prompt = game.incoming(BLUE).await;
        game.started(prompt, 181).await;
        game.run_clock(0).await;
        assert_eq!(game.balance(BLUE, "time_secs").await, 180);
        assert_eq!(game.table_of(RED).await.cards, []);
        assert_eq!(game.intel(RED).await, [""; 0]);
    }

    /// Red is told, but there's nothing to bring the card back with.
    #[tokio::test]
    async fn a_card_marked_complete_without_proof_stays_gone() {
        let game = start(&[curse("scrying", 30, serde_json::from_str(SCRYING).unwrap())], SEED_TIME).await;
        let scrying = game.grant(RED, "scrying").await;
        game.play(RED, play(scrying, Some(BLUE))).await.unwrap();
        let done = Action::Approve {
            instance_id: game.incoming(BLUE).await,
            checkpoint: None,
            checkpoint_option: None,
            completion_option: None,
        };
        game.act("gm", BLUE, done).await.unwrap();
        assert_eq!(game.intel(RED).await, ["Blue did scrying in time."]);
        assert_eq!(game.table_of(RED).await.cards, []);
    }

    #[tokio::test]
    async fn late_or_rejected_proof_lets_the_deadline_run_out() {
        let game = start(
            &[power("radar", "hunted", json!({
                "targeting": {"target": "all_hunters", "deadline_secs": 120},
                "verify": {"capture": "photo", "reviewer": "ai_with_gm_fallback", "allow_appeal": true},
                "on_expire": [{"type": "add_time_secs", "delta": -60, "reason": "Ignored Radar"}]}))],
            SEED_TIME,
        )
        .await;
        let radar = game.grant(BLUE, "radar").await;
        game.play(BLUE, play(radar, None)).await.unwrap();
        let (red, green) = (game.incoming(RED).await, game.incoming(GREEN).await);
        game.started(red, 121).await;
        game.started(green, 121).await;
        // A new attempt after the end is refused.
        let mut conn = game.pool.acquire().await.unwrap();
        assert!(require_in_time(&mut conn, red, unix_now()).await.is_err());
        assert!(require_in_time(&mut conn, red, unix_now() - 5).await.is_ok());
        drop(conn);
        // Red's proof came after the end; Green's was in time.
        let late = game.sent(RED, red, 0).await;
        let in_time = game.sent(GREEN, green, 60).await;

        game.run_clock(0).await;
        assert_eq!(game.balance(RED, "time_secs").await, 240);
        assert_eq!(game.status_of(late).await, "cancelled");
        assert_eq!(game.fate(red).await, ("spent".into(), Some("expired".into())));
        assert_eq!(game.active().await, [("deadline".into(), Some(GREEN))]);

        // Turned down by the AI, Green has a while to appeal.
        let rejected = game.settle(in_time, "ai", Settle::Reject { option: None, reason: "Blurry".into() }).await;
        assert!(rejected.effects, "the scheduler is woken");
        game.run_clock(0).await;
        assert_eq!(game.active().await, [("deadline".into(), Some(GREEN))]);
        crate::server::submissions::record_appeal(&game.pool, "green", 1, GREEN, in_time, unix_now())
            .await
            .unwrap();
        // The appeal holds it as long as the Gamemaster takes.
        game.run_clock(APPEAL_SECS + 60).await;
        assert_eq!(game.active().await, [("deadline".into(), Some(GREEN))]);

        // Upheld, Green's deadline runs out as late as it is.
        game.settle(in_time, "gm", Settle::Reject { option: None, reason: "Still blurry".into() }).await;
        game.run_clock(0).await;
        assert_eq!(game.balance(GREEN, "time_secs").await, 240);
        assert_eq!(game.status_of(in_time).await, "rejected");
        assert!(game.active().await.is_empty());
    }

    #[tokio::test]
    async fn a_pause_doesnt_use_up_the_time_to_appeal() {
        let game = start(
            &[curse("scrying", 30, json!({"targeting": {"target": "hunted", "deadline_secs": 180},
                "verify": {"capture": "photo", "reviewer": "ai_with_gm_fallback", "allow_appeal": true}}))],
            SEED_TIME,
        )
        .await;
        let scrying = game.grant(RED, "scrying").await;
        game.play(RED, play(scrying, Some(BLUE))).await.unwrap();
        let prompt = game.incoming(BLUE).await;
        game.started(prompt, 181).await;
        // Turned down now; the game pauses a minute later, for an hour.
        let sent = game.sent(BLUE, prompt, 60).await;
        let now = unix_now();
        game.settle(sent, "ai", Settle::Reject { option: None, reason: "Blurry".into() }).await;
        let (paused, resumed) = (now + 60, now + 3660);
        game.run_sql(&format!(
            "DELETE FROM box_holds;
             INSERT INTO box_holds (game_id, team_id, started_at, ended_at, start_reason, end_reason)
             VALUES (1, 2, {start}, NULL, 'game_start', NULL);",
            start = now - 300,
        ))
        .await;
        let mut tx = game.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        pause(&mut tx, paused).await;
        resume(&mut tx, resumed).await;
        // It still has the minute it had left.
        let left = APPEAL_SECS - 60;
        assert!(expire_due(&mut tx, &mut StdRng::seed_from_u64(1), 1, resumed + left - 1).await.unwrap().teams.is_empty());
        assert!(!expire_due(&mut tx, &mut StdRng::seed_from_u64(1), 1, resumed + left).await.unwrap().teams.is_empty());
        tx.commit().await.unwrap();
    }

    #[tokio::test]
    async fn an_appeal_after_its_window_is_refused_before_the_sweep_runs() {
        let game = start(
            &[curse("scrying", 30, json!({"targeting": {"target": "hunted", "deadline_secs": 180},
                "verify": {"capture": "photo", "reviewer": "ai_with_gm_fallback", "allow_appeal": true}}))],
            SEED_TIME,
        )
        .await;
        let scrying = game.grant(RED, "scrying").await;
        game.play(RED, play(scrying, Some(BLUE))).await.unwrap();
        let prompt = game.incoming(BLUE).await;
        game.started(prompt, 181).await;
        let in_time = game.sent(BLUE, prompt, 60).await;
        game.settle(in_time, "ai", Settle::Reject { option: None, reason: "Blurry".into() }).await;
        let now = unix_now();
        let appeal = |at| crate::server::submissions::record_appeal(&game.pool, "blue", 1, BLUE, in_time, at);
        let late = appeal(now + APPEAL_SECS).await.unwrap_err();
        assert!(late.to_string().contains("too late"), "{late}");
        assert_eq!(game.status_of(in_time).await, "rejected");
        appeal(now + APPEAL_SECS - 1).await.unwrap();
    }

    #[tokio::test]
    async fn each_step_s_proof_goes_where_that_step_says() {
        let game = start(
            &[curse("tour", 30, json!({"targeting": {"target": "hunted", "deadline_secs": 600},
                "checkpoint_mode": "any_order",
                "checkpoints": [
                    {"id": "door", "label": "A red door", "verify": {"capture": "photo", "reviewer": "gm_only",
                        "share_evidence_with": "caster"}},
                    {"id": "bell", "label": "A bell", "verify": {"capture": "photo", "reviewer": "gm_only"}}]}))],
            SEED_TIME,
        )
        .await;
        let tour = game.grant(RED, "tour").await;
        game.play(RED, play(tour, Some(BLUE))).await.unwrap();
        let prompt = game.incoming(BLUE).await;
        game.started(prompt, 5).await;
        let mut proofs = Vec::new();
        for step in ["door", "bell"] {
            // The clock counts until there's nothing left to send.
            let seal = game.table_of(BLUE).await.cards.iter().find_map(|c| c.status.seal.clone()).unwrap();
            assert!(matches!(seal.countdown, Countdown::Running { .. }), "{seal:?} before the {step}");
            let id: i64 = sqlx::query_scalar(
                "INSERT INTO submissions(game_id, team_id, instance_id, checkpoint_id, capture, status, media_path,
                    mime_type, bytes) VALUES (1, ?, ?, ?, 'photo', 'needs_review', ?, 'image/jpeg', 10) RETURNING id",
            )
            .bind(BLUE)
            .bind(prompt)
            .bind(step)
            .bind(format!("{step}.jpg"))
            .fetch_one(&game.pool)
            .await
            .unwrap();
            proofs.push(id);
        }
        let seal = game.table_of(BLUE).await.cards.iter().find_map(|c| c.status.seal.clone()).unwrap();
        assert_eq!(seal.countdown, Countdown::AwaitingVerdict);
        // The door's proof is shared once the card is done, as its step says.
        assert!(game.settle(proofs[0], "gm", Settle::Approve { option: None }).await.intel.is_empty());
        assert_eq!(game.settle(proofs[1], "gm", Settle::Approve { option: None }).await.intel, [RED].into());
        assert_eq!(game.intel(RED).await, ["Blue did tour · A red door in time."]);
        let shared: Option<i64> = sqlx::query_scalar("SELECT submission_id FROM team_intel_reports WHERE team_id = ?")
            .bind(RED)
            .fetch_one(&game.pool)
            .await
            .unwrap();
        assert_eq!(shared, Some(proofs[0]));
    }

    #[tokio::test]
    async fn ending_a_prompt_takes_its_proof_out_of_the_review_queue() {
        let game = start(&[curse("scrying", 30, serde_json::from_str(SCRYING).unwrap())], SEED_TIME).await;
        let scrying = game.grant(RED, "scrying").await;
        game.play(RED, play(scrying, Some(BLUE))).await.unwrap();
        let prompt = game.incoming(BLUE).await;
        let proof = game.sent(BLUE, prompt, 0).await;
        let deadline = game.effect_id("deadline", BLUE).await;
        let mut tx = game.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        let changes = end(&mut tx, &mut StdRng::seed_from_u64(2), 1, unix_now(), &[deadline], Ending::Cancelled)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert!(changes.queue);
        assert_eq!(game.status_of(proof).await, "cancelled");
    }

    #[tokio::test]
    async fn a_clip_that_began_sending_in_time_holds_the_deadline() {
        let game = start(&[curse("scrying", 30, serde_json::from_str(SCRYING).unwrap())], SEED_TIME).await;
        let scrying = game.grant(RED, "scrying").await;
        game.play(RED, play(scrying, Some(BLUE))).await.unwrap();
        let prompt = game.incoming(BLUE).await;
        game.started(prompt, 181).await;
        let now = unix_now();
        // Begun after the end, it's refused; begun before, it counts.
        assert!(game.begins_sending(prompt, now).await.is_err());
        assert_eq!(next_due(&game.pool).await.unwrap(), Some(now - 1));
        game.begins_sending(prompt, now - 5).await.unwrap();
        assert_eq!(next_due(&game.pool).await.unwrap(), Some(now - 5 + UPLOAD_GRACE_SECS));
        game.run_clock(0).await;
        assert_eq!(game.active().await, [("deadline".into(), Some(BLUE))]);
        // An upload that never lands lets it run out in the end.
        game.run_clock(UPLOAD_GRACE_SECS).await;
        assert!(game.active().await.is_empty());
        assert_eq!(game.balance(BLUE, "time_secs").await, 180);
    }

    #[tokio::test]
    async fn a_deadline_waits_no_longer_than_the_clip_or_the_verdict() {
        let game = start(&[curse("scrying", 30, serde_json::from_str(SCRYING).unwrap())], SEED_TIME).await;
        let scrying = game.grant(RED, "scrying").await;
        game.play(RED, play(scrying, Some(BLUE))).await.unwrap();
        let prompt = game.incoming(BLUE).await;
        game.started(prompt, 181).await;
        let now = unix_now();
        // Sent twice, it waits until neither is on its way, whichever fails.
        let token = game.begins_sending(prompt, now - 5).await.unwrap();
        submissions::claim(&game.pool, "blue", &token, &photo_meta(), now - 5).await.unwrap();
        submissions::abandon(&game.pool, &token).await.unwrap();
        assert_eq!(next_due(&game.pool).await.unwrap(), Some(now - 5 + UPLOAD_GRACE_SECS));
        submissions::abandon(&game.pool, &token).await.unwrap();
        assert_eq!(next_due(&game.pool).await.unwrap(), Some(now - 1), "nothing is on its way");
        // Opening the camera again, or the hourly tidy-up, leaves it be.
        submissions::claim(&game.pool, "blue", &token, &photo_meta(), now - 5).await.unwrap();
        game.run_sql("UPDATE capture_tokens SET expires_at = unixepoch() - 1").await;
        let step = Step { game: 1, team: BLUE, instance: prompt, checkpoint: SINGLE_STEP_CHECKPOINT };
        submissions::issue_token(&game.pool, "blue", step, now - 4).await.unwrap();
        submissions::clear_tokens(&game.pool).await.unwrap();
        assert_eq!(next_due(&game.pool).await.unwrap(), Some(now - 5 + UPLOAD_GRACE_SECS));
        game.run_sql("UPDATE capture_tokens SET expires_at = unixepoch() + 900").await;
        submissions::abandon(&game.pool, &token).await.unwrap();
        // Nor is anything after a restart.
        submissions::claim(&game.pool, "blue", &token, &photo_meta(), now - 5).await.unwrap();
        submissions::abandon_all(&game.pool).await.unwrap();
        assert_eq!(next_due(&game.pool).await.unwrap(), Some(now - 1));

        // One that lands waits for the Gamemaster, and only for them: turned
        // down, the card is over the moment they say so.
        submissions::claim(&game.pool, "blue", &token, &photo_meta(), now - 4).await.unwrap();
        let proof = game.lands(&token, now - 4).await;
        game.run_clock(0).await;
        assert_eq!(game.active().await, [("deadline".into(), Some(BLUE))]);
        let rejected = game.settle(proof, "gm", Settle::Reject { option: None, reason: "Not it".into() }).await;
        assert!(rejected.effects, "the scheduler is woken");
        game.run_clock(0).await;
        assert!(game.active().await.is_empty());
        assert_eq!(game.balance(BLUE, "time_secs").await, 180);
    }

    #[tokio::test]
    async fn a_step_approved_late_lets_the_deadline_run_out() {
        let step = |id| json!({"id": id, "label": id, "verify": {"capture": "photo", "reviewer": "gm_only"}});
        let game = start(
            &[
                challenge("task", json!({"copies": 6, "checkpoint_mode": "sequential", "checkpoints": [step("red"), step("blue")]})),
                curse("not-it", 45, json!({
                    "targeting": {"target": "any_team", "deadline_secs": 180},
                    "play_inputs": [{"key": "card", "label": "Challenge", "type": "own_hand_card"}],
                    "effects": [{"type": "assign_challenge", "input": "card"}]})),
            ],
            SEED_TIME,
        )
        .await;
        let task = game.hand(RED).await.into_iter().find(|c| c.1 == "task").unwrap().0;
        let not_it = game.grant(RED, "not-it").await;
        let mut req = play(not_it, Some(BLUE));
        req.inputs.insert("card".into(), task.to_string());
        game.play(RED, req).await.unwrap();
        let passed: i64 = sqlx::query_scalar("SELECT card_instance_id FROM timed_effects WHERE status = 'active'")
            .fetch_one(&game.pool)
            .await
            .unwrap();
        game.started(passed, 181).await;
        // Two of the team send the first step, and one of them stalls.
        let step = Step { game: 1, team: BLUE, instance: passed, checkpoint: "red" };
        let now = unix_now();
        let token = submissions::issue_token(&game.pool, "blue", step, now - 5).await.unwrap().token;
        submissions::claim(&game.pool, "blue", &token, &photo_meta(), now - 5).await.unwrap();
        let first = game.sent(BLUE, passed, 5).await;
        game.run_sql("UPDATE submissions SET checkpoint_id = 'red'").await;
        assert_eq!(next_due(&game.pool).await.unwrap(), None, "it waits for the verdict");
        // The other step never came, so nothing is left to wait for, and the
        // scheduler has to hear so.
        assert!(game.settle(first, "gm", Settle::Approve { option: None }).await.effects);
        game.run_clock(0).await;
        assert!(game.active().await.is_empty());
        assert_eq!(game.table_of(BLUE).await.card(passed).unwrap().status.seal, None);
    }

    #[tokio::test]
    async fn an_appeal_or_another_try_ends_the_wait_for_an_appeal() {
        let game = start(
            &[curse("scrying", 30, json!({"targeting": {"target": "hunted", "deadline_secs": 180},
                "verify": {"capture": "photo", "reviewer": "ai_with_gm_fallback", "allow_appeal": true}}))],
            SEED_TIME,
        )
        .await;
        let scrying = game.grant(RED, "scrying").await;
        game.play(RED, play(scrying, Some(BLUE))).await.unwrap();
        let prompt = game.incoming(BLUE).await;
        game.started(prompt, 181).await;
        let now = unix_now();
        let blurry = || Settle::Reject { option: None, reason: "Blurry".into() };
        let first = game.sent(BLUE, prompt, 60).await;
        game.settle(first, "ai", blurry()).await;
        assert!(next_due(&game.pool).await.unwrap().unwrap() >= now + APPEAL_SECS);
        let status = game.table_of(BLUE).await.card(prompt).unwrap().status.clone();
        assert!(status.late(unix_now()), "no new proof counts");
        assert!(status.seal.unwrap().appeal_until.unwrap() >= now + APPEAL_SECS);
        // Sent again in time, only the new try can be appealed.
        let token = game.begins_sending(prompt, now - 5).await.unwrap();
        let second = game.lands(&token, now - 5).await;
        game.settle(second, "gm", blurry()).await;
        assert_eq!(next_due(&game.pool).await.unwrap(), Some(now - 1));

        // A Gamemaster upholding a rejection leaves nothing to appeal.
        game.run_sql(&format!("UPDATE submissions SET decided_by = 'ai', appeal_until = {} WHERE id = {second}", now + 90)).await;
        submissions::record_appeal(&game.pool, "blue", 1, BLUE, second, now).await.unwrap();
        game.settle(second, "gm", blurry()).await;
        assert_eq!(next_due(&game.pool).await.unwrap(), Some(now - 1));
    }

    #[tokio::test]
    async fn a_missed_not_it_leaves_a_challenge_that_can_still_be_done() {
        let game = start(
            &[
                challenge("task", json!({"copies": 6, "economy": {"reward_cash": 50},
                    "verify": {"capture": "photo", "reviewer": "gm_only"}})),
                curse("not-it", 45, json!({
                    "targeting": {"target": "any_team", "deadline_secs": 180},
                    "play_inputs": [{"key": "card", "label": "Challenge", "type": "own_hand_card"}],
                    "effects": [{"type": "assign_challenge", "input": "card"}],
                    "on_expire": [{"type": "add_time_secs", "delta": -600, "reason": "Missed Not It"}]})),
            ],
            SEED_TIME,
        )
        .await;
        let task = game.hand(RED).await.into_iter().find(|c| c.1 == "task").unwrap().0;
        let not_it = game.grant(RED, "not-it").await;
        let mut req = play(not_it, Some(BLUE));
        req.inputs.insert("card".into(), task.to_string());
        game.play(RED, req).await.unwrap();
        let passed: i64 = sqlx::query_scalar("SELECT card_instance_id FROM timed_effects WHERE status = 'active'")
            .fetch_one(&game.pool)
            .await
            .unwrap();
        // The proof went off in time, and the Gamemaster turned it down after.
        game.started(passed, 181).await;
        let now = unix_now();
        let token = game.begins_sending(passed, now - 5).await.unwrap();
        let proof = game.lands(&token, now - 5).await;
        game.run_clock(0).await;
        assert_eq!(game.active().await.len(), 1, "it waits for the verdict");
        game.settle(proof, "gm", Settle::Reject { option: None, reason: "Not it".into() }).await;
        game.run_clock(0).await;

        // It's an ordinary challenge at once: new proof counts, and it can go.
        assert!(game.active().await.is_empty());
        let table = game.table_of(BLUE).await;
        let status = &table.card(passed).unwrap().status;
        assert_eq!(status.seal, None);
        // The card takes 10 minutes, and Blue only had 5.
        let missed = status.missed.clone().unwrap();
        assert!(missed.lost.as_deref().is_some_and(|lost| lost.starts_with("5 min")), "{missed:?}");
        assert!(table.discard_price(passed).is_some());
        let now = unix_now();
        let cash = game.balance(BLUE, "cash").await;
        let token = game.begins_sending(passed, now).await.unwrap();
        let proof = game.lands(&token, now).await;
        game.settle(proof, "gm", Settle::Approve { option: None }).await;
        assert_eq!(game.fate(passed).await, ("discard".into(), Some("completed".into())));
        assert_eq!(game.balance(BLUE, "cash").await, cash + 50);
    }

    #[tokio::test]
    async fn finishing_a_challenge_passed_by_not_it_spares_the_penalty() {
        let game = start(
            &[
                challenge("task", json!({"copies": 6, "economy": {"reward_cash": 50}})),
                curse("not-it", 45, json!({
                    "targeting": {"target": "any_team", "deadline_secs": 180},
                    "play_inputs": [{"key": "card", "label": "Challenge", "type": "own_hand_card"}],
                    "effects": [{"type": "assign_challenge", "input": "card"}],
                    "on_expire": [{"type": "add_time_secs", "delta": -90, "reason": "Missed Not It"}]})),
            ],
            SEED_TIME,
        )
        .await;
        let task = game.hand(RED).await.into_iter().find(|c| c.1 == "task").unwrap().0;
        let not_it = game.grant(RED, "not-it").await;
        let mut req = play(not_it, Some(GREEN));
        req.inputs.insert("card".into(), task.to_string());
        game.play(RED, req).await.unwrap();
        let passed = game.effect_id("assign_challenge", GREEN).await;
        let passed: i64 = sqlx::query_scalar("SELECT card_instance_id FROM timed_effects WHERE id = ?")
            .bind(passed)
            .fetch_one(&game.pool)
            .await
            .unwrap();
        game.started(passed, 30).await;
        // The one copy stays out of the deck until the challenge is done.
        assert_eq!(game.fate(not_it).await, ("active".into(), Some("completed".into())));
        let left = game.table_of(RED).await.supply(kind("curse")).left.unwrap();

        game.approve(GREEN, passed, None).await.unwrap();
        assert!(game.active().await.is_empty());
        assert_eq!(game.fate(not_it).await.0, "discard");
        assert_eq!(game.table_of(RED).await.supply(kind("curse")).left.unwrap(), left + 1);
        game.run_clock(1000).await;
        assert_eq!(game.balance(GREEN, "time_secs").await, 300);
        assert_eq!(game.cash(GREEN).await, 250, "a challenge still pays its reward");
    }

    #[tokio::test]
    async fn a_challenge_passed_to_the_hunted_goes_to_no_one_else() {
        // The card says who it lands on, whatever team the request names.
        for chosen in [None, Some(GREEN)] {
            let game = start(
                &[
                    challenge("task", json!({"copies": 6})),
                    curse("not-it", 45, json!({
                        "targeting": {"target": "hunted", "deadline_secs": 180},
                        "play_inputs": [{"key": "card", "label": "Challenge", "type": "own_hand_card"}],
                        "effects": [{"type": "assign_challenge", "input": "card"}]})),
                ],
                SEED_TIME,
            )
            .await;
            let task = game.hand(RED).await.into_iter().find(|c| c.1 == "task").unwrap().0;
            let mut req = play(game.grant(RED, "not-it").await, chosen);
            req.inputs.insert("card".into(), task.to_string());
            game.play(RED, req).await.unwrap();
            assert_eq!(game.active().await, [("assign_challenge".into(), Some(BLUE))]);
        }
    }

    #[tokio::test]
    async fn a_swap_is_with_the_hunted_or_the_team_picked() {
        for (target, picked, with) in [("hunted", None, BLUE), ("hunted", Some(GREEN), BLUE), ("none", Some(GREEN), GREEN)] {
            let swap = power("swap", "any", json!({"targeting": {"target": target}, "effects": [{"type": "swap_hands"}]}));
            let game = start(&[challenge("task", json!({"copies": 6})), swap], SEED_TIME).await;
            let swap = game.grant(RED, "swap").await;
            game.play(RED, play(swap, picked)).await.unwrap();
            let got: Vec<i64> = sqlx::query_scalar(
                "SELECT DISTINCT team_id FROM game_card_instances WHERE acquired_via = 'incoming' ORDER BY team_id",
            )
            .fetch_all(&game.pool)
            .await
            .unwrap();
            assert_eq!(got, [RED, with], "{target}");
        }
    }

    #[tokio::test]
    async fn a_copy_stays_in_play_until_everything_it_started_has_ended() {
        for taken in [false, true] {
            let game = start(
                &[
                    challenge("task", json!({"copies": 6})),
                    curse("not-it", 45, json!({
                        "targeting": {"target": "any_team", "deadline_secs": 180},
                        "play_inputs": [{"key": "card", "label": "Challenge", "type": "own_hand_card"}],
                        "effects": [{"type": "assign_challenge", "input": "card"}, {"type": "lethargy", "duration_secs": 10}]})),
                ],
                SEED_TIME,
            )
            .await;
            let task = game.hand(RED).await.into_iter().find(|c| c.1 == "task").unwrap().0;
            let not_it = game.grant(RED, "not-it").await;
            let mut req = play(not_it, Some(GREEN));
            req.inputs.insert("card".into(), task.to_string());
            game.play(RED, req).await.unwrap();
            // Lethargy ends first, and takes the curse's own card with it.
            let theirs = game.incoming(GREEN).await;
            match taken {
                true => drop(game.act("gm", GREEN, Action::Remove { instance_id: theirs }).await.unwrap()),
                false => drop(game.run_clock(11).await),
            }
            assert_eq!(game.active().await, [("assign_challenge".into(), Some(GREEN))]);
            assert_eq!(game.fate(theirs).await, ("active".into(), Some(if taken { "removed" } else { "expired" }.into())));

            let assigned = game.effect_id("assign_challenge", GREEN).await;
            let passed: i64 = sqlx::query_scalar("SELECT card_instance_id FROM timed_effects WHERE id = ?")
                .bind(assigned)
                .fetch_one(&game.pool)
                .await
                .unwrap();
            game.approve(GREEN, passed, None).await.unwrap();
            assert_eq!(game.fate(theirs).await.0, "discard");
        }
    }
}

mod box_curses {
    //! What The Box reports about its curses, and keeping its list in step.
    use super::*;
    use crate::server::gps_tag::box_curses::{jobs_for, violation_tx, BoxCurse};

    const SEED_TIME: &str = "INSERT INTO team_ledger (game_id, team_id, currency, delta, reason, source_type)
        SELECT 1, id, 'time_secs', 300, 'Seed', 'admin' FROM teams;";

    fn fragile(id: &str, ends_on_violation: bool) -> Value {
        curse(id, 50, json!({"channel": "box_movement", "copies": 2,
            "targeting": {"target": "hunted"},
            "effects": [{"type": "box_fragile", "warmup_secs": 10, "duration_secs": 60,
                "max_accel_mg": 1200, "ends_on_violation": ends_on_violation}],
            "on_violation": [{"type": "add_time_secs", "delta": -30, "reason": "Dropped The Box"}]}))
    }

    impl Game {
        async fn caught(&self, curse: i64, at: i64) -> Option<Changes> {
            let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
            let caught = violation_tx(&mut tx, &mut StdRng::seed_from_u64(4), curse, at, unix_now())
                .await
                .unwrap();
            tx.commit().await.unwrap();
            caught.map(|(game, changes)| {
                assert_eq!(game, 1);
                changes
            })
        }

        async fn violations(&self, curse: i64) -> u32 {
            let json: String = sqlx::query_scalar("SELECT params_json FROM timed_effects WHERE id = ?")
                .bind(curse)
                .fetch_one(&self.pool)
                .await
                .unwrap();
            serde_json::from_str::<BoxCurse>(&json).unwrap().violations
        }
    }

    #[tokio::test]
    async fn each_violation_costs_the_team_and_can_end_the_curse() {
        let game = start(&[fragile("fragile", false), fragile("brittle", true)], CHANNELS).await;
        game.run_sql(SEED_TIME).await;
        let fragile = game.grant(RED, "fragile").await;
        game.play(RED, play(fragile, Some(BLUE))).await.unwrap();
        let curse = game.effect_id("box_fragile", BLUE).await;
        let now = unix_now();

        // A curse that doesn't end on a violation counts each one.
        for _ in 0..2 {
            let changes = game.caught(curse, now).await.unwrap();
            assert!(changes.effects && changes.teams.contains(&BLUE));
            assert!(changes.boxes.is_empty());
        }
        assert_eq!(game.violations(curse).await, 2);
        assert_eq!(game.balance(BLUE, "time_secs").await, 240);
        assert_eq!(game.active().await, [("box_fragile".into(), Some(BLUE))]);

        // One that does ends at the moment The Box saw it, and cools down.
        game.end_all().await;
        game.run_clock(181).await;
        let brittle = game.grant(GREEN, "brittle").await;
        game.play(GREEN, play(brittle, Some(BLUE))).await.unwrap();
        let curse = game.effect_id("box_fragile", BLUE).await;
        let at = unix_now();
        let changes = game.caught(curse, at).await.unwrap();
        assert!(matches!(changes.boxes.as_slice(), [BoxOp::Cancel(id)] if *id == curse));
        let (status, ended): (String, i64) =
            sqlx::query_as("SELECT status, ended_at FROM timed_effects WHERE id = ?")
                .bind(curse)
                .fetch_one(&game.pool)
                .await
                .unwrap();
        assert_eq!((status.as_str(), ended), ("violated", at));
        assert_eq!(game.active().await, [("channel_cooldown".into(), Some(BLUE))]);
        assert_eq!(game.balance(BLUE, "time_secs").await, 210);
        // A second report of the same break is ignored.
        assert!(game.caught(curse, at).await.is_none());
    }

    #[tokio::test]
    async fn violations_during_a_pause_or_after_the_curse_are_dropped() {
        let game = start(&[fragile("fragile", false)], SEED_TIME).await;
        let fragile = game.grant(RED, "fragile").await;
        game.play(RED, play(fragile, Some(BLUE))).await.unwrap();
        let curse = game.effect_id("box_fragile", BLUE).await;
        let now = unix_now();
        game.run_sql(&format!(
            "UPDATE timed_effects SET created_at = {old} WHERE id = {curse};
             DELETE FROM box_holds;
             INSERT INTO box_holds (game_id, team_id, started_at, ended_at, start_reason, end_reason)
             VALUES (1, 2, {old}, {paused}, 'game_start', 'paused'),
                    (1, 2, {resumed}, NULL, 'resume', NULL);",
            old = now - 300,
            paused = now - 200,
            resumed = now - 100,
        ))
        .await;
        // The Box was offline through the pause and kept enforcing.
        assert!(game.caught(curse, now - 150).await.is_none());
        assert!(game.caught(curse, now - 250).await.is_some());
        assert!(game.caught(curse, now - 50).await.is_some());
        assert_eq!(game.violations(curse).await, 2);

        // Reported late, a violation from before the curse ended still counts;
        // one from after doesn't.
        game.run_clock(71).await;
        let ended: i64 = sqlx::query_scalar("SELECT ended_at FROM timed_effects WHERE id = ?")
            .bind(curse)
            .fetch_one(&game.pool)
            .await
            .unwrap();
        assert!(game.caught(curse, ended - 1).await.is_some());
        assert!(game.caught(curse, ended + 1).await.is_none());
        assert_eq!(game.balance(BLUE, "time_secs").await, 210);
    }

    #[tokio::test]
    async fn the_box_loses_its_curses_while_paused_and_gets_them_back_on_resume() {
        let game = start(&[fragile("fragile", false)], "").await;
        let fragile = game.grant(RED, "fragile").await;
        game.play(RED, play(fragile, Some(BLUE))).await.unwrap();
        let curse = game.effect_id("box_fragile", BLUE).await;
        let now = unix_now();
        let mut conn = game.pool.acquire().await.unwrap();
        let running = jobs_for(&mut conn, None, now).await.unwrap();
        drop(conn);
        assert!(matches!(running.as_slice(), [job] if job.curse_id == curse && job.expires_at_unix == now + 70));

        let mut tx = game.pool.begin().await.unwrap();
        let paused = pause(&mut tx, now + 20).await;
        game_status(&mut tx, "paused").await;
        assert_eq!(paused.boxes, [BoxOp::Resync]);
        assert!(jobs_for(&mut tx, None, now + 20).await.unwrap().is_empty());
        game_status(&mut tx, "running").await;
        let resumed = resume(&mut tx, now + 500).await;
        assert_eq!(resumed.boxes, [BoxOp::Resync]);
        // Fifty seconds were left, warm-up included.
        let jobs = jobs_for(&mut tx, None, now + 500).await.unwrap();
        tx.commit().await.unwrap();
        assert!(matches!(jobs.as_slice(), [job] if job.curse_id == curse && job.expires_at_unix == now + 550
            && job.warmup_secs == 10 && job.duration_secs == 40));
    }

    #[tokio::test]
    async fn a_curse_that_ends_on_a_violation_charges_once_even_when_reported_late() {
        let game = start(&[fragile("brittle", true)], SEED_TIME).await;
        let brittle = game.grant(RED, "brittle").await;
        game.play(RED, play(brittle, Some(BLUE))).await.unwrap();
        let curse = game.effect_id("box_fragile", BLUE).await;
        // The Box was offline: the sweep ran the curse out before it reported.
        game.run_sql("UPDATE timed_effects SET created_at = created_at - 71").await;
        game.run_clock(71).await;
        let ended: i64 = sqlx::query_scalar("SELECT ended_at FROM timed_effects WHERE id = ?")
            .bind(curse)
            .fetch_one(&game.pool)
            .await
            .unwrap();
        assert!(game.caught(curse, ended - 5).await.is_some());
        assert!(game.caught(curse, ended - 3).await.is_none());
        assert_eq!(game.violations(curse).await, 1);
        assert_eq!(game.balance(BLUE, "time_secs").await, 270);
    }

    #[tokio::test]
    async fn a_violation_after_the_curse_s_end_is_dropped_before_the_sweep_runs() {
        let game = start(&[fragile("fragile", false)], SEED_TIME).await;
        let fragile = game.grant(RED, "fragile").await;
        game.play(RED, play(fragile, Some(BLUE))).await.unwrap();
        let curse = game.effect_id("box_fragile", BLUE).await;
        let now = unix_now();
        game.run_sql(&format!(
            "UPDATE timed_effects SET started_at = started_at - 71, created_at = created_at - 71 WHERE id = {curse}"
        ))
        .await;
        assert!(game.caught(curse, now).await.is_none());
        assert!(game.caught(curse, now - 5).await.is_some());
        assert_eq!(game.violations(curse).await, 1);
    }

    #[tokio::test]
    async fn a_pause_before_a_late_report_doesnt_use_up_the_cooldown() {
        let game = start(&[fragile("brittle", true)], CHANNELS).await;
        let brittle = game.grant(RED, "brittle").await;
        game.play(RED, play(brittle, Some(BLUE))).await.unwrap();
        let curse = game.effect_id("box_fragile", BLUE).await;
        let now = unix_now();
        game.run_sql(&format!(
            "UPDATE timed_effects SET created_at = {old} WHERE id = {curse};
             DELETE FROM box_holds;
             INSERT INTO box_holds (game_id, team_id, started_at, ended_at, start_reason, end_reason)
             VALUES (1, 2, {old}, {paused}, 'game_start', 'paused'),
                    (1, 2, {resumed}, NULL, 'resume', NULL);",
            old = now - 300,
            paused = now - 200,
            resumed = now - 100,
        ))
        .await;
        // Caught 50 s before the pause, reported now: 150 s of play since.
        assert!(game.caught(curse, now - 250).await.is_some());
        game.run_clock(0).await;
        let cooldown_ends: i64 = sqlx::query_scalar(
            "SELECT started_at + remaining_secs FROM timed_effects WHERE effect_type = 'channel_cooldown'
             AND status = 'active'",
        )
        .fetch_one(&game.pool)
        .await
        .unwrap();
        assert_eq!(cooldown_ends, now + 30);
    }

    #[tokio::test]
    async fn removing_a_box_curse_tells_the_box_and_cools_the_channel_down() {
        let game = start(&[fragile("fragile", false)], CHANNELS).await;
        let fragile = game.grant(RED, "fragile").await;
        game.play(RED, play(fragile, Some(BLUE))).await.unwrap();
        let curse = game.effect_id("box_fragile", BLUE).await;
        let on_blue = game.hand(BLUE).await.into_iter().find(|c| c.1 == "fragile").unwrap().0;
        let changes = game.act("gm", BLUE, Action::Remove { instance_id: on_blue }).await.unwrap();
        assert_eq!(changes.boxes, [BoxOp::Cancel(curse)]);
        assert_eq!(game.active().await, [("channel_cooldown".into(), Some(BLUE))]);
    }

    #[tokio::test]
    async fn the_gamemaster_calling_a_violation_runs_its_penalty_once() {
        let game = start(&[fragile("fragile", false)], CHANNELS).await;
        game.run_sql(SEED_TIME).await;
        let fragile = game.grant(RED, "fragile").await;
        game.play(RED, play(fragile, Some(BLUE))).await.unwrap();
        let curse = game.effect_id("box_fragile", BLUE).await;
        for _ in 0..2 {
            let mut tx = game.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
            end(&mut tx, &mut StdRng::seed_from_u64(2), 1, unix_now(), &[curse], Ending::Violated)
                .await
                .unwrap();
            tx.commit().await.unwrap();
        }
        assert_eq!(game.balance(BLUE, "time_secs").await, 270);
        assert_eq!(game.active().await, [("channel_cooldown".into(), Some(BLUE))]);
    }

    #[tokio::test]
    async fn a_curse_the_box_cant_check_costs_time_once_the_gamemaster_calls_it() {
        let stranded = json!({"channel": "box_movement", "targeting": {"target": "hunted"},
            "effects": [{"type": "stranded", "duration_secs": 300}],
            "on_violation": [{"type": "add_time_secs", "delta": -120}]});
        for (ending, left) in [(Ending::Violated, 180), (Ending::Expired, 300), (Ending::Cancelled, 300)] {
            let game = start(&[curse("stranded", 50, stranded.clone())], SEED_TIME).await;
            let card = game.grant(RED, "stranded").await;
            game.play(RED, play(card, Some(BLUE))).await.unwrap();
            let effect = game.effect_id("stranded", BLUE).await;
            let mut tx = game.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
            end(&mut tx, &mut StdRng::seed_from_u64(2), 1, unix_now(), &[effect], ending).await.unwrap();
            tx.commit().await.unwrap();
            assert_eq!(game.balance(BLUE, "time_secs").await, left, "{ending:?}");
        }
    }

    #[tokio::test]
    async fn crossing_a_road_costs_time_only_if_they_dont_go_back() {
        use crate::server::roads::judge;
        let stranded = json!({"channel": "box_movement", "targeting": {"target": "hunted"},
            "effects": [{"type": "stranded", "duration_secs": 300, "get_back_secs": 30}],
            "on_violation": [{"type": "add_time_secs", "delta": -120}]});
        let game = start(&[curse("stranded", 50, stranded)], SEED_TIME).await;
        // One street, running north.
        game.run_sql(
            "INSERT INTO saved_roads(lat, lon, radius_m, roads_json, saved_at)
             VALUES (-16.92, 145.78, 3000, '[[[-16.95, 145.78], [-16.89, 145.78]]]', 0);",
        )
        .await;
        let card = game.grant(RED, "stranded").await;
        game.play(RED, play(card, Some(BLUE))).await.unwrap();
        let on_blue = game.hand(BLUE).await.into_iter().find(|c| c.1 == "stranded").unwrap().0;
        let seal = || async { game.table_of(BLUE).await.card(on_blue).unwrap().status.seal.clone().unwrap().kind };

        let now = unix_now();
        let mut watches = std::collections::HashMap::new();
        let mut at = async |lon: f64, secs: i64, ribbon_out: bool| {
            let fix = Position { lat: -16.92, lon, accuracy_m: 8.0 };
            judge(&game.pool, &mut watches, Some((fix, now + secs)), ribbon_out, now + secs).await.unwrap()
        };
        let (home, across) = (145.7798, 145.7802);

        assert!(at(home, 1, false).await.tune.is_none());
        let crossed = at(across, 5, false).await;
        assert!(crossed.tune.is_some());
        assert!(crossed.changed[0].1.teams.contains(&BLUE));
        assert_eq!(seal().await, SealKind::GetBack);
        assert_eq!(at(home, 20, false).await.sound, Some("success"));
        assert_eq!(seal().await, SealKind::Hostile);

        // The Hunters have The Box by the ribbon, so where it goes is up to them.
        at(across, 25, false).await;
        assert!(at(across, 60, true).await.sound.is_none());
        assert_eq!(seal().await, SealKind::Hostile);
        assert_eq!(game.balance(BLUE, "time_secs").await, 300);

        // Home is wherever they are once the ribbon's back in.
        at(across, 65, false).await;
        assert!(at(home, 70, false).await.tune.is_some());
        assert!(at(home, 99, false).await.sound.is_none());
        let broken = at(home, 100, false).await;
        assert_eq!(broken.sound, Some("error"));
        assert_eq!(game.balance(BLUE, "time_secs").await, 180);
        assert!(game.active().await.iter().all(|(kind, _)| kind != "stranded"));
    }

    #[tokio::test]
    async fn a_backfire_keeps_out_of_a_full_channel() {
        let game = start(
            &[fragile("fragile", false), fragile("brittle", false)],
            "UPDATE game_card_types SET odds_json = json_set(odds_json, '$.steps', json('[{\"spend\":50,\"rarity\":20,\"backfire\":1},{\"spend\":300,\"rarity\":20,\"backfire\":1}]')) WHERE kind = 'curse';",
        )
        .await;
        game.sql(CHANNELS).await;
        let fragile = game.grant(RED, "fragile").await;
        game.play(RED, play(fragile, Some(BLUE))).await.unwrap();
        // Blue's Box Movement channel is full, so neither curse can backfire.
        let quote = game.buy(BLUE, 60).await;
        assert!(game.act("blue", BLUE, quote).await.unwrap().backfires.is_empty());
        assert_eq!(game.active().await, [("box_fragile".into(), Some(BLUE))]);
    }

    #[tokio::test]
    async fn a_backfire_s_violation_rewards_nobody() {
        let game = start(
            &[curse("fragile", 50, json!({"channel": "box_movement",
                "targeting": {"target": "hunted"},
                "effects": [{"type": "box_fragile", "duration_secs": 60, "max_accel_mg": 1200}],
                "on_violation": [{"type": "add_cash", "delta": 25, "to": "self"},
                                 {"type": "add_time_secs", "delta": -30}]}))],
            SEED_TIME,
        )
        .await;
        // As if it backfired: on Blue, with nobody casting it.
        let fragile = game.grant(RED, "fragile").await;
        game.play(RED, play(fragile, Some(BLUE))).await.unwrap();
        game.run_sql("UPDATE timed_effects SET source_team_id = NULL").await;
        let curse = game.effect_id("box_fragile", BLUE).await;
        let cash = game.cash(BLUE).await;
        assert!(game.caught(curse, unix_now()).await.is_some());
        assert_eq!(game.cash(BLUE).await, cash);
        assert_eq!(game.balance(BLUE, "time_secs").await, 270);
    }

    #[tokio::test]
    async fn a_stored_box_event_is_applied_once() {
        use crate::server::gps_tag::box_curses::apply_event_tx;

        let game = start(&[fragile("fragile", false)], SEED_TIME).await;
        let fragile = game.grant(RED, "fragile").await;
        game.play(RED, play(fragile, Some(BLUE))).await.unwrap();
        let curse = game.effect_id("box_fragile", BLUE).await;
        let now = unix_now();
        let json = serde_json::to_string(&box_proto::BoxEvent::CurseViolation {
            curse_id: curse,
            accel_mg: Some(2000),
            gyro_dps: None,
            speed_mps: None,
        })
        .unwrap();
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO box_events (box_id, event_id, occurred_at_unix, event_json) VALUES ('box', 'e1', ?, ?)
             RETURNING id",
        )
        .bind(now)
        .bind(&json)
        .fetch_one(&game.pool)
        .await
        .unwrap();
        for expected in [true, false] {
            let mut tx = game.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
            let caught = apply_event_tx(&mut tx, &mut StdRng::seed_from_u64(5), id, &json, now, now)
                .await
                .unwrap();
            tx.commit().await.unwrap();
            assert_eq!(caught.is_some(), expected);
        }
        assert_eq!(game.violations(curse).await, 1);
        assert_eq!(game.balance(BLUE, "time_secs").await, 270);
    }

    async fn game_status(tx: &mut Tx<'_>, status: &str) {
        sqlx::query("UPDATE game_sessions SET status = ?")
            .bind(status)
            .execute(&mut **tx)
            .await
            .unwrap();
    }

    impl Game {
        /// End every curse at once, as the Gamemaster could.
        async fn end_all(&self) {
            let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM timed_effects WHERE status = 'active' AND kind = 'curse'")
                .fetch_all(&self.pool)
                .await
                .unwrap();
            let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
            end(&mut tx, &mut StdRng::seed_from_u64(2), 1, unix_now(), &ids, Ending::Cancelled)
                .await
                .unwrap();
            tx.commit().await.unwrap();
        }
    }
}

#[tokio::test]
async fn a_clock_that_cannot_run_out_is_called_off_and_the_rest_still_run_out() {
    let late = |id: &str| {
        curse(id, 30, json!({"on_expire": [{"type": "add_time_secs", "delta": -90, "reason": "Late"}]}))
    };
    let game = start(
        &[late("broken"), late("sound")],
        "INSERT INTO team_ledger (game_id, team_id, currency, delta, reason, source_type)
         VALUES (1, 1, 'time_secs', 300, 'Seed', 'admin'), (1, 3, 'time_secs', 300, 'Seed', 'admin');",
    )
    .await;
    for (card, team) in [("broken", RED), ("sound", GREEN)] {
        let source = game.grant(BLUE, card).await;
        game.run_sql(&format!(
            "INSERT INTO timed_effects (game_id, kind, effect_type, label, target_team_id, source_team_id,
                source_instance_id, duration_secs, remaining_secs, started_at)
             VALUES (1, 'curse', 'deadline', '{card}', {team}, {BLUE}, {source}, 60, 60, {})",
            unix_now()
        ))
        .await;
    }
    // Nothing can read the first card any more, so its penalty can't run.
    game.sql("UPDATE game_cards SET definition_json = '{}' WHERE card_key = 'broken'").await;
    game.run_clock(61).await;

    let ended: Vec<(i64, String)> =
        sqlx::query_as("SELECT target_team_id, status FROM timed_effects ORDER BY id")
            .fetch_all(&game.pool)
            .await
            .unwrap();
    assert_eq!(ended, [(RED, "cancelled".to_string()), (GREEN, "expired".to_string())]);
    assert_eq!(game.balance(RED, "time_secs").await, 300, "called off, so no penalty");
    assert_eq!(game.balance(GREEN, "time_secs").await, 210);
}

#[tokio::test]
async fn a_team_left_with_nothing_to_pick_draws_its_lock_or_is_let_off() {
    let cards = |copies: u32| {
        [
            challenge("task", json!({"copies": copies})),
            power("swap", "any", json!({"targeting": {"target": "any_team"}, "effects": [{"type": "swap_hands"}]})),
        ]
    };
    const NO_DEAL: &str = "UPDATE game_card_types SET starting = 0 WHERE kind = 'challenge';";
    const OWES_A_PICK: &str = "INSERT INTO team_challenge_locks (game_id, team_id, reason, created_at) VALUES (1, 1, 'claim', 0)";

    // Blue has no challenges, so the swap empties Red's hand. With a copy
    // left in the deck, that becomes Red's mandatory challenge.
    let game = start(&cards(2), NO_DEAL).await;
    game.grant(RED, "task").await;
    game.sql(OWES_A_PICK).await;
    let swap = game.grant(BLUE, "swap").await;
    game.play(BLUE, play(swap, Some(RED))).await.unwrap();
    let drawn = game.hand(RED).await.into_iter().find(|c| c.1 == "task").unwrap().0;
    assert_eq!(game.lock(RED).await, Some(Lock::Picked(drawn)));

    // With the deck empty there's nothing to finish, so nothing to wait for.
    let game = start(&cards(1), NO_DEAL).await;
    game.grant(RED, "task").await;
    game.sql(OWES_A_PICK).await;
    let swap = game.grant(BLUE, "swap").await;
    game.play(BLUE, play(swap, Some(RED))).await.unwrap();
    assert_eq!(game.lock(RED).await, None);
}

#[tokio::test]
async fn chosen_location_curse_blocks_claim_shows_target_spot_and_clears_on_gps() {
    let voodoo = curse(
        "voodoo",
        85,
        json!({
            "title": "Voodoo Doll",
            "channel": "disruption",
            "can_backfire": false,
            "targeting": { "target": "hunter", "blocks_claim": true },
            "play_inputs": [{ "key": "spot", "label": "Target location", "type": "location" }],
            "verify": {
                "capture": "gps",
                "reviewer": "auto_gps",
                "gps_rule": { "input": "spot", "radius_m": 30.0 }
            }
        }),
    );
    let game = start(&[voodoo], CHANNELS).await;

    // Blue holds The Box; give Blue a Voodoo Doll curse to play on Hunter Red.
    let card_id = game.grant(BLUE, "voodoo").await;

    // Playing before any sectors are drawn is refused.
    let target = Position {
        lat: -16.9150,
        lon: 145.7750,
        accuracy_m: 0.0,
    };
    let mut no_sectors = play(card_id, Some(RED));
    no_sectors.inputs.insert("spot".into(), target.format_lat_lon());
    game.play_refused(BLUE, no_sectors, "draw at least one sector").await;

    // Draw a single game sector around Cairns CBD.
    game.run_sql(
        "INSERT INTO game_sectors (id, game_id, name, outline_json, layer)
         VALUES (1, 1, 'Harbour', '[[145.77,-16.92],[145.78,-16.92],[145.78,-16.91],[145.77,-16.91]]', 1)",
    )
    .await;

    // Choosing a spot outside the drawn sector is refused.
    let mut outside = play(card_id, Some(RED));
    outside.inputs.insert("spot".into(), "-16.950000,145.700000".into());
    game.play_refused(BLUE, outside, "inside the game's sectors").await;

    // Choosing a spot inside Harbour succeeds and delivers the curse to Red.
    let mut inside = play(card_id, Some(RED));
    inside.inputs.insert("spot".into(), target.format_lat_lon());
    let msg = game.played(BLUE, inside).await;
    assert!(msg.contains("can't claim The Box"), "got {msg:?}");
    let instructions: String = sqlx::query_scalar(
        "SELECT instructions FROM timed_effects WHERE game_id = 1 AND target_team_id = ? AND status = 'active'",
    )
    .bind(RED)
    .fetch_one(&game.pool)
    .await
    .unwrap();
    assert!(instructions.contains("Harbour"), "expected sector name in instructions, got {instructions:?}");

    // Red holds the open-ended curse and is blocked from claiming The Box.
    let red_table = game.table_of(RED).await;
    let curse_card = red_table.cards.iter().find(|c| c.face.card().title == "Voodoo Doll").unwrap();
    let incoming_id = curse_card.instance_id;
    assert_eq!(red_table.claim_blocked_by, Some(incoming_id));
    assert_eq!(
        curse_card.status.seal.as_ref().map(|s| s.countdown),
        Some(Countdown::UntilCleared),
        "claim-blocking curse without deadline stays open until cleared"
    );
    let vars_json: String = sqlx::query_scalar("SELECT vars_json FROM game_card_instances WHERE id = ?")
        .bind(incoming_id)
        .fetch_one(&game.pool)
        .await
        .unwrap();
    assert_eq!(vars_json, r#"{"spot":"-16.915000,145.775000"}"#);

    let now = unix_now();
    {
        let mut conn = game.pool.acquire().await.unwrap();
        let blocked = claim_block(&mut conn, 1, RED).await.unwrap();
        assert_eq!(blocked, Some((Some(incoming_id), "Voodoo Doll".to_string())));

        // Target spot indicator appears on Red (target), Blue (caster), and GM maps — never Green.
        let red_map = crate::server::map_indicators::for_player(&mut conn, 1, RED, None, now)
            .await
            .unwrap();
        let red_spot = red_map
            .indicators
            .iter()
            .find(|i| i.kind == crate::models::IndicatorKind::TargetSpot)
            .expect("target team should see TargetSpot");
        assert_eq!(red_spot.label, "Voodoo Doll");
        assert_eq!(red_spot.expires_at, None);

        let blue_map = crate::server::map_indicators::for_player(&mut conn, 1, BLUE, None, now)
            .await
            .unwrap();
        assert!(
            blue_map
                .indicators
                .iter()
                .any(|i| i.kind == crate::models::IndicatorKind::TargetSpot && i.label == "Red: Voodoo Doll"),
            "caster should see TargetSpot labelled with target team"
        );

        let gm_map = crate::server::map_indicators::for_admin(&mut conn, 1, None, now)
            .await
            .unwrap();
        assert!(
            gm_map
                .indicators
                .iter()
                .any(|i| i.kind == crate::models::IndicatorKind::TargetSpot && i.label == "Red: Voodoo Doll")
        );

        let green_map = crate::server::map_indicators::for_player(&mut conn, 1, GREEN, None, now)
            .await
            .unwrap();
        assert!(
            green_map
                .indicators
                .iter()
                .all(|i| i.kind != crate::models::IndicatorKind::TargetSpot),
            "unrelated hunter team must not see Red's TargetSpot"
        );
    }

    // Fulfilling the curse clears the claim block and removes the TargetSpot indicator.
    let sub: i64 = sqlx::query_scalar(
        "INSERT INTO submissions (game_id, team_id, player_id, instance_id, checkpoint_id, capture, lat, lon, accuracy_m, located_at, status, created_at)
         VALUES (1, ?, 1, ?, 'default', 'gps', ?, ?, 5.0, ?, 'pending', ?) RETURNING id",
    )
    .bind(RED)
    .bind(incoming_id)
    .bind(target.lat)
    .bind(target.lon)
    .bind(now)
    .bind(now)
    .fetch_one(&game.pool)
    .await
    .unwrap();
    let mut tx = game.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let settled = settle_tx(&mut tx, &mut StdRng::seed_from_u64(5), sub, "gps", Settle::Approve { option: None }, now)
        .await
        .unwrap()
        .unwrap();
    tx.commit().await.unwrap();
    assert!(settled.changes.effects);

    assert_eq!(game.table_of(RED).await.claim_blocked_by, None);
    let mut conn = game.pool.acquire().await.unwrap();
    assert_eq!(claim_block(&mut conn, 1, RED).await.unwrap(), None);
    let red_map_after = crate::server::map_indicators::for_player(&mut conn, 1, RED, None, now)
        .await
        .unwrap();
    assert!(
        red_map_after
            .indicators
            .iter()
            .all(|i| i.kind != crate::models::IndicatorKind::TargetSpot)
    );
}
