//! A player's page, from signing up to the final scores.
mod auth;
mod hud;
mod lobby;

use leptos::prelude::*;
use leptos_router::components::A;
use ui_kit::error_note;

use self::{
    auth::{LoggedOutUI, PhoneConfirmUI},
    lobby::GameSetupUI,
};
use super::{
    provide_team_photos, same_game_page,
    screens::{screens, words},
    GameLogUI, GameStatusBadge, LiveGame, LiveGames, PlayerHeader, ScoreboardUI, Viewer,
};
use crate::{
    api::{
        auth::{ChangeNumber, ConfirmPlayerPhone, CreatePlayer, PlayerLogin, PlayerLogout},
        games::{get_session_state, EnterInvite},
    },
    live::{use_live_events, FlowFeed},
    model::{Game, Player, SessionState},
};

pub use auth::LoginUI;
pub use hud::{AccountMenu, GameHud, HudParts};

/// A game that's running or paused, on the phone of one of its players.
#[derive(Clone)]
pub struct Playing {
    pub game: Game,
    pub player: Player,
    pub live: LiveGame,
    pub logout: ServerAction<PlayerLogout>,
}

/// The player's page (`/`), whatever they and the game are up to.
#[component]
pub fn HomePage() -> impl IntoView {
    let login = ServerAction::<PlayerLogin>::new();
    let invite = ServerAction::<EnterInvite>::new();
    let signup = ServerAction::<CreatePlayer>::new();
    let logout = ServerAction::<PlayerLogout>::new();
    let confirm_phone = ServerAction::<ConfirmPlayerPhone>::new();
    let change_num = ServerAction::<ChangeNumber>::new();
    let live = use_live_events();
    let games = LiveGames::for_page();
    let screens = StoredValue::new(screens());

    // Re-open SSE with updated player_session cookie after auth transitions.
    live.watch_auth(login.value(), |success| *success);
    live.watch_auth(logout.value(), |_| true);
    live.watch_auth(signup.value(), |_| true);

    let state = Resource::new(
        move || {
            (
                login.version().get(),
                invite.version().get(),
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
                                Ok(SessionState::LoggedOut { game, open, wrong_invite }) => {
                                    view! {
                                        <LoggedOutUI
                                            game=game
                                            open=open
                                            wrong_invite=wrong_invite
                                            login=login
                                            invite=invite
                                            signup=signup
                                        />
                                    }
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
                                    provide_team_photos(game.id);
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
                                    provide_team_photos(game.id);
                                    let live = games.get(game.id, Viewer::Player);
                                    screens.with_value(|s| s.playing(Playing { game, player, live, logout }))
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
                    <p class="eyebrow">{words().game}</p>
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

/// A running game with nothing of its own to show: the scores and the log.
#[component]
pub(super) fn PlainGame(play: Playing) -> impl IntoView {
    let Playing { game, player, live, logout } = play;
    let my_team_id = player.team_id;
    view! {
        <div class="space-y-6">
            <PlayerHeader game=game player=player logout=logout />
            <ScoreboardUI game=live my_team_id=my_team_id />
            <GameLogUI game=live />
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
        provide_team_photos(game.id);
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
                            <p class="eyebrow">{words().game}</p>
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
