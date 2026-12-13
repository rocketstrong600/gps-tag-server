#[cfg(feature = "ssr")]
use crate::cookies;
use leptos::prelude::*;
use leptos_meta::{provide_meta_context, MetaTags, Stylesheet, Title};
use leptos_router::{
    components::{Outlet, ParentRoute, Route, Router, Routes, A},
    hooks::use_params_map,
    path, StaticSegment,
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
    pub team_size_rule: Option<i64>,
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
    team_size_rule: Option<i64>,
) -> Result<GameSession, ServerFnError> {
    require_admin().await?;
    let pool = db()?;

    let game = sqlx::query_as::<_, GameSession>(
        "INSERT INTO game_sessions (game_name, team_alloc_rule, team_size_rule)
         VALUES (?, ?, ?)
         RETURNING id, game_name, is_active, status, team_alloc_rule, team_size_rule",
    )
    .bind(&game_name)
    .bind(team_alloc_rule)
    .bind(team_size_rule)
    .fetch_one(&pool)
    .await?;
    Ok(game)
}

/// Get Games
#[server]
pub async fn get_game(id: i64) -> Result<GameSession, ServerFnError> {
    let pool = db()?;

    let games = sqlx::query_as::<_, GameSession>(
        "SELECT id, game_name, is_active, status, team_alloc_rule, team_size_rule
        FROM game_sessions
        WHERE id = ?
        LIMIT 1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await?;

    Ok(games)
}

/// Get Games
#[server]
pub async fn get_games() -> Result<Vec<GameSession>, ServerFnError> {
    require_admin().await?;
    let pool = db()?;

    let games: Vec<GameSession> = sqlx::query_as::<_, GameSession>(
        "SELECT id, game_name, is_active, status, team_alloc_rule, team_size_rule
        FROM game_sessions
        ORDER BY created_at DESC",
    )
    .fetch_all(&pool)
    .await?;

    Ok(games)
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
        "SELECT id, game_name, is_active, status, team_alloc_rule, team_size_rule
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
            "SELECT EXISTS(SELECT 1 FROM auth_sessions WHERE token = ? AND is_admin = 1)",
        )
        .bind(token)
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
                    <ParentRoute path=path!("/admin") view=AdminLayout>
                        // GameCreationUI + GameListUI
                        <Route path=path!("") view=AdminHome />
                        // Full GM dashboard for 1 game
                        <Route path=path!("game/:id") view=AdminGamePage />
                    </ParentRoute>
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
fn AdminLayout() -> impl IntoView {
    let login = ServerAction::<AdminLogin>::new();
    let logout = ServerAction::<AdminLogout>::new();

    let login_pending = login.pending();

    let admin_res = Resource::new(
        move || (login.version().get(), logout.version().get()),
        |_| is_admin(),
    );

    let wrong_password = move || matches!(login.value().get(), Some(Ok(false)));

    view! {
        <div class="mx-auto max-w-md p-6 space-y-6">
            <Suspense fallback=|| {
                view! { <p class="text-slate-400">"Loading..."</p> }
            }>
                {move || Suspend::new(async move {
                    match admin_res.await {
                        Ok(true) => {
                            view! {
                                <header class="flex items-center justify-between border-b border-slate-800/80 pb-4">
                                    <div class="flex items-center gap-3">
                                        <h1 class="text-2xl font-bold tracking-tight text-slate-100">
                                            "Gamemaster"
                                        </h1>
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
                                <Outlet />
                            }
                                .into_any()
                        }
                        Ok(false) => {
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

                                            <button
                                                type="submit"
                                                disabled=login_pending
                                                class="btn-primary"
                                            >
                                                {move || {
                                                    if login_pending.get() {
                                                        "Signing in..."
                                                    } else {
                                                        "Sign In"
                                                    }
                                                }}
                                            </button>
                                        </ActionForm>
                                    </section>
                                </div>
                            }
                                .into_any()
                        }
                        Err(e) => {
                            view! { <p class="text-rose-400">{format!("Error: {e}")}</p> }
                                .into_any()
                        }
                    }
                })}
            </Suspense>
        </div>
    }
}

#[component]
fn GameListUI(
    /// Increment this from GameCreationUI whenever a new game is created
    reload: RwSignal<u32>,
) -> impl IntoView {
    let games_res = Resource::new(
        move || reload.get(),
        |_| get_games(), // your #[server] fn returning Result<Vec<GameSession>, ServerFnError>
    );

    view! {
        <section class="card space-y-4">
            <div class="flex items-center justify-between">
                <div>
                    <h2 class="section-title">"Games"</h2>
                    <p class="mt-0.5 text-sm text-slate-400">"Select a game to manage"</p>
                </div>
            </div>

            <Suspense fallback=|| {
                view! { <p class="text-sm text-slate-400">"Loading games..."</p> }
            }>
                {move || Suspend::new(async move {
                    match games_res.await {
                        Ok(games) if games.is_empty() => {
                            view! {
                                <p class="rounded-lg border border-dashed border-slate-800 py-8 text-center text-sm text-slate-500">
                                    "No games yet — create one above."
                                </p>
                            }
                                .into_any()
                        }
                        Ok(games) => {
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
                                                    attr:class=move || {
                                                        if is_active {
                                                            "flex items-center justify-between gap-3 rounded-xl border border-emerald-500/40 bg-emerald-500/5 px-4 py-3 transition hover:border-emerald-400/70 hover:bg-emerald-500/10"
                                                        } else {
                                                            "flex items-center justify-between gap-3 rounded-xl border border-slate-800 bg-slate-950/60 px-4 py-3 transition hover:border-cyan-500/50 hover:bg-slate-900"
                                                        }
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
                                                                "#{} · {:?} · size {}",
                                                                id,
                                                                game.team_alloc_rule,
                                                                game.team_size_rule.map_or("∞".into(), |n| n.to_string()),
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
                        }
                        Err(e) => {
                            view! {
                                <div class="alert-error">
                                    {format!("Failed to load games: {e}")}
                                </div>
                            }
                                .into_any()
                        }
                    }
                })}
            </Suspense>
        </section>
    }
}

#[component]
fn AdminHome() -> impl IntoView {
    let create_game = ServerAction::<CreateGame>::new();
    let pending = create_game.pending();

    let list_reload = RwSignal::new(0u32);

    Effect::new(move |_| {
        if matches!(create_game.value().get(), Some(Ok(_))) {
            list_reload.update(|n| *n += 1);
        }
    });

    view! {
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
                        "Team Allocation" <select name="team_alloc_rule" class="input">
                            <option value="user" selected>
                                "Players pick teams"
                            </option>
                            <option value="admin">"Gamemaster assigns"</option>
                            <option value="auto">"Auto-assign randomly"</option>
                        </select>
                    </label>

                    <label class="field-label">
                        "Team Size"
                        <input
                            type="number"
                            name="team_size_rule"
                            min="1"
                            value="2"
                            class="input font-mono"
                        />
                    </label>
                </div>

                <button type="submit" disabled=pending class="btn-primary">
                    {move || if pending.get() { "Creating..." } else { "Create Game" }}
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
                        view! { <div class="alert-error">{format!("Failed: {e}")}</div> }.into_any()
                    }
                }}
            </ActionForm>
        </section>
        <GameListUI reload=list_reload />
    }
}

#[component]
fn AdminGamePage() -> impl IntoView {
    let params = use_params_map();
    let game_id = move || params.read().get("id").and_then(|s| s.parse::<i64>().ok());

    let game_res = Resource::new(game_id, |id| async move {
        match id {
            Some(id) => get_game(id).await, // #[server] fn fetching one GameSession by id
            None => Err(ServerFnError::new("Invalid game ID")),
        }
    });

    view! {
        <div class="space-y-6">
            <A href="/admin" attr:class="btn-ghost">
                "← Back to Games"
            </A>
        // <Suspense> rendering game controls, Set Active, Status, Teams, etc.
        </div>
    }
}
#[component]
fn PlayerCreationUI() -> impl IntoView {
    view! {  }
}

#[component]
fn TeamCreationUI() -> impl IntoView {
    view! {  }
}

/// Login Component
#[component]
fn LoginUI() -> impl IntoView {
    view! {  }
}

#[component]
fn TeamSelectionUI() -> impl IntoView {
    view! {  }
}

#[component]
fn AdminTeamAllocationUI() -> impl IntoView {
    view! {  }
}
