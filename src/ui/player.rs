pub mod auth;
pub mod hud;
pub mod lobby;

use std::sync::Arc;

use card_studio::{
    card_table::InstanceId,
    hand::{player_table, HandScreen, PlayerHand, Rival, TeamIntel},
    model::Report,
    role::Role,
};
use leptos::prelude::*;
use leptos_router::{
    components::A,
    hooks::{use_navigate, use_query_map},
    NavigateOptions,
};

use crate::{
    api::{
        auth::{ChangeNumber, ConfirmPlayerPhone, CreatePlayer, PlayerLogin, PlayerLogout},
        games::get_session_state,
    },
    models::{BoxScore, Game, GameStatus, Player, SessionState},
    ui::{
        events::{use_live_events, FlowFeed},
        game_log::GameLogUI,
        hand::GpsTagHand,
        live_game::{same_game_page, LiveGames, Viewer},
        player::{
            auth::{LoggedOutUI, PhoneConfirmUI},
            hud::GameHud,
            lobby::GameSetupUI,
        },
        scoreboard::ScoreboardUI,
        GameStatusBadge, PlayerHeader,
    },
};
use ui_kit::{error_note, Side, SideDrawer};

/// Main player home page state machine (`/`).
#[component]
pub fn HomePage() -> impl IntoView {
    let login = ServerAction::<PlayerLogin>::new();
    let signup = ServerAction::<CreatePlayer>::new();
    let logout = ServerAction::<PlayerLogout>::new();
    let confirm_phone = ServerAction::<ConfirmPlayerPhone>::new();
    let change_num = ServerAction::<ChangeNumber>::new();
    let live = use_live_events();
    let games = LiveGames::for_page();

    // Re-open SSE with updated player_session cookie after auth transitions.
    live.watch_auth(login.value(), |success| *success);
    live.watch_auth(logout.value(), |_| true);
    live.watch_auth(signup.value(), |_| true);

    let state = Resource::new(
        move || {
            (
                login.version().get(),
                signup.version().get(),
                logout.version().get(),
                confirm_phone.version().get(),
                change_num.version().get(),
                live.version(FlowFeed::Session),
            )
        },
        |_| get_session_state(),
    );

    view! {
        <div class="page-narrow">
            <Transition fallback=|| {
                view! { <p class="loading-text">"Loading…"</p> }
            }>
                {
                    // Register the resource read inside the transition during SSR.
                    let state = Memo::new_with_compare(
                        move |_| state.get(),
                        |previous, current| match (previous, current) {
                            (
                                Some(Some(Ok(SessionState::GameRunning {
                                    game: a,
                                    player: left,
                                }))),
                                Some(Some(Ok(SessionState::GameRunning {
                                    game: b,
                                    player: right,
                                }))),
                            ) => left != right || !same_game_page(a, b),
                            _ => previous != current,
                        },
                    );


                    move || {
                        state
                            .get()
                            .map(|res| match res {
                                Ok(SessionState::NoActiveGame) => {
                                    view! { <NoActiveGameUI /> }.into_any()
                                }
                                Ok(SessionState::LoggedOut { game }) => {
                                    view! { <LoggedOutUI game=game login=login signup=signup /> }
                                        .into_any()
                                }
                                Ok(SessionState::PhoneConfirm { game, player }) => {
                                    view! {
                                        <PhoneConfirmUI
                                            game=game
                                            player=player
                                            confirm_phone=confirm_phone
                                            change_num=change_num
                                            logout=logout
                                        />
                                    }
                                        .into_any()
                                }
                                Ok(SessionState::GameSetup { game, player }) => {
                                    view! {
                                        <GameSetupUI
                                            game=game
                                            player=player
                                            logout=logout
                                        />
                                    }
                                        .into_any()
                                }
                                Ok(SessionState::GameRunning { game, player }) => {
                                    view! {
                                        <GameRunningUI
                                            games=games
                                            game=game
                                            player=player
                                            logout=logout
                                        />
                                    }
                                        .into_any()
                                }
                                Ok(SessionState::GameCompleted { game, player }) => {
                                    view! {
                                        <GameCompletedUI games=games game=game player=player logout=logout />
                                    }
                                        .into_any()
                                }
                                Err(e) => error_note(&e),
                            })
                    }
                }
            </Transition>
        </div>
    }
}

#[component]
fn NoActiveGameUI() -> impl IntoView {
    view! {
        <div class="pt-12">
            <section class="card space-y-5">
                <div class="space-y-1">
                    <p class="eyebrow">"GPS Tag"</p>
                    <h1 class="page-title">"No active game"</h1>
                    <p class="section-subtitle">
                        "There isn't an active game right now. This page will update automatically once the Gamemaster opens a session."
                    </p>
                </div>

                <div class="card-footer justify-end">
                    <A href="/admin" attr:class="btn-ghost">
                        "Gamemaster →"
                    </A>
                </div>
            </section>
        </div>
    }
}

/// The running game is one card table: the HUD on top, the team's hand below,
/// and the scoreboard and log in side drawers.
#[component]
fn GameRunningUI(
    games: LiveGames,
    game: Game,
    player: Player,
    logout: ServerAction<PlayerLogout>,
) -> impl IntoView {
    let live = games.get(game.id, Viewer::Player);
    flow::ui::provide_team_bubbles(game.id);
    let is_paused = game.status == GameStatus::Paused;
    let my_team_id = player.team_id;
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
            <GameHud locked=locked hunted=hunted game=game player=player live=live logout=logout table=table reveal=reveal map_focus=map_focus />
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

#[component]
fn GameCompletedUI(
    games: LiveGames,
    game: Game,
    player: Option<Player>,
    logout: ServerAction<PlayerLogout>,
) -> impl IntoView {
    let live = games.get(game.id, Viewer::Player);
    if player.as_ref().is_some_and(|p| p.number_confirmed) {
        flow::ui::provide_team_bubbles(game.id);
    }
    let my_team_id = player.as_ref().and_then(|p| p.team_id);

    view! {
        <div class="space-y-6">
            {match player {
                Some(player) => {
                    view! { <PlayerHeader game=game player=player logout=logout /> }.into_any()
                }
                None => view! {
                    <header class="page-header">
                        <div class="min-w-0">
                            <p class="eyebrow">"GPS Tag"</p>
                            <h1 class="truncate page-title">{game.game_name}</h1>
                        </div>
                        <GameStatusBadge status=game.status />
                    </header>
                }
                    .into_any(),
            }}

            <ScoreboardUI game=live my_team_id=my_team_id />
            <GameLogUI game=live />
        </div>
    }
}
