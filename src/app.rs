use leptos::prelude::*;
use leptos_meta::{provide_meta_context, MetaTags, Stylesheet, Title};
use leptos_router::{
    components::{Route, Router, Routes},
    StaticSegment,
};

use serde::{Deserialize, Serialize};

#[cfg(feature = "ssr")]
pub async fn db() -> Result<sqlx::SqlitePool, ServerFnError> {
    use crate::state::AppState;
    use_context::<AppState>()
        .map(|state| state.pool)
        .ok_or_else(|| ServerFnError::new("AppState missing from context"))
}

pub fn shell(options: LeptosOptions) -> impl IntoView {
    view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8"/>
                <meta name="viewport" content="width=device-width, initial-scale=1"/>
                <AutoReload options=options.clone() />
                <HydrationScripts options/>
                <MetaTags/>
            </head>
            <body class="bg-slate-950 text-cyan-200">
                <App/>
            </body>
        </html>
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::Type))]
#[cfg_attr(feature = "ssr", sqlx(rename_all = "lowercase"))]
pub enum TeamAllocRule {
    User,
    Admin,
    Auto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::Type))]
#[cfg_attr(feature = "ssr", sqlx(rename_all = "lowercase"))]
pub enum GameStatus {
    Setup,
    Running,
    Paused,
    Completed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::FromRow))]
pub struct GameSession {
    pub id: i64,
    pub game_name: String,
    pub status: GameStatus,
    pub team_alloc_rule: TeamAllocRule,
    pub team_size_rule: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::FromRow))]
pub struct Player {
    pub id: i64,
    pub game_id: i64,
    pub player_name: String,
    pub phone_number: String,
    pub number_confirmed: bool,
    pub team_id: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::FromRow))]
pub struct Team {
    pub id: i64,
    pub game_id: i64,
    pub team_name: String,
}

// #[server]
// pub async fn create_player(
//     game_id: i64,
//     player_name: String,
//     phone_contact: String,
//     pin: String,
// ) -> Result<Player, ServerFnError> {
//     Ok(())
// }

// /// Activates a player returns true if success
// #[server]
// pub async fn confirm_player_phone(code: String) -> Result<bool, ServerFnError> {
//     Ok(())
// }

// // Get Player
// #[server]
// pub async fn get_player(player_id: i64) -> Result<Player, ServerFnError> {
//     Ok(Player {})
// }

// /// Change Number on activation failure
// #[server]
// pub async fn change_number(phone_contact: String) -> Result<(), ServerFnError> {
//     Ok(())
// }

// /// Create a team from a list of players
// #[server]
// pub async fn create_team(team_name: String, players: Vec<i64>) -> Result<Team, ServerFnError> {
//     Ok(())
// }

// /// Get Team
// #[server]
// pub async fn get_team(team_id: i64) -> Result<Team, ServerFnError> {
//     Ok(Team {
//         id: 0,
//         game_id: 0,
//         team_name: "".to_string(),
//     })
// }

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum SessionState {
    NoActiveGame,                    // No active Game log in to admin page to create one.
    LoggedOut { game: GameSession }, // Login or create a new player
    PhoneConfirm { game: GameSession, player: Player }, // Player Created but not confirmed
    Lobby,
}

#[component]
pub fn App() -> impl IntoView {
    // Provides context that manages stylesheets, titles, meta tags, etc.
    provide_meta_context();

    view! {
        // injects a stylesheet into the document <head>
        // id=leptos means cargo-leptos will hot-reload this stylesheet
        <Stylesheet id="leptos" href="/pkg/gps-tag-server.css"/>

        // sets the document title
        <Title text="GPS Tag"/>

        // content for this welcome page
        <Router>
            <main>
                <Routes fallback=|| "Page not found.".into_view()>
                    <Route path=StaticSegment("") view=HomePage/>
                </Routes>
            </main>
        </Router>
    }
}

/// Renders the home page of your application.
#[component]
fn HomePage() -> impl IntoView {
    // Creates a reactive value to update the button
    let count = RwSignal::new(0);
    let on_click = move |_| *count.write() += 1;

    view! {
        <h1>"Welcome to gps tag!"</h1>
        <button class="rounded-full bg-blue-600 px-6 py-2.5 text-sm font-semibold text-white shadow-sm transition-all duration-150 hover:bg-blue-500 active:scale-95" on:click=on_click>"Click Me: " {count}</button>
    }
}

#[component]
fn AdminPage() -> impl IntoView {
    view! {}
}

#[component]
fn GameCreationUI() -> impl IntoView {
    view! {}
}

#[component]
fn PlayerCreationUI() -> impl IntoView {
    view! {}
}

#[component]
fn TeamCreationUI() -> impl IntoView {
    view! {}
}

/// Login Component
#[component]
fn LoginUI() -> impl IntoView {
    view! {}
}

#[component]
fn TeamSelectionUI() -> impl IntoView {
    view! {}
}

#[component]
fn AdminTeamAllocationUI() -> impl IntoView {
    view! {}
}
