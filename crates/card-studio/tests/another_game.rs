//! The card game with a game that isn't GPS Tag. In Assassin each team has
//! another to catch. It has one side, holds nothing, and shares no card type or
//! effect with GPS Tag.
#![cfg(feature = "ssr")]
#![recursion_limit = "256"]
use std::{future::Future, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{to_bytes, Body},
    http::Request,
    Router as Server,
};
use card_studio::{
    card_game::{install, CardGame},
    card_table::{PlayRequest, TableState},
    card_type::CardKind,
    effect::EffectKind,
    gm::{hands_tab, AdminGamePacksPanel, AdminGameSettingsPanel, AdminReviewPanel},
    model::{CardTypeSettings, GameSettings},
    proving::{card_step, CARD},
    registry::{self, EntryDef},
    schema::{validate_pack, CardDef, CardEffectSpec, PackManifest, ValidationReport},
    server::{self as engine, asker::CardAsker, settings, snapshot, Action, CardRules, Cards, Found, Playing, Turn},
    storage,
};
use flow::{
    live::provide_live_events,
    model::{from_extra, to_extra, Game, LedgerCurrency, TimerStatus},
    server::{
        games::game_on,
        ledger::balance,
        log::{game_log, Log},
        rules::{nothing, After, Tx},
        unix_now,
        view::Viewer,
        EventBus, Flow, Result, Rules,
    },
    ui::{provide_screens, AdminGamePage, GmPage, GmScreens, LiveGame, Screens, Tab},
};
use leptos::{config::LeptosOptions, prelude::*};
use leptos_axum::{generate_route_list, LeptosRoutes};
use leptos_router::{
    components::{Route, Router, Routes},
    path, SsrMode,
};
use proof::{
    model::{GmRuling, Subject},
    server::{
        review,
        submissions::{self, Answer},
        Ask, Asker, Decision, Outcome, Proof, To, Worker,
    },
    spec::{CaptureMode, ReviewerMode, Spec},
};
use rand::{rngs::StdRng, SeedableRng};
use serde_json::{json, Map, Value};
use sqlx::{sqlite::SqlitePoolOptions, SqliteConnection, SqlitePool};
use tower::ServiceExt;
use ui_kit::ClientOnly;

const GAME: &str = r##"
name = "Assassin"

[[roles]]
id = "assassin"
name = "Assassin"
plural = "Assassins"

[[types]]
id = "mission"
name = "Mission"
plural = "Missions"
colour = "cyan"
get = "draw"
stock = "limited"
use = "prove"
target = "never"
can_pass = true
hand_limit = 2
starting = 1

[[types]]
id = "poison"
name = "Poison"
plural = "Poisons"
colour = "emerald"
get = "mystery"
stock = "limited"
use = "play"
target = "required"
hostile = true
hand_limit = 3
[types.odds]
rarity_sigma = 15.0
steps = [{ spend = 10, rarity = 30.0, backfire = 0.2 }]

[[types]]
id = "gadget"
name = "Gadget"
plural = "Gadgets"
colour = "amber"
get = "shop"
stock = "unlimited"
use = "play"
target = "optional"

[[effects]]
id = "jam"
label = "Jammer"
summary = "The target can't use gadgets."
does = { block_cards = "gadget" }

[[effects]]
id = "tip_off"
label = "Tip-off"
summary = "Says where your target was a while ago."
fits = "helpful"
fields = [{ key = "mins_ago", label = "Minutes ago", kind = "integer", min = 1, start = 5 }]
"##;

/// Words that only GPS Tag has.
const GPS_TAG: [&str; 8] = ["hunt", "the box", "curse", "challenge", "power-up", "power up", "immun", "signature"];

fn card(id: &str, kind: &str, more: Value) -> Value {
    let mut card = json!({ "id": id, "kind": kind, "template": "plain", "title": id, "body": "Do it." });
    card.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    card
}

/// A card of each type.
fn pack() -> [Value; 3] {
    [
        card("tail", "mission", json!({
            "copies": 3, "verify": { "capture": "text", "reviewer": "gm_only" },
            "economy": { "reward_cash": 20, "reward_time_secs": 1 },
        })),
        card("jammed", "poison", json!({
            "rarity": 40, "can_backfire": false, "targeting": { "target": "any_team" },
            "effects": [{ "type": "jam", "duration_secs": 60 }],
        })),
        card("wiretap", "gadget", json!({
            "economy": { "cost_cash": 15 }, "effects": [{ "type": "tip_off", "mins_ago": 10 }],
            "on_play": [{ "type": "grant_poison_card", "count": 1 }],
            "play_inputs": [{ "key": "spot", "label": "where to plant it", "type": "location" }],
        })),
    ]
}

fn check(cards: &[Value]) -> ValidationReport {
    let manifest: PackManifest = toml::from_str(
        "[pack]\nid = \"spies\"\nname = \"Spies\"\n[templates.plain]\nfront_image = \"f.svg\"\nback_image = \"b.svg\"\n",
    )
    .unwrap();
    let cards: Vec<CardDef> = cards.iter().map(|c| serde_json::from_value(c.clone()).unwrap()).collect();
    validate_pack(&manifest, &cards, &["f.svg", "b.svg"].map(String::from).into())
}

fn names_gps_tag(words: &str) -> bool {
    let words = words.to_lowercase();
    GPS_TAG.iter().any(|word| words.contains(word))
}

#[test]
fn another_game_has_cards_of_its_own() {
    install(CardGame::parse(GAME).unwrap());
    let good = check(&pack());
    assert_eq!((good.errors, good.warnings), (vec![], vec![]));

    let gadget = CardKind::find("gadget").unwrap();
    assert_eq!(EffectKind::blocking(gadget).map(|e| e.label.clone()).collect::<Vec<_>>(), ["Jammer"]);

    // It has nothing of GPS Tag's to read.
    for (kind, more, problem) in [
        ("curse", json!({}), "mission"),
        ("poison", json!({ "targeting": { "target": "hunted" } }), "any_team"),
        ("gadget", json!({ "effects": [{ "type": "lethargy", "duration_secs": 9 }] }), "jam, tip_off"),
        ("gadget", json!({ "on_play": [{ "type": "grant_curse_card" }] }), "grant_poison_card"),
    ] {
        let error = serde_json::from_value::<CardDef>(card("odd", kind, more)).unwrap_err().to_string();
        assert!(error.contains(problem), "{error}");
    }

    // Nor does Card Studio or the validator speak of any of it.
    let said = |e: &EntryDef| {
        let fields = e.fields.iter().map(|f| format!("{}: {}", f.label, f.help));
        std::iter::once(format!("{}: {}", e.label, e.summary)).chain(fields).collect::<Vec<_>>()
    };
    let entries = [registry::effects(), registry::actions(), registry::play_inputs()];
    let forms = entries.into_iter().flatten().flat_map(said);
    let bad = check(&[
        card("a", "mission", json!({ "effects": [{ "type": "jam", "duration_secs": 0 }], "targeting": { "target": "any_team" } })),
        card("b", "poison", json!({ "standing": true, "effects": [{ "type": "tip_off", "mins_ago": 0 }] })),
        card("c", "gadget", json!({ "rarity": 5, "used_by": "assassin", "targeting": { "target": "any_team", "deadline_secs": 0 } })),
    ]);
    assert!(bad.errors.len() > 3, "{:?}", bad.errors);
    let leaks: Vec<_> = forms.chain(bad.errors).chain(bad.warnings).filter(|words| names_gps_tag(words)).collect();
    assert!(leaks.is_empty(), "{leaks:#?}");
}

const RED: i64 = 1;
const BLUE: i64 = 2;
const GREEN: i64 = 3;

/// Missions pay for gadgets, and a gadget can say where the team you're after
/// was.
#[derive(Clone)]
struct Assassin {
    packs: String,
}

#[async_trait]
impl Rules for Assassin {
    async fn private(&self, conn: &mut SqliteConnection, game: &Game) -> Result<Map<String, Value>> {
        Ok(to_extra(&settings::of_game(conn, game).await?))
    }

    async fn started(&self, tx: &mut Tx, game: &Game) -> Result<After> {
        snapshot::snapshot_game_packs_tx(tx, game.id, &self.packs).await.map_err(ServerFnError::new)?;
        engine::deal_tx(self, tx, game.id, unix_now(), &mut StdRng::from_os_rng()).await?;
        Ok(nothing())
    }

    async fn expire(&self, tx: &mut Tx, game: i64, now: i64) -> Result<After> {
        let changes = engine::expire_due(self, tx, &mut StdRng::from_os_rng(), game, now).await?;
        let rules = self.clone();
        Ok(Box::new(move |flow| engine::publish_game(flow, &rules, game, &changes)))
    }

    async fn end_timer(&self, tx: &mut Tx, game: i64, timer: i64, status: TimerStatus, now: i64) -> Result<Option<After>> {
        let Some(changes) = engine::end_by_hand(self, tx, game, timer, status, now).await? else { return Ok(None) };
        let rules = self.clone();
        Ok(Some(Box::new(move |flow| engine::publish_game(flow, &rules, game, &changes))))
    }

    /// Who played a poison stays secret until it ends.
    async fn log(&self, conn: &mut SqliteConnection, game: &Game, viewer: Viewer, log: &mut Log) -> Result<()> {
        engine::log::show(conn, game.id, viewer, log).await
    }

    async fn games_due(&self, pool: &SqlitePool, now: i64) -> Result<Vec<i64>> {
        engine::games_due(pool, now).await
    }

    async fn next_due(&self, pool: &SqlitePool) -> Result<Option<i64>> {
        engine::next_due(pool).await
    }
}

/// The card engine runs the jammer by itself, so all that's left is the
/// tip-off.
#[async_trait]
impl CardRules for Assassin {
    fn lasts(&self, _effect: &CardEffectSpec, _card: &CardDef) -> Result<bool> {
        Ok(false)
    }

    async fn start(&self, turn: &mut Turn<'_, '_>, play: &mut Playing<'_>, effect: &CardEffectSpec) -> Result<()> {
        let before = turn.now - 60 * effect.whole("mins_ago").unwrap_or_default();
        let seen: Option<(String, String)> = sqlx::query_as(
            "SELECT t.team_name, s.place FROM sightings s JOIN teams t ON t.id = s.team_id
             WHERE s.team_id = (SELECT target_id FROM hunts WHERE team_id = ?) AND s.seen_at <= ?
             ORDER BY s.seen_at DESC LIMIT 1",
        )
        .bind(turn.team)
        .bind(before)
        .fetch_optional(&mut **turn.tx)
        .await?;
        let (team, place) = seen.ok_or_else(|| ServerFnError::new("Nobody has seen them"))?;
        let told = format!("{team} was at the {place}");
        turn.intel(Some(play.held.id), "tip_off", &play.card.title, &told, json!({ "place": place })).await?;
        play.messages.push(told);
        Ok(())
    }

    fn finding(&self, _kind: &str, payload: Value, _found: Option<&Found>) -> Value {
        payload
    }
}

/// A catch is proved without a card.
struct Catches;

#[async_trait]
impl Asker for Catches {
    async fn open(&self, conn: &mut SqliteConnection, ask: &Ask, _to: To) -> Result<Spec> {
        self.asked(conn, ask, unix_now()).await
    }

    async fn asked(&self, _conn: &mut SqliteConnection, _ask: &Ask, _sent_at: i64) -> Result<Spec> {
        Ok(Spec { capture: CaptureMode::Text, reviewer: ReviewerMode::GmOnly, ..Spec::default() })
    }

    async fn decided(&self, _tx: &mut Tx, _ask: &Ask, _decision: Decision) -> Result<Outcome> {
        Ok(Outcome { note: None, after: nothing() })
    }
}

/// Assassin under way with three teams, whose one player each is signed in as
/// `red`, `blue` and `green`.
async fn playing() -> (Cards, Proof) {
    install(CardGame::parse(GAME).unwrap());
    let folder = std::env::temp_dir().join(format!("assassin-{}", uuid::Uuid::new_v4()));
    let packs = folder.to_str().unwrap().to_string();
    storage::create_pack(&packs, "spies", "Spies", "", "").unwrap();
    let cards = pack().map(|mut card| {
        card["template"] = format!("{}_default", card["kind"].as_str().unwrap()).into();
        serde_json::from_value::<CardDef>(card).unwrap()
    });
    storage::save_pack_cards(&packs, "spies", &cards).unwrap();

    // One connection: each to `:memory:` would get a database of its own.
    let pool = SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
    for schema in [flow::server::SCHEMA, proof::server::SCHEMA, engine::SCHEMA] {
        sqlx::raw_sql(schema).execute(&pool).await.unwrap();
    }
    sqlx::raw_sql(
        "CREATE TABLE hunts (team_id INTEGER PRIMARY KEY, target_id INTEGER NOT NULL);
         CREATE TABLE sightings (team_id INTEGER NOT NULL, place TEXT NOT NULL, seen_at INTEGER NOT NULL);
         INSERT INTO game_sessions (id, game_name, spectator_code) VALUES (1, 'Office', 's');
         INSERT INTO teams (id, game_id, team_name) VALUES (1, 1, 'Red'), (2, 1, 'Blue'), (3, 1, 'Green');
         INSERT INTO players (id, game_id, team_id, player_name, phone_number, pin, number_confirmed, confirmation_code)
            VALUES (1, 1, 1, 'Alex', '1', 'x', 1, ''), (2, 1, 2, 'Kim', '2', 'x', 1, ''), (3, 1, 3, 'Sam', '3', 'x', 1, '');
         INSERT INTO auth_sessions (token, player_id) VALUES ('red', 1), ('blue', 2), ('green', 3);
         INSERT INTO hunts VALUES (1, 2), (2, 3), (3, 1);
         INSERT INTO sightings VALUES (2, 'library', unixepoch() - 900), (2, 'pool', unixepoch() - 60);
         INSERT INTO game_enabled_packs (game_id, pack_id) VALUES (1, 'spies');",
    )
    .execute(&pool)
    .await
    .unwrap();
    let mut conn = pool.acquire().await.unwrap();
    settings::store(&mut conn, 1, CardKind::all().map(CardTypeSettings::new)).await.unwrap();
    drop(conn);

    let rules = Assassin { packs };
    let flow = Flow::new(pool, EventBus::new(), Default::default(), rules.clone());
    flow.activate(Some(1)).await.unwrap();
    flow.start_game(1).await.unwrap();
    // A game keeps its own copy of its packs.
    std::fs::remove_dir_all(folder).unwrap();
    let asker = CardAsker::new(Arc::new(rules.clone()));
    let proof = Proof::new(flow.clone(), Default::default(), Worker::default()).asked_by(CARD, asker).asked_by("catch", Catches);
    proof.start().await.unwrap();
    (Cards::new(flow, rules.clone(), rules.packs), proof)
}

async fn table(cards: &Cards, team: i64) -> TableState {
    cards.table(1, team).await.unwrap().expect("the game has started")
}

/// The number of the team's one card of a type.
async fn held(cards: &Cards, team: i64, kind: &str) -> i64 {
    let table = table(cards, team).await;
    let of_kind: Vec<_> = table.cards.iter().filter(|c| c.face.card().kind.id == kind).collect();
    let [card] = of_kind[..] else { panic!("one {kind}: {of_kind:?}") };
    card.instance_id
}

async fn buy_wiretap(cards: &Cards, session: &str, team: i64) -> Result<engine::Changes> {
    let gadget = CardKind::find("gadget").unwrap();
    let offer = table(cards, team).await.supply(gadget).offers.remove(0);
    let game_card_id = offer.card_id.parse().unwrap();
    cards.execute(session, 1, team, Action::Buy { game_card_id }).await
}

async fn play(cards: &Cards, session: &str, team: i64, instance_id: i64, on: Option<i64>) -> Result<engine::Changes> {
    let inputs = [("spot".to_string(), "52.2, 0.12".to_string())].into();
    let request = PlayRequest { instance_id, target_team_id: on, inputs, ..Default::default() };
    cards.execute(session, 1, team, Action::Play(request, Found::default())).await
}

/// The team's cash and points.
async fn purse(cards: &Cards, team: i64) -> (i64, i64) {
    let mut conn = cards.flow.pool.acquire().await.unwrap();
    let cash = balance(&mut conn, 1, team, LedgerCurrency::Cash).await.unwrap();
    (cash, cards.flow.score(&mut conn, 1, team, unix_now()).await.unwrap())
}

async fn until<F: Future<Output = bool>>(what: &str, done: impl Fn() -> F) {
    let wait = async {
        while !done().await {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait).await.expect(what);
}

fn refused<T>(result: Result<T>) -> String {
    match result {
        Ok(_) => panic!("it should have been refused"),
        Err(e) => e.to_string(),
    }
}

#[tokio::test]
async fn another_game_deals_plays_and_pays_out() {
    let (cards, proof) = playing().await;
    // Each team was dealt a mission, and has nothing to buy a gadget with.
    for team in [RED, BLUE, GREEN] {
        held(&cards, team, "mission").await;
    }
    assert!(refused(buy_wiretap(&cards, "red", RED).await).contains("Not enough cash"));

    // Its proof goes to the Gamemaster, who pays it out. The other proof
    // waiting isn't for a card.
    let answer = Answer { text: Some("They get coffee at ten".into()), gps: None };
    let ask = Ask { game: 1, team: BLUE, subject: Subject { asked_by: "catch".into(), id: 1, step: "told".into() } };
    proof.announce(submissions::record_answer(&proof, "blue", &ask, answer.clone(), unix_now()).await.unwrap());
    let subject = card_step(held(&cards, RED, "mission").await, "default");
    let ask = Ask { game: 1, team: RED, subject };
    let sent = submissions::record_answer(&proof, "red", &ask, answer, unix_now()).await.unwrap();
    let id = sent.id;
    proof.announce(sent);
    let queue = || async { engine::queued(&*cards.rules, &proof, 1).await.unwrap() };
    until("the proof reaches the Gamemaster", || async { !queue().await.is_empty() }).await;
    assert_eq!(queue().await[0].card_title, "tail");
    let approved = review::settle(&proof, 1, id, GmRuling::Approve { option: None }, unix_now()).await.unwrap();
    proof.publish(approved);
    assert_eq!(purse(&cards, RED).await, (20, 1));
    assert!(table(&cards, RED).await.cards.is_empty());

    // The game's own effect tells the team something, and only that team.
    buy_wiretap(&cards, "red", RED).await.unwrap();
    assert_eq!(purse(&cards, RED).await, (5, 1));
    let wiretap = held(&cards, RED, "gadget").await;
    let played = play(&cards, "red", RED, wiretap, None).await.unwrap();
    assert_eq!(played.played.as_deref(), Some("Blue was at the library"));
    let learned = |team| {
        let cards = cards.clone();
        async move {
            let mut conn = cards.flow.pool.acquire().await.unwrap();
            engine::reports(&*cards.rules, &mut conn, 1, team, None, None).await.unwrap()
        }
    };
    let [report] = &learned(RED).await[..] else { panic!("one report") };
    assert_eq!((report.title.as_str(), &report.finding), ("wiretap", &json!({ "place": "library" })));
    assert!(learned(BLUE).await.is_empty());

    // It came with a poison, which stops Blue's gadgets until its clock runs out.
    let gift = "INSERT INTO team_ledger (game_id, team_id, currency, delta, reason, source_type)
                VALUES (1, 2, 'cash', 15, 'Gift', 'gm')";
    sqlx::query(gift).execute(&cards.flow.pool).await.unwrap();
    buy_wiretap(&cards, "blue", BLUE).await.unwrap();
    let theirs = held(&cards, BLUE, "gadget").await;
    let poison = held(&cards, RED, "poison").await;
    play(&cards, "red", RED, poison, Some(BLUE)).await.unwrap();
    assert!(refused(play(&cards, "blue", BLUE, theirs, None).await).contains("Jammer: your team can't use gadgets yet"));
    // Anyone watching sees that there's something on Blue, but not what or whose.
    let mut conn = cards.flow.pool.acquire().await.unwrap();
    let game = game_on(&mut *conn, 1).await.unwrap().unwrap();
    let seen = game_log(&*cards.flow.rules, &mut conn, &game, Viewer::Spectator, 60, unix_now()).await.unwrap();
    let [poison] = &seen.active_effects[..] else { panic!("one poison: {:?}", seen.active_effects) };
    assert_eq!((poison.label.as_str(), poison.source_team_id), ("Active Poison", None));
    drop(conn);
    held(&cards, BLUE, "poison").await;
    sqlx::query("UPDATE timed_effects SET started_at = started_at - 60").execute(&cards.flow.pool).await.unwrap();
    cards.flow.start();
    until("the poison wears off", || async { table(&cards, BLUE).await.cards.len() == 2 }).await;
    // A play the game refuses costs nothing: nobody has seen Green yet.
    assert!(refused(play(&cards, "blue", BLUE, theirs, None).await).contains("Nobody has seen them"));
    sqlx::query("INSERT INTO sightings VALUES (3, 'cafe', unixepoch() - 900)").execute(&cards.flow.pool).await.unwrap();
    let played = play(&cards, "blue", BLUE, theirs, None).await.unwrap();
    assert_eq!(played.played.as_deref(), Some("Green was at the cafe"));
    // The one poison went back in its pile, so there was one to give.
    held(&cards, BLUE, "poison").await;
}

struct AssassinScreens;

impl Screens for AssassinScreens {
    fn new_game(&self) -> AnyView {
        ().into_any()
    }

    fn gamemaster(&self, _game: Signal<Option<i64>>) -> Arc<dyn GmScreens> {
        Arc::new(AssassinGm)
    }
}

/// The cards' part of the Gamemaster's page for one game.
struct AssassinGm;

impl GmScreens for AssassinGm {
    fn play_tabs(&self) -> Vec<Tab<GmPage>> {
        vec![hands_tab()]
    }

    fn above_scores(&self, game: LiveGame, waiting: RwSignal<usize>) -> Option<AnyView> {
        Some(view! { <AdminReviewPanel game=game waiting=waiting /> }.into_any())
    }

    fn before_teams(&self, page: GmPage) -> Option<AnyView> {
        let read = move || page.private.with(from_extra::<Option<GameSettings>>);
        let first = untrack(read)?;
        let settings = Memo::new(move |_| read().unwrap_or_else(|| first.clone()));
        let panels = view! {
            <AdminGameSettingsPanel game_id=page.id setup=page.setup settings=settings />
            <ClientOnly>
                <AdminGamePacksPanel game_id=page.id setup=page.setup refreshable=Signal::stored(!page.setup) />
            </ClientOnly>
        };
        Some(panels.into_any())
    }
}

#[component]
fn Site() -> impl IntoView {
    provide_live_events(card_studio::events::stale);
    provide_screens(AssassinScreens);
    view! {
        <Router>
            <Routes fallback=|| "Not found">
                <Route path=path!("/admin/game/:id") view=AdminGamePage ssr=SsrMode::Async />
            </Routes>
        </Router>
    }
}

#[tokio::test]
async fn another_games_cards_are_on_the_gamemasters_page() {
    let (cards, _) = playing().await;
    let mut tx = cards.flow.pool.begin().await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO game_sessions (id, game_name, spectator_code) VALUES (2, 'Library', 't');
         INSERT INTO auth_sessions (token, is_admin) VALUES ('gm', 1);",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    engine::new_game_tx(&mut tx, 2, &cards.packs_dir).await.unwrap();
    tx.commit().await.unwrap();

    let options = LeptosOptions::builder().output_name("assassin").build();
    let given = cards.clone();
    let provide = move || {
        provide_context(given.flow.clone());
        provide_context(given.clone());
    };
    let site = Server::new()
        .leptos_routes_with_context(&options, generate_route_list(Site), provide, Site)
        .with_state(options);
    for (address, says) in [
        ("/admin/game/1?tab=live", ["Office", "Cards"]),
        ("/admin/game/2?tab=setup", ["Starting missions", "Poison Shop"]),
    ] {
        let request = Request::get(address).header("cookie", "admin_session=gm").body(Body::empty()).unwrap();
        let page = site.clone().oneshot(request).await.unwrap().into_body();
        let page = String::from_utf8(to_bytes(page, usize::MAX).await.unwrap().into()).unwrap();
        for words in says {
            assert!(page.contains(words), "{address} should say {words:?}:\n{page}");
        }
        let leaks: Vec<_> = page.split('<').filter(|text| names_gps_tag(text)).collect();
        assert!(leaks.is_empty(), "{leaks:#?}");
    }
}
