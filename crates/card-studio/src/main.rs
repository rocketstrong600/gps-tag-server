#[cfg(all(feature = "ssr", feature = "standalone"))]
#[tokio::main]
async fn main() {
    use axum::{Extension, Router};
    use card_studio::{
        card_type::{self, CardTypes},
        standalone::{shell, StandaloneStudioApp},
        storage::{self, CardStudioState},
    };
    use leptos::prelude::*;
    use leptos_axum::{generate_route_list, LeptosRoutes};

    let conf = get_configuration(None).expect("could not load Leptos configuration");
    let addr = conf.leptos_options.site_addr;
    let leptos_options = conf.leptos_options;
    let ctx_opts = leptos_options.clone();

    let packs_dir_raw = std::env::var("PACKS_DIR").unwrap_or_else(|_| "../../packs".to_string());
    if std::env::var("PACKS_DIR").is_err() && !std::path::Path::new("Cargo.toml").is_file() {
        eprintln!(
            "WARNING: PACKS_DIR not set and Cargo.toml not found in cwd — run from crates/card-studio or pass PACKS_DIR=/abs/path/to/packs"
        );
    }
    // The game whose packs these are: this repo's, or the one these name.
    let read = |path: String| std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let own_types = std::env::var("CARD_TYPES").ok();
    let other_game = own_types.is_some();
    let types = own_types.map_or_else(|| include_str!("../../../card-types.toml").into(), read);
    card_type::install(CardTypes::parse(&types).unwrap_or_else(|e| panic!("CARD_TYPES: {e}")));
    // The pack it starts from when there are none.
    let starter = match std::env::var("STARTER_PACK") {
        Ok(dir) => Some(storage::StarterPack {
            manifest: read(format!("{dir}/pack.toml")),
            cards: read(format!("{dir}/cards.toml")),
        }),
        // This repo's cards mean nothing in another game.
        Err(_) if other_game => None,
        Err(_) => Some(storage::StarterPack {
            manifest: include_str!("../../../src/starter_pack/pack.toml").into(),
            cards: include_str!("../../../src/starter_pack/cards.toml").into(),
        }),
    };
    if let Some(starter) = starter {
        storage::ensure_starter_pack(&packs_dir_raw, &starter);
    }
    let canonical_packs = std::fs::canonicalize(&packs_dir_raw)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or(packs_dir_raw);
    let studio_state = CardStudioState::open(canonical_packs.clone());

    let routes = generate_route_list(StandaloneStudioApp);

    let app = Router::new()
        .merge(storage::routes())
        .leptos_routes(&leptos_options, routes, move || shell(ctx_opts.clone()))
        .fallback(leptos_axum::file_and_error_handler(shell))
        .layer(Extension(studio_state))
        .with_state(leptos_options);

    println!("Card Studio listening on http://{addr} (LAN open authoring mode)");
    println!("  packs_dir = {canonical_packs}");
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .expect("failed to bind Card Studio port");
    axum::serve(listener, app.into_make_service())
        .await
        .expect("Card Studio server exited with error");
}

#[cfg(not(all(feature = "ssr", feature = "standalone")))]
fn main() {}
