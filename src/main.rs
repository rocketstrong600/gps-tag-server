use cfg_if::cfg_if;
cfg_if! {if #[cfg(feature = "ssr")] {
use gps_tag_server::state::AppState;
use std::time::Duration;
use gps_tag_server::server_config;
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteSynchronous,
};


#[tokio::main]
async fn main() {
    use axum::Router;
    use gps_tag_server::app::*;
    use leptos::logging::log;
    use leptos::prelude::*;
    use leptos_axum::{generate_route_list, LeptosRoutes};

    let conf = get_configuration(None).unwrap();
    let addr = conf.leptos_options.site_addr;
    let leptos_options = conf.leptos_options;

    let server_config = server_config::open_config("Config.toml");

    //setup and connect DB
    let pool = open(&server_config.db_path).await.unwrap();

    let cleanup_pool = pool.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(60 * 60)); // every hour
        loop {
            interval.tick().await;
            if let Err(e) = sqlx::query(
                "DELETE FROM auth_sessions WHERE created_at < unixepoch() - ?",
            )
            .bind(gps_tag_server::cookies::SESSION_MAX_AGE_SECS)
            .execute(&cleanup_pool)
            .await
            {
                eprintln!("Session cleanup failed: {e}");
            }
        }
    });

    // Generate the list of routes in your Leptos App
    let routes = generate_route_list(App);

    let ctx_leptos_options = leptos_options.clone();

    let app_state = AppState {
        leptos_options: leptos_options,
        pool: pool,
        server_config: server_config,
    };

    let app = Router::<AppState>::new()
        .leptos_routes(&app_state, routes, move || shell(ctx_leptos_options.clone()))
        .fallback(leptos_axum::file_and_error_handler::<AppState, _>(shell))
        .with_state(app_state); // run our app with hyper

    // `axum::Server` is a re-export of `hyper::Server`
    log!("listening on http://{}", &addr);
    let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
    axum::serve(listener, app.into_make_service())
        .await
        .unwrap();
}

/// Open (and create if needed) the database file, then bring its schema up to date.
pub async fn open(path: &str) -> Result<SqlitePool, sqlx::Error> {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true) // off by default: a missing file is an error
        .journal_mode(SqliteJournalMode::Wal) // readers do not block the writer
        .synchronous(SqliteSynchronous::Normal) // the usual pairing with WAL
        .busy_timeout(Duration::from_secs(5)) // wait for a lock instead of failing
        .foreign_keys(true); // SQLx already defaults to on; SQLite itself does not

    let pool = SqlitePoolOptions::new()
        .max_connections(4)
        .connect_with(options)
        .await?;
    sqlx::migrate!().run(&pool).await?;

    Ok(pool)
}

}}

#[cfg(not(feature = "ssr"))]
pub fn main() {
    // no client-side main function
    // unless we want this to work with e.g., Trunk for pure client-side testing
    // see lib.rs for hydration function instead
}
