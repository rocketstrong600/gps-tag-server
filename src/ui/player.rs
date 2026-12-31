mod hud;

use std::sync::Arc;

use card_studio::{
    card_table::InstanceId,
    hand::{player_table, HandScreen, PlayerHand, Rival, TeamIntel},
    model::Report,
    role::Role,
};
use flow::ui::{GameLogUI, Playing, ScoreboardUI};
use leptos::prelude::*;
use leptos_router::{
    hooks::{use_navigate, use_query_map},
    NavigateOptions,
};
use ui_kit::{Side, SideDrawer};

use self::hud::BoxHud;
use crate::{
    models::{BoxScore, GameStatus},
    ui::hand::GpsTagHand,
};

/// The running game is one card table: the HUD on top, the team's hand below,
/// and the scoreboard and log in side drawers.
#[component]
pub fn CardTable(play: Playing) -> impl IntoView {
    let (game, live, my_team_id) = (play.game.clone(), play.live, play.player.team_id);
    let is_paused = game.status == GameStatus::Paused;
    let table = my_team_id.map(|team| player_table(game.id, team));
    let reveal = RwSignal::new(None::<InstanceId>);
    let revealed = RwSignal::new(None::<Report>);
    let choose = RwSignal::new(false);
    let map_focus = RwSignal::new(None::<String>);
    // A link to the hand opens that card (`/?hand=<card>`) or the choice of
    // mandatory challenge (`/?hand`) once, then leaves the address clean so a
    // reload doesn't reopen it.
    let query = use_query_map();
    let navigate = use_navigate();
    Effect::new(move |_| {
        let Some(link) = query.with(|q| q.get("hand")) else {
            return;
        };
        match link.parse() {
            Ok(card) => reveal.set(Some(card)),
            Err(_) => choose.set(true),
        }
        navigate(
            "/",
            NavigateOptions {
                replace: true,
                ..Default::default()
            },
        );
    });

    let locked = Signal::derive(move || {
        table.is_some_and(|t| {
            t.view
                .with(|v| v.as_ref().is_some_and(|s| s.claim_lock.is_some() || s.claim_blocked_by.is_some()))
        })
    });
    let balance = Signal::derive(move || {
        live.scores.with(|scores| {
            scores
                .as_ref()?
                .as_ref()
                .ok()?
                .teams
                .iter()
                .find(|t| Some(t.team_id) == my_team_id)?
                .cash
        })
    });
    let hunted = Signal::derive(move || {
        live.scores.with(|scores| {
            scores
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .is_some_and(|s| {
                    s.teams
                        .iter()
                        .any(|t| Some(t.team_id) == my_team_id && BoxScore::of(t).is_hunted)
                })
        })
    });
    let rivals = Memo::new(move |_| {
        live.scores.with(|scores| {
            let Some(Ok(scores)) = scores else {
                return Vec::new();
            };
            scores
                .teams
                .iter()
                .filter(|t| Some(t.team_id) != my_team_id)
                .map(|t| Rival {
                    id: t.team_id,
                    name: t.team_name.clone(),
                    role: Role::of_team(BoxScore::of(t).is_hunted),
                })
                .collect::<Vec<_>>()
        })
    });
    let screen: Arc<dyn HandScreen> = Arc::new(GpsTagHand { game_id: game.id });
    let hand = my_team_id.zip(table).map(|(team_id, table)| {
        view! {
            <PlayerHand game_id=game.id team_id=team_id table=table paused=is_paused balance=balance holder=hunted
                rivals=rivals now=live.now reveal=reveal choose=choose revealed=revealed map_focus=map_focus screen=screen.clone() />
        }
    });
    let game_id = game.id;
    let intel = move || my_team_id.map(|team_id| view! { <TeamIntel game_id=game_id team_id=team_id now=live.now revealed=revealed /> });

    view! {
        <div class="game-screen">
            <BoxHud play=play locked=locked hunted=hunted table=table reveal=reveal map_focus=map_focus />
            {hand}
            <SideDrawer side=Side::Left label="Scoreboard">
                <ScoreboardUI game=live my_team_id=my_team_id />
            </SideDrawer>
            <SideDrawer side=Side::Right label="Log">
                {intel}
                <GameLogUI game=live active_effects=false />
            </SideDrawer>
        </div>
    }
}
