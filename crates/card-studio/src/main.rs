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
    // The card types of the game whose packs these are.
    let types_path = std::env::var("CARD_TYPES").unwrap_or_else(|_| "../../card-types.toml".to_string());
    let types = std::fs::read_to_string(&types_path)
        .map_err(|e| e.to_string())
        .and_then(|text| CardTypes::parse(&text))
        .unwrap_or_else(|e| panic!("CARD_TYPES {types_path}: {e}"));
    card_type::install(types);
    // The pack it starts from when there are none.
    let starter_dir = std::env::var("STARTER_PACK").unwrap_or_else(|_| "../../src/starter_pack".to_string());
    let read = |file: &str| std::fs::read_to_string(std::path::Path::new(&starter_dir).join(file));
    match (read("pack.toml"), read("cards.toml")) {
        (Ok(manifest), Ok(cards)) => {
            storage::ensure_starter_pack(&packs_dir_raw, &storage::StarterPack { manifest, cards });
        }
        _ => eprintln!("WARNING: no starter pack in STARTER_PACK {starter_dir}"),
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
