#[cfg(feature = "ssr")]
use crate::cookies;
use leptos::prelude::*;
use leptos_meta::{provide_meta_context, MetaTags, Stylesheet, Title};
use leptos_router::{
    components::{Route, Router, Routes, A},
    hooks::{use_navigate, use_params_map},
    path, SsrMode, StaticSegment,
};
use serde::{Deserialize, Serialize};

#[cfg(feature = "ssr")]
pub fn db() -> Result<sqlx::SqlitePool, ServerFnError> {
    use crate::state::AppState;
    use_context::<AppState>()
        .map(|state| state.pool)
        .ok_or_else(|| ServerFnError::new("AppState missing from context"))
}

#[cfg(feature = "ssr")]
pub fn srv_cfg() -> Result<crate::server_config::ServerConfig, ServerFnError> {
    use crate::state::AppState;
    use_context::<AppState>()
        .map(|state| state.server_config)
        .ok_or_else(|| ServerFnError::new("ServerConfig missing from context"))
}

pub fn shell(options: LeptosOptions) -> impl IntoView {
    view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8" />
                <meta name="viewport" content="width=device-width, initial-scale=1" />
                <AutoReload options=options.clone() />
                <HydrationScripts options />
                <MetaTags />
            </head>
            <body class="bg-slate-950 text-cyan-200">
                <App />
            </body>
        </html>
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::Type))]
#[cfg_attr(feature = "ssr", sqlx(rename_all = "lowercase"))]
#[serde(rename_all = "lowercase")]
pub enum TeamAllocRule {
    User,
    Admin,
    Auto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::Type))]
#[cfg_attr(feature = "ssr", sqlx(rename_all = "lowercase"))]
#[serde(rename_all = "lowercase")]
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
    pub is_active: bool,
    pub status: GameStatus,
    pub team_alloc_rule: TeamAllocRule,
    pub max_teams_rule: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::FromRow))]
pub struct Player {
    pub id: i64,
    pub game_id: i64,
    pub team_id: Option<i64>,
    pub player_name: String,
    pub phone_number: String,
    pub number_confirmed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(sqlx::FromRow))]
pub struct Team {
    pub id: i64,
    pub game_id: i64,
    pub team_name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum SessionState {
    NoActiveGame, // No active Game log in to admin page to create one.
    LoggedOut {
        game: GameSession,
    }, // Login or create a new player
    PhoneConfirm {
        game: GameSession,
        player: Player,
    }, // Player Created but not confirmed
    GameSetup {
        game: GameSession,
        player: Player,
    }, // Player Logged in but Game is in configuration stage
    GameRunning {
        game: GameSession,
        player: Player,
    }, // Player Logged in and game is running
    GameCompleted {
        game: GameSession,
        player: Option<Player>,
    }, // Game has completed show scores or extra info if logged in
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum AdminHomeState {
    Unauthorized,
    Authorized { games: Vec<GameSession> },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum AdminGameState {
    Unauthorized,
    NotFound,
    Authorized { game: GameSession },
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

// Get Player
#[server]
pub async fn get_player(player_id: i64) -> Result<Player, ServerFnError> {
    let pool = db()?;

    let player = sqlx::query_as::<_, Player>(
        "SELECT id, game_id, team_id, player_name, phone_number, number_confirmed
        FROM players
        WHERE id=?
        LIMIT 1",
    )
    .bind(player_id)
    .fetch_one(&pool)
    .await?;
    Ok(player)
}

#[server]
pub async fn get_active_player(active_game_id: i64) -> Result<Option<Player>, ServerFnError> {
    if let Some(token) = cookies::get_cookie(cookies::PLAYER_COOKIE).await? {
        let pool = db()?;
        let player = sqlx::query_as::<_, Player>(
            "SELECT p.id, p.game_id, p.team_id, p.player_name, p.phone_number, p.number_confirmed
            FROM auth_sessions s
            JOIN players p ON p.id = s.player_id
            WHERE s.token = ? AND p.game_id = ?
            LIMIT 1",
        )
        .bind(token)
        .bind(active_game_id)
        .fetch_optional(&pool)
        .await?;
        Ok(player)
    } else {
        Ok(None)
    }
}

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

/// Get Team
#[server]
pub async fn get_team(team_id: i64) -> Result<Team, ServerFnError> {
    let pool = db()?;

    let team = sqlx::query_as::<_, Team>(
        "SELECT id, game_id, team_name
        FROM teams
        WHERE id=?
        LIMIT 1",
    )
    .bind(team_id)
    .fetch_one(&pool)
    .await?;
    Ok(team)
}

/// Create Game
#[server]
pub async fn create_game(
    game_name: String,
    team_alloc_rule: TeamAllocRule,
    max_teams_rule: Option<i64>,
) -> Result<GameSession, ServerFnError> {
    require_admin().await?;
    let pool = db()?;

    let game = sqlx::query_as::<_, GameSession>(
        "INSERT INTO game_sessions (game_name, team_alloc_rule, max_teams_rule)
         VALUES (?, ?, ?)
         RETURNING id, game_name, is_active, status, team_alloc_rule, max_teams_rule",
    )
    .bind(&game_name)
    .bind(team_alloc_rule)
    .bind(max_teams_rule)
    .fetch_one(&pool)
    .await?;
    Ok(game)
}

/// Get Games
#[server]
pub async fn get_game(id: i64) -> Result<Option<GameSession>, ServerFnError> {
    let pool = db()?;

    let games = sqlx::query_as::<_, GameSession>(
        "SELECT id, game_name, is_active, status, team_alloc_rule, max_teams_rule
        FROM game_sessions
        WHERE id = ?
        LIMIT 1",
    )
    .bind(id)
    .fetch_optional(&pool)
    .await?;

    Ok(games)
}

/// Get Games
#[server]
pub async fn get_games() -> Result<Vec<GameSession>, ServerFnError> {
    require_admin().await?;
    let pool = db()?;

    let games: Vec<GameSession> = sqlx::query_as::<_, GameSession>(
        "SELECT id, game_name, is_active, status, team_alloc_rule, max_teams_rule
        FROM game_sessions
        ORDER BY created_at DESC",
    )
    .fetch_all(&pool)
    .await?;

    Ok(games)
}

/// Delete Game
#[server]
pub async fn delete_game(id: i64) -> Result<(), ServerFnError> {
    require_admin().await?;
    let pool = db()?;

    sqlx::query("DELETE FROM game_sessions WHERE id = ?")
        .bind(id)
        .execute(&pool)
        .await?;
    Ok(())
}

#[server]
pub async fn get_admin_home() -> Result<AdminHomeState, ServerFnError> {
    if !is_admin().await? {
        return Ok(AdminHomeState::Unauthorized);
    }

    let games = get_games().await?;
    Ok(AdminHomeState::Authorized { games })
}

#[server]
pub async fn get_admin_game(id: i64) -> Result<AdminGameState, ServerFnError> {
    if !is_admin().await? {
        return Ok(AdminGameState::Unauthorized);
    }

    let game = get_game(id).await?;

    match game {
        Some(game) => Ok(AdminGameState::Authorized { game }),
        None => Ok(AdminGameState::NotFound),
    }
}

#[server]
pub async fn set_active_game(game_id: Option<i64>) -> Result<(), ServerFnError> {
    require_admin().await?;
    let pool = db()?;

    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE game_sessions SET is_active = 0 WHERE is_active = 1")
        .execute(&mut *tx)
        .await?;

    if let Some(id) = game_id {
        sqlx::query("UPDATE game_sessions SET is_active = 1 WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }

    tx.commit().await?;
    Ok(())
}

/// Gets the currently activated game
#[server]
pub async fn get_active_game() -> Result<Option<GameSession>, ServerFnError> {
    let pool = db()?;

    let active_game = sqlx::query_as::<_, GameSession>(
        "SELECT id, game_name, is_active, status, team_alloc_rule, max_teams_rule
        FROM game_sessions
        WHERE is_active = 1
        LIMIT 1",
    )
    .fetch_optional(&pool)
    .await?;

    Ok(active_game)
}

#[server]
pub async fn is_admin() -> Result<bool, ServerFnError> {
    if let Some(token) = cookies::get_cookie(cookies::ADMIN_COOKIE).await? {
        let pool = db()?;
        let admin_session_exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM auth_sessions WHERE token = ? AND is_admin = 1 AND created_at > unixepoch() - ?)",
        )
        .bind(token)
        .bind(cookies::SESSION_MAX_AGE_SECS)
        .fetch_one(&pool)
        .await?;
        Ok(admin_session_exists)
    } else {
        Ok(false)
    }
}

#[cfg(feature = "ssr")]
async fn require_admin() -> Result<(), ServerFnError> {
    if is_admin().await? {
        Ok(())
    } else {
        Err(ServerFnError::new("Unauthorized"))
    }
}

/// Login as admin(gamemaster) with password returns true if password was correct.
#[server]
pub async fn admin_login(password: String) -> Result<bool, ServerFnError> {
    let stored_password = srv_cfg()?.admin_password;

    if stored_password == password {
        let pool = db()?;
        let token = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO auth_sessions (token, player_id, is_admin) VALUES (?, NULL, 1)")
            .bind(&token)
            .execute(&pool)
            .await?;
        cookies::set_cookie(cookies::ADMIN_COOKIE, token)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Logout as admin
#[server]
pub async fn admin_logout() -> Result<(), ServerFnError> {
    if let Some(token) = cookies::get_cookie(cookies::ADMIN_COOKIE).await? {
        let pool = db()?;
        sqlx::query("DELETE FROM auth_sessions WHERE token = ? AND is_admin = 1")
            .bind(token)
            .execute(&pool)
            .await?;
        cookies::clear_cookie(cookies::ADMIN_COOKIE)?;
    }
    Ok(())
}

#[server]
pub async fn get_session_state() -> Result<SessionState, ServerFnError> {
    if let Some(game_session) = get_active_game().await? {
        //TODO: Check if logged in
        Ok(SessionState::LoggedOut { game: game_session })
    } else {
        Ok(SessionState::NoActiveGame)
    }
}

#[component]
pub fn App() -> impl IntoView {
    // Provides context that manages stylesheets, titles, meta tags, etc.
    provide_meta_context();

    view! {
        // injects a stylesheet into the document <head>
        // id=leptos means cargo-leptos will hot-reload this stylesheet
        <Stylesheet id="leptos" href="/pkg/gps-tag-server.css" />

        // sets the document title
        <Title text="GPS Tag" />

        // content for this welcome page
        <Router>
            <main>
                <Routes fallback=|| "Page not found.".into_view()>
                    <Route path=StaticSegment("") view=HomePage />
                    <Route path=path!("/admin") view=AdminHome ssr=SsrMode::Async />
                    <Route path=path!("/admin/game/:id") view=AdminGamePage ssr=SsrMode::Async />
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
        <button
            class="rounded-full bg-blue-600 px-6 py-2.5 text-sm font-semibold text-white shadow-sm transition-all duration-150 hover:bg-blue-500 active:scale-95"
            on:click=on_click
        >
            "Click Me: "
            {count}
        </button>
    }
}

#[component]
fn AdminHeader(logout: ServerAction<AdminLogout>) -> impl IntoView {
    view! {
        <header class="flex items-center justify-between border-b border-slate-800/80 pb-4">
            <div class="flex items-center gap-3">
                <h1 class="text-2xl font-bold tracking-tight text-slate-100">"Gamemaster"</h1>
                <span class="badge-emerald">
                    <span class="h-1.5 w-1.5 rounded-full bg-emerald-400"></span>
                    "Authorised"
                </span>
            </div>
            <ActionForm action=logout>
                <button type="submit" class="btn-danger-ghost">
                    "Log out"
                </button>
            </ActionForm>
        </header>
    }
}

#[component]
fn AdminLoginCard(login: ServerAction<AdminLogin>) -> impl IntoView {
    let login_pending = login.pending();
    let wrong_password = move || matches!(login.value().get(), Some(Ok(false)));

    view! {
        <div class="pt-12">
            <section class="card space-y-5">
                <div>
                    <h1 class="section-title">"Gamemaster Sign In"</h1>
                    <p class="mt-0.5 text-sm text-slate-400">
                        "Enter the server admin password to manage games."
                    </p>
                </div>

                <ActionForm action=login attr:class="space-y-4">
                    <label class="field-label">
                        "Admin Password"
                        <input
                            type="password"
                            name="password"
                            required
                            placeholder="••••••••"
                            class="input"
                        />
                    </label>

                    <Show when=wrong_password>
                        <div class="alert-error">"Incorrect password"</div>
                    </Show>

                    <button type="submit" disabled=login_pending class="btn-primary">
                        {move || if login_pending.get() { "Signing in..." } else { "Sign In" }}
                    </button>
                </ActionForm>
            </section>
        </div>
    }
}

#[component]
fn GameListUI(games: Vec<GameSession>) -> impl IntoView {
    view! {
        <section class="card space-y-4">
            <div class="flex items-center justify-between">
                <div>
                    <h2 class="section-title">"Games"</h2>
                    <p class="mt-0.5 text-sm text-slate-400">"Select a game to manage"</p>
                </div>
            </div>

            {if games.is_empty() {
                view! {
                    <p class="rounded-lg border border-dashed border-slate-800 py-8 text-center text-sm text-slate-500">
                        "No games yet — create one above."
                    </p>
                }
                    .into_any()
            } else {
                view! {
                    <div class="max-h-80 space-y-2 overflow-y-auto pr-1">
                        {games
                            .into_iter()
                            .map(|game| {
                                let id = game.id;
                                let is_active = game.is_active;

                                view! {
                                    <A
                                        href=format!("/admin/game/{id}")
                                        attr:class=if is_active {
                                            "flex items-center justify-between gap-3 rounded-xl border border-emerald-500/40 bg-emerald-500/5 px-4 py-3 transition hover:border-emerald-400/70 hover:bg-emerald-500/10"
                                        } else {
                                            "flex items-center justify-between gap-3 rounded-xl border border-slate-800 bg-slate-950/60 px-4 py-3 transition hover:border-cyan-500/50 hover:bg-slate-900"
                                        }
                                    >
                                        <div class="min-w-0">
                                            <div class="flex items-center gap-2">
                                                <span class="truncate font-medium text-slate-100">
                                                    {game.game_name}
                                                </span>
                                                {is_active
                                                    .then(|| {
                                                        view! { <span class="badge-emerald">"Active"</span> }
                                                    })}
                                                <span class="badge-muted">
                                                    {format!("{:?}", game.status)}
                                                </span>
                                            </div>
                                            <p class="mt-0.5 font-mono text-xs text-slate-400">
                                                {format!(
                                                    "#{} · {:?} · max {} teams",
                                                    id,
                                                    game.team_alloc_rule,
                                                    game.max_teams_rule.map_or("∞".into(), |n| n.to_string()),
                                                )}
                                            </p>
                                        </div>
                                    </A>
                                }
                            })
                            .collect_view()}
                    </div>
                }
                    .into_any()
            }}
        </section>
    }
}

#[component]
fn AdminHome() -> impl IntoView {
    let login = ServerAction::<AdminLogin>::new();
    let logout = ServerAction::<AdminLogout>::new();
    let create_game = ServerAction::<CreateGame>::new();
    let pending = create_game.pending();

    let state = Resource::new(
        move || {
            (
                login.version().get(),
                logout.version().get(),
                create_game.version().get(),
            )
        },
        |_| get_admin_home(),
    );

    view! {
        <div class="mx-auto max-w-md p-6 space-y-6">
            <Suspense fallback=|| {
                view! { <p class="text-slate-400">"Loading..."</p> }
            }>
                {move || {
                    state
                        .get()
                        .map(|res| match res {
                            Ok(AdminHomeState::Unauthorized) => {
                                view! { <AdminLoginCard login=login /> }.into_any()
                            }
                            Ok(AdminHomeState::Authorized { games }) => {
                                view! {
                                    <div class="space-y-6">
                                        <AdminHeader logout=logout />

                                        <section class="card space-y-5">
                                            <div>
                                                <h2 class="section-title">"Create New Game"</h2>
                                                <p class="mt-0.5 text-sm text-slate-400">
                                                    "Configure lobby rules before activating."
                                                </p>
                                            </div>

                                            <ActionForm action=create_game attr:class="space-y-4">
                                                <label class="field-label">
                                                    "Game Name"
                                                    <input
                                                        type="text"
                                                        name="game_name"
                                                        required
                                                        placeholder="Funsy Game"
                                                        class="input"
                                                    />
                                                </label>

                                                <div class="grid grid-cols-1 gap-4 sm:grid-cols-3">
                                                    <label class="field-label sm:col-span-2">
                                                        "Team Allocation"
                                                        <select name="team_alloc_rule" class="input">
                                                            <option value="user" selected>
                                                                "Players pick teams"
                                                            </option>
                                                            <option value="admin">"Gamemaster assigns"</option>
                                                            <option value="auto">"Auto-assign randomly"</option>
                                                        </select>
                                                    </label>

                                                    <label class="field-label">
                                                        "Max Teams"
                                                        <input
                                                            type="number"
                                                            name="max_teams_rule"
                                                            min="1"
                                                            value="2"
                                                            class="input font-mono"
                                                        />
                                                    </label>
                                                </div>

                                                <button type="submit" disabled=pending class="btn-primary">
                                                    {move || {
                                                        if pending.get() { "Creating..." } else { "Create Game" }
                                                    }}
                                                </button>

                                                {move || match create_game.value().get() {
                                                    None => ().into_any(),
                                                    Some(Ok(game)) => {
                                                        view! {
                                                            <div class="alert-success">
                                                                {format!("Created '{}' (ID {})", game.game_name, game.id)}
                                                            </div>
                                                        }
                                                            .into_any()
                                                    }
                                                    Some(Err(e)) => {
                                                        view! {
                                                            <div class="alert-error">{format!("Failed: {e}")}</div>
                                                        }
                                                            .into_any()
                                                    }
                                                }}
                                            </ActionForm>
                                        </section>

                                        <GameListUI games=games />
                                    </div>
                                }
                                    .into_any()
                            }
                            Err(e) => {
                                view! { <div class="alert-error">{format!("Error: {e}")}</div> }
                                    .into_any()
                            }
                        })
                }}
            </Suspense>
        </div>
    }
}

#[component]
fn AdminGamePage() -> impl IntoView {
    let params = use_params_map();
    let game_id = move || params.read().get("id").and_then(|s| s.parse::<i64>().ok());

    let login = ServerAction::<AdminLogin>::new();
    let logout = ServerAction::<AdminLogout>::new();
    let set_active = ServerAction::<SetActiveGame>::new();
    let delete_game = ServerAction::<DeleteGame>::new();
    let confirming_delete = RwSignal::new(false);

    let navigate = use_navigate();
    Effect::new(move |_| {
        if matches!(delete_game.value().get(), Some(Ok(()))) {
            navigate("/admin", Default::default());
        }
    });

    let state = Resource::new(
        move || {
            (
                game_id(),
                login.version().get(),
                logout.version().get(),
                set_active.version().get(),
            )
        },
        |(id, _, _, _)| async move {
            match id {
                Some(id) => get_admin_game(id).await,
                None => Ok(AdminGameState::NotFound),
            }
        },
    );

    view! {
        <div class="mx-auto max-w-md p-6 space-y-6">
            <Suspense fallback=|| {
                view! { <p class="text-slate-400">"Loading..."</p> }
            }>
                {move || {
                    state
                        .get()
                        .map(|res| match res {
                            Ok(AdminGameState::Unauthorized) => {
                                view! { <AdminLoginCard login=login /> }.into_any()
                            }
                            Ok(AdminGameState::NotFound) => {
                                view! {
                                    <div class="space-y-6">
                                        <AdminHeader logout=logout />
                                        <A href="/admin" attr:class="btn-ghost">
                                            "← Back to Games"
                                        </A>
                                        <div class="alert-error">"Game not found."</div>
                                    </div>
                                }
                                    .into_any()
                            }
                            Ok(AdminGameState::Authorized { game }) => {
                                let id = game.id;
                                let is_active = game.is_active;

                                view! {
                                    <div class="space-y-6">
                                        <AdminHeader logout=logout />
                                        <A href="/admin" attr:class="btn-ghost">
                                            "← Back to Games"
                                        </A>
                                        <section class="card space-y-4">
                                            <div class="space-y-2">
                                                <div class="flex items-center gap-2">
                                                    <h2 class="section-title">{game.game_name}</h2>
                                                    {is_active
                                                        .then(|| {
                                                            view! { <span class="badge-emerald">"Active"</span> }
                                                        })}
                                                    <span class="badge-muted">
                                                        {format!("{:?}", game.status)}
                                                    </span>
                                                </div>
                                                <p class="font-mono text-xs text-slate-400">
                                                    {format!(
                                                        "#{} · {:?} · max {} teams",
                                                        id,
                                                        game.team_alloc_rule,
                                                        game.max_teams_rule.map_or("∞".into(), |n| n.to_string()),
                                                    )}
                                                </p>
                                            </div>

                                            <div class="flex flex-wrap items-center gap-2 border-t border-slate-800/80 pt-4">
                                                {if is_active {
                                                    view! {
                                                        <button
                                                            type="button"
                                                            disabled=set_active.pending()
                                                            class="btn-secondary"
                                                            on:click=move |_| {
                                                                set_active.dispatch(SetActiveGame { game_id: None });
                                                            }
                                                        >
                                                            "Deactivate"
                                                        </button>
                                                    }
                                                        .into_any()
                                                } else {
                                                    view! {
                                                        <button
                                                            type="button"
                                                            disabled=set_active.pending()
                                                            class="btn-primary w-auto"
                                                            on:click=move |_| {
                                                                set_active.dispatch(SetActiveGame { game_id: Some(id) });
                                                            }
                                                        >
                                                            "Set Active"
                                                        </button>
                                                    }
                                                        .into_any()
                                                }}

                                                <div class="ml-auto flex items-center gap-2">
                                                    {move || {
                                                        if confirming_delete.get() {
                                                            view! {
                                                                <button
                                                                    type="button"
                                                                    class="btn-ghost"
                                                                    on:click=move |_| confirming_delete.set(false)
                                                                >
                                                                    "Cancel"
                                                                </button>
                                                                <button
                                                                    type="button"
                                                                    disabled=delete_game.pending()
                                                                    class="cursor-pointer rounded-lg bg-rose-600 px-3 py-1.5 text-xs font-semibold text-white transition hover:bg-rose-500 disabled:opacity-50"
                                                                    on:click=move |_| {
                                                                        delete_game.dispatch(DeleteGame { id });
                                                                    }
                                                                >
                                                                    "Confirm Delete"
                                                                </button>
                                                            }
                                                                .into_any()
                                                        } else {
                                                            view! {
                                                                <button
                                                                    type="button"
                                                                    class="btn-danger-ghost"
                                                                    on:click=move |_| confirming_delete.set(true)
                                                                >
                                                                    "Delete Game"
                                                                </button>
                                                            }
                                                                .into_any()
                                                        }
                                                    }}
                                                </div>
                                            </div>
                                        </section>
                                    </div>
                                }
                                    .into_any()
                            }
                            Err(e) => {
                                view! { <div class="alert-error">{format!("Error: {e}")}</div> }
                                    .into_any()
                            }
                        })
                }}
            </Suspense>
        </div>
    }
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
