//! Assassin's rules, and the server made of the parts that ask for them.
use std::sync::Arc;

use async_trait::async_trait;
use axum::{extract::FromRef, Extension, Router};
use card_studio::{
    card_game::{self, CardGame},
    proving::CARD,
    schema::{CardDef, CardEffectSpec},
    server::{self as engine, asker::CardAsker, settings, snapshot, CardRules, Cards, Playing, Turn},
    storage::{self, ensure_starter_pack, StarterPack},
};
use flow::{
    events::FlowEvent,
    model::{to_extra, Game, LedgerCurrency, TimerStatus},
    server::{
        ledger::{self, Entry},
        log::Log,
        rules::{nothing, After, Tx},
        team_photos, unix_now,
        view::Viewer,
        Config, EventBus, Flow, Result, Rules,
    },
};
use leptos::prelude::*;
use leptos_axum::{file_and_error_handler_with_context, generate_route_list, LeptosRoutes};
use proof::{
    server::{media, Ask, Asker, Decision, Outcome, Proof, To, Verdict, Worker},
    spec::{ReviewerMode, Spec},
};
use rand::{rngs::StdRng, SeedableRng};
use serde_json::{Map, Value};
use sqlx::{
    sqlite::{SqliteConnectOptions, SqliteJournalMode},
    SqliteConnection, SqlitePool,
};

use crate::{
    api::{HuntEvent, CATCH, PHOTO},
    app::{shell, App},
};

/// Assassin's rules, and what they reach outside the database.
#[derive(Clone)]
struct Assassin {
    packs: String,
    uploads: String,
    /// Judges the proof teams send.
    worker: Worker,
}

#[async_trait]
impl Rules for Assassin {
    async fn private(&self, conn: &mut SqliteConnection, game: &Game) -> Result<Map<String, Value>> {
        Ok(to_extra(&settings::of_game(conn, game).await?))
    }

    /// Each team is after another, in a ring, so every team has one after it.
    async fn started(&self, tx: &mut Tx, game: &Game) -> Result<After> {
        let teams: Vec<i64> = sqlx::query_scalar("SELECT id FROM teams WHERE game_id = ? ORDER BY random()")
            .bind(game.id)
            .fetch_all(&mut **tx)
            .await?;
        if teams.len() < 2 {
            return Err(ServerFnError::new("Assassin needs at least two teams"));
        }
        for (team, target) in teams.iter().zip(teams.iter().cycle().skip(1)) {
            sqlx::query("INSERT INTO hunts (team_id, target_id) VALUES (?, ?)")
                .bind(team)
                .bind(target)
                .execute(&mut **tx)
                .await?;
        }
        self.check_teams(tx, game.id).await?;
        snapshot::snapshot_game_packs_tx(tx, game.id, &self.packs).await.map_err(ServerFnError::new)?;
        engine::deal_tx(self, tx, game.id, unix_now(), &mut StdRng::from_os_rng()).await?;
        Ok(nothing())
    }

    async fn paused(&self, tx: &mut Tx, game: i64, now: i64) -> Result<After> {
        sqlx::query("UPDATE game_sessions SET paused_at = ? WHERE id = ?").bind(now).bind(game).execute(&mut **tx).await?;
        Ok(nothing())
    }

    async fn resumed(&self, tx: &mut Tx, game: i64, now: i64) -> Result<After> {
        let paused: i64 = sqlx::query_scalar("SELECT paused_at FROM game_sessions WHERE id = ?")
            .bind(game)
            .fetch_one(&mut **tx)
            .await?;
        proof::server::resumed(tx, game, paused, now).await?;
        let worker = self.worker.clone();
        Ok(Box::new(move |_| worker.notify()))
    }

    async fn deleted(&self, game: i64) {
        media::remove_game_uploads(&self.uploads, game).await;
    }

    /// Nobody can catch an empty team.
    async fn check_teams(&self, tx: &mut Tx, game: i64) -> Result<()> {
        let empty: Option<String> = sqlx::query_scalar(
            "SELECT t.team_name FROM teams t JOIN game_sessions g ON g.id = t.game_id
             WHERE g.id = ? AND g.status IN ('running', 'paused')
               AND EXISTS (SELECT 1 FROM hunts WHERE target_id = t.id AND caught_at IS NULL)
               AND NOT EXISTS (SELECT 1 FROM players WHERE team_id = t.id AND number_confirmed)
             LIMIT 1",
        )
        .bind(game)
        .fetch_optional(&mut **tx)
        .await?;
        match empty {
            Some(team) => Err(ServerFnError::new(format!("{team} needs a verified player, as another team is after it"))),
            None => Ok(()),
        }
    }

    async fn team_added(&self, tx: &mut Tx, _game: &Game, team: i64) -> Result<()> {
        next_target(tx, team).await.map(|_| ())
    }

    /// Nothing here can text a code, so a player's number counts as verified.
    async fn send_code(&self, tx: &mut Tx, player: i64) -> Result<After> {
        sqlx::query("UPDATE players SET number_confirmed = 1 WHERE id = ?").bind(player).execute(&mut **tx).await?;
        Ok(nothing())
    }

    async fn log(&self, conn: &mut SqliteConnection, game: &Game, viewer: Viewer, log: &mut Log) -> Result<()> {
        engine::log::show(conn, game.id, viewer, log).await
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

    async fn games_due(&self, pool: &SqlitePool, now: i64) -> Result<Vec<i64>> {
        engine::games_due(pool, now).await
    }

    async fn next_due(&self, pool: &SqlitePool) -> Result<Option<i64>> {
        engine::next_due(pool).await
    }
}

/// Give `team` another to go after, and say its name. It's drawn at random from
/// the teams nobody is after, or from all of them if there are none. The one it
/// just caught only comes up again if there's no other.
async fn next_target(tx: &mut Tx, team: i64) -> Result<String> {
    let target: Option<(i64, String)> = sqlx::query_as(
        "SELECT t.id, t.team_name FROM teams t
         WHERE t.game_id = (SELECT game_id FROM teams WHERE id = ?1) AND t.id <> ?1
           AND EXISTS (SELECT 1 FROM players WHERE team_id = t.id AND number_confirmed)
         ORDER BY t.id IS (SELECT target_id FROM hunts WHERE team_id = ?1 ORDER BY id DESC LIMIT 1),
           EXISTS (SELECT 1 FROM hunts WHERE target_id = t.id AND caught_at IS NULL),
           random()
         LIMIT 1",
    )
    .bind(team)
    .fetch_optional(&mut **tx)
    .await?;
    let (target, name) = target.ok_or_else(|| ServerFnError::new("There's no other team to go after"))?;
    sqlx::query("INSERT INTO hunts (team_id, target_id) VALUES (?, ?)")
        .bind(team)
        .bind(target)
        .execute(&mut **tx)
        .await?;
    Ok(name)
}

/// The card engine does everything but *Rear-view Mirror*.
#[async_trait]
impl CardRules for Assassin {
    fn lasts(&self, _effect: &CardEffectSpec, _card: &CardDef) -> Result<bool> {
        Ok(false)
    }

    async fn start(&self, turn: &mut Turn<'_, '_>, play: &mut Playing<'_>, effect: &CardEffectSpec) -> Result<()> {
        let after: Vec<String> = sqlx::query_scalar(
            "SELECT t.team_name FROM hunts h JOIN teams t ON t.id = h.team_id
             WHERE h.target_id = ? AND h.caught_at IS NULL ORDER BY t.team_name",
        )
        .bind(turn.team)
        .fetch_all(&mut **turn.tx)
        .await?;
        let told = match after.is_empty() {
            true => "Nobody is after you".into(),
            false => format!("After you: {}", after.join(", ")),
        };
        turn.intel(Some(play.held.id), &effect.kind.id, &play.card.title, &told, Value::Null).await?;
        play.messages.push(told);
        Ok(())
    }
}

/// Asks for a photo of the team another one is after. A subject's number is the
/// hunt's.
struct Catches;

/// Tell `ask`'s team and the Gamemaster that its hunt changed.
fn hunt_changed(ask: &Ask) -> After {
    let (game, team) = (ask.game, ask.team);
    Box::new(move |flow| flow.events.emit_team_and_admins(game, team, HuntEvent::HuntChanged { game_id: game }))
}

#[async_trait]
impl Asker for Catches {
    async fn open(&self, conn: &mut SqliteConnection, ask: &Ask, _to: To) -> Result<Spec> {
        let on: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM hunts WHERE id = ? AND team_id = ? AND caught_at IS NULL)")
                .bind(ask.subject.id)
                .bind(ask.team)
                .fetch_one(&mut *conn)
                .await?;
        match on && ask.subject.step == PHOTO {
            true => self.asked(conn, ask, unix_now()).await,
            false => Err(ServerFnError::new("Your team is after someone else now")),
        }
    }

    async fn asked(&self, conn: &mut SqliteConnection, ask: &Ask, _sent_at: i64) -> Result<Spec> {
        let target: String =
            sqlx::query_scalar("SELECT t.team_name FROM hunts h JOIN teams t ON t.id = h.target_id WHERE h.id = ?")
                .bind(ask.subject.id)
                .fetch_one(conn)
                .await?;
        Ok(Spec {
            noun: "catch".into(),
            reviewer: ReviewerMode::GmOnly,
            gm_notes: Some(format!("Is this {target}?")),
            task: format!("Take a photo of {target}"),
            allow_appeal: false,
            ..Spec::default()
        })
    }

    async fn waiting(&self, _tx: &mut Tx, ask: &Ask) -> Result<After> {
        Ok(hunt_changed(ask))
    }

    async fn decided(&self, tx: &mut Tx, ask: &Ask, decision: Decision) -> Result<Outcome> {
        let changed = hunt_changed(ask);
        if decision.verdict == Verdict::Rejected {
            return Ok(Outcome { note: None, after: changed });
        }
        let caught: String = sqlx::query_scalar(
            "UPDATE hunts SET caught_at = ? WHERE id = ?
             RETURNING (SELECT team_name FROM teams WHERE id = target_id)",
        )
        .bind(decision.now)
        .bind(ask.subject.id)
        .fetch_one(&mut **tx)
        .await?;
        let point = Entry {
            game: ask.game,
            team: ask.team,
            currency: LedgerCurrency::Score,
            delta: 1,
            reason: &format!("Caught {caught}"),
            source: CATCH,
            source_id: Some(ask.subject.id),
            now: decision.now,
        };
        ledger::record(tx, point).await?;
        let next = next_target(tx, ask.team).await?;
        let game_id = ask.game;
        let after: After = Box::new(move |flow| {
            changed(flow);
            flow.events.emit_game(game_id, FlowEvent::ScoresChanged { game_id });
        });
        Ok(Outcome { note: Some(format!("Next, catch {next}")), after })
    }
}

/// Everything the web server needs.
#[derive(Clone, FromRef)]
pub struct AppState {
    pub options: LeptosOptions,
    pub flow: Flow,
    pub proof: Proof,
    pub cards: Cards,
}

impl AppState {
    /// Open the game in `folder`, which keeps its database, packs and photos,
    /// and start its clocks.
    pub async fn open(folder: &str, config: Config, options: LeptosOptions) -> Result<Self> {
        card_game::install(CardGame::parse(include_str!("../card-game.toml")).expect("card-game.toml"));
        let rules = Assassin {
            packs: format!("{folder}/packs"),
            uploads: format!("{folder}/uploads"),
            worker: Worker::default(),
        };
        let starter = StarterPack {
            manifest: include_str!("../pack/pack.toml").into(),
            cards: include_str!("../pack/cards.toml").into(),
        };
        ensure_starter_pack(&rules.packs, &starter);

        let database = SqliteConnectOptions::new()
            .filename(format!("{folder}/game.db"))
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal);
        let pool = SqlitePool::connect_with(database).await?;
        for part in [flow::server::tables(), proof::server::tables(), engine::tables()] {
            part.run(&pool).await?;
        }
        sqlx::migrate!().run(&pool).await?;

        let flow = Flow::new(pool, EventBus::new(), config, rules.clone());
        // Without a key for the Decision Model, the Gamemaster judges everything.
        let config = proof::server::Config { uploads_dir: rules.uploads.clone(), ..Default::default() };
        let proof = Proof::new(flow.clone(), config, rules.worker.clone())
            .asked_by(CATCH, Catches)
            .asked_by(CARD, CardAsker::new(Arc::new(rules.clone())));
        let packs = rules.packs.clone();
        let cards = Cards::new(flow.clone(), rules, packs);
        proof.start().await?;
        flow.start();
        Ok(Self { options, flow, proof, cards })
    }

    pub fn routes(self) -> Router {
        let Self { options, flow, proof, cards } = self.clone();
        let provide_parts = move || {
            provide_context(flow.clone());
            provide_context(proof.clone());
            provide_context(cards.clone());
        };
        Router::<Self>::new()
            .merge(flow::server::events::routes())
            .merge(flow::server::invites::routes())
            .merge(team_photos::routes())
            .merge(media::routes())
            .merge(snapshot::routes())
            .merge(storage::routes())
            .leptos_routes_with_context(&self, generate_route_list(App), provide_parts.clone(), move || {
                shell(options.clone())
            })
            .fallback(file_and_error_handler_with_context::<Self, _>(provide_parts, shell))
            .layer(Extension(self.cards.studio()))
            .with_state(self)
    }
}
