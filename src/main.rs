// Release builds monomorphise the large Leptos view types deeply enough to pass the default limit of 128.
#![recursion_limit = "256"]

use cfg_if::cfg_if;
cfg_if! {if #[cfg(feature = "ssr")] {
use flow::server::Flow;
use gps_tag_server::server::{
    ai, audio, box_keys, box_ota, comms::CommsQueue, config, cookies,
    effects::EffectsManager,
    events::{self, EventBus},
    login::Logins,
    media, team_photos,
    mqtt::BoxManager,
    pack_snapshot, packs, places, roads, submissions,
    state::AppState,
};
use std::time::Duration;
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteSynchronous,
};


#[tokio::main]
async fn main() {
    use axum::{routing::get, Router};
    use gps_tag_server::app::*;
    use leptos::logging::log;
    use leptos::prelude::*;
    use leptos_axum::{generate_route_list, LeptosRoutes};

    gps_tag_server::card_packs::install_card_game();
    let conf = get_configuration(None).unwrap();
    let addr = conf.leptos_options.site_addr;
    let leptos_options = conf.leptos_options;

    let server_config = config::open_config("Config.toml");
    if let Err(errors) = server_config.validate() {
        eprintln!("Refusing to start in production mode (dev_mode = false):");
        for err in errors {
            eprintln!("  - {err}");
        }
        std::process::exit(1);
    }
    if let Err(err) = config::check_time_zone(&server_config.time_zone) {
        eprintln!("Invalid time_zone in Config.toml: {err}");
        std::process::exit(1);
    }
    if server_config.dev_mode {
        eprintln!("WARNING: Running in dev_mode = true (relaxed TLS/HTTPS/credentials) — set dev_mode = false for production");
    }
    audio::ensure_default_audio(&server_config.audio_dir);
    packs::ensure_starter_pack(&server_config.packs_dir);
    media::sweep_partials(&server_config.uploads_dir);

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
            .bind(cookies::SESSION_MAX_AGE_SECS)
            .execute(&cleanup_pool)
            .await
            {
                eprintln!("Session cleanup failed: {e}");
            }
            if let Err(e) = submissions::clear_tokens(&cleanup_pool).await {
                eprintln!("Capture token cleanup failed: {e}");
            }
        }
    });

    // Generate the list of routes in your Leptos App
    let routes = generate_route_list(App);

    let shell_options = leptos_options.clone();
    let pkg_path = format!("/{}", leptos_options.site_pkg_dir);
    let pkg_files = client_files(&leptos_options);
    let vendor = vendor_files(&leptos_options);

    let event_bus = EventBus::new();
    let box_keys = box_keys::BoxKeys::load(pool.clone())
        .await
        .expect("failed to load registered box keys");
    let box_mgr = BoxManager::start(&server_config, pool.clone(), event_bus.clone(), box_keys)
        .expect("failed to start embedded MQTT broker");
    let comms_queue = CommsQueue::new(pool.clone(), event_bus.clone());

    let studio_state = packs::build_studio_state(&server_config.packs_dir, pool.clone());

    let app_state = AppState {
        leptos_options,
        flow: Flow { pool, events: event_bus, config: server_config.flow() },
        server_config,
        boxes: box_mgr,
        comms: comms_queue,
        effects: EffectsManager::new(),
        decisions: ai::Decisions::new(),
        logins: Logins::default(),
    };
    app_state.comms.start(app_state.clone());
    app_state.boxes.serve_curses(app_state.clone());
    app_state.decisions.start(app_state.clone());
    submissions::abandon_all(&app_state.flow.pool).await.expect("failed to clear cut-off uploads");
    app_state.effects.start(app_state.clone());
    places::keep_saved(app_state.clone());
    roads::watch(app_state.clone());

    // Only registered Boxes may download game logic and voice clips.
    let box_routes = Router::<AppState>::new()
        .route("/api/box/logic.wasm", get(box_ota::wasm_handler))
        .route("/api/box/logic.sha256", get(box_ota::sha256_handler))
        .route("/api/box/audio", get(audio::manifest_handler))
        .route("/api/box/audio/{name}", get(audio::clip_handler))
        .route_layer(axum::middleware::from_fn_with_state(
            app_state.clone(),
            box_keys::require_box_token,
        ));

    // Leptos provides the whole state by itself. Flow's own functions look for their part of it.
    let flow = app_state.flow.clone();
    let provide_flow = move || provide_context(flow.clone());
    let app = Router::<AppState>::new()
        .merge(events::routes())
        .merge(box_routes)
        .merge(packs::routes())
        .merge(media::routes())
        .merge(team_photos::routes())
        .route(
            "/api/games/{game_id}/pack-assets/{pack_id}/{*rel_path}",
            get(pack_snapshot::snapshot_asset_handler),
        )
        .leptos_routes_with_context(&app_state, routes, provide_flow.clone(), move || shell(shell_options.clone()))
        .nest(&pkg_path, pkg_files)
        .nest("/vendor", vendor)
        .fallback(leptos_axum::file_and_error_handler_with_context::<AppState, _>(provide_flow, shell))
        .layer(axum::Extension(studio_state))
        .with_state(app_state); // run our app with hyper

    // `axum::Server` is a re-export of `hyper::Server`
    log!("listening on http://{}", &addr);
    let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
    axum::serve(listener, app.into_make_service())
        .await
        .unwrap();
}

/// Serve the client's JS, WASM and CSS, telling browsers how long to keep them.
///
/// A release build hashes their names (`LEPTOS_HASH_FILES=true`), and a hashed
/// file never changes, so browsers keep it for good. `cargo leptos watch` keeps the
/// names, so browsers must check on every load: left to guess, a phone can pair a
/// new page with an old cached client, and hydration panics. `ServeDir` answers
/// that check with a 304 when nothing changed, which Leptos's own file handler
/// can't, as it drops the request's `If-Modified-Since`.
fn client_files<S: Clone + Send + Sync + 'static>(options: &leptos::config::LeptosOptions) -> axum::Router<S> {
    let cache = if options.hash_files {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    static_files(format!("{}/{}", options.site_root, options.site_pkg_dir), cache)
}

/// The vendored map libraries (`public/vendor`). Each sits in a directory
/// named for its version, so a file never changes and browsers keep it.
fn vendor_files<S: Clone + Send + Sync + 'static>(options: &leptos::config::LeptosOptions) -> axum::Router<S> {
    static_files(format!("{}/vendor", options.site_root), "public, max-age=31536000, immutable")
}

/// Files under `dir`, precompressed where a `.br` or `.gz` copy exists, with
/// `cache` as their `Cache-Control`. Each says it varies by encoding, so a
/// shared cache doesn't hand a gzip copy to a browser that didn't ask for it.
fn static_files<S: Clone + Send + Sync + 'static>(dir: String, cache: &'static str) -> axum::Router<S> {
    use axum::http::{header, HeaderValue, StatusCode};
    use tower_http::services::ServeDir;

    let cache = HeaderValue::from_static(cache);
    axum::Router::new()
        .fallback_service(ServeDir::new(dir).precompressed_br().precompressed_gzip())
        .layer(axum::middleware::map_response(move |mut res: axum::response::Response| {
            let cache = cache.clone();
            async move {
                res.headers_mut().insert(header::VARY, HeaderValue::from_static("accept-encoding"));
                if res.status().is_success() || res.status() == StatusCode::NOT_MODIFIED {
                    res.headers_mut().insert(header::CACHE_CONTROL, cache);
                } else {
                    // Nothing keeps a missing file's 404, so a later build can supply it.
                    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                }
                res
            }
        }))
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
        .max_connections(16)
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
