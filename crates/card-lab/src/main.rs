#[cfg(feature = "ssr")]
#[tokio::main]
async fn main() {
    use axum::{
        http::{header, StatusCode},
        response::IntoResponse,
        routing::get,
        Extension, Router,
    };
    use card_lab::{shell, CardLabApp};
    use card_studio::{
        card_type::CardKind,
        storage::{asset_handler, plain_art, CardStudioState},
    };
    use leptos::prelude::*;
    use leptos_axum::{generate_route_list, LeptosRoutes};

    card_lab::install_card_types();
    let conf = get_configuration(None).expect("could not load Leptos configuration");
    let addr = conf.leptos_options.site_addr;
    let leptos_options = conf.leptos_options;
    let ctx_opts = leptos_options.clone();

    let artwork_dir_raw = std::env::var("ARTWORK_DIR").unwrap_or_else(|_| {
        if std::path::Path::new("artwork").is_dir() {
            "artwork".to_string()
        } else {
            "../../artwork".to_string()
        }
    });
    let canonical_artwork = std::fs::canonicalize(&artwork_dir_raw)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or(artwork_dir_raw);
    let artwork_state = CardStudioState::open(canonical_artwork.clone());

    let routes = generate_route_list(CardLabApp);

    // The plain cards of a type the artwork leaves out.
    let pack_dir = std::path::Path::new(&canonical_artwork).join("gps-tag-art");
    let plain = CardKind::all().flat_map(plain_art).filter(|(path, _)| !pack_dir.join(path).exists());
    let art = plain.fold(Router::new(), |art, (path, svg)| {
        let image = ([(header::CONTENT_TYPE, "image/svg+xml")], svg);
        art.route(&format!("/art/gps-tag-art/{path}"), get(|| async { image }))
    });

    let app = art
        .route(
            "/lab.css",
            get(|| async {
                (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../style/card-lab.css"),
                )
                    .into_response()
            }),
        )
        .route("/art/{pack_id}/assets/{*rel_path}", get(asset_handler))
        .leptos_routes(&leptos_options, routes, move || shell(ctx_opts.clone()))
        .fallback(leptos_axum::file_and_error_handler(shell))
        .layer(Extension(artwork_state))
        .with_state(leptos_options);

    println!("Card Lab listening on http://{addr}");
    println!("  artwork_dir = {canonical_artwork}");
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .expect("failed to bind Card Lab port");
    axum::serve(listener, app.into_make_service())
        .await
        .expect("Card Lab server exited with error");
}

#[cfg(not(feature = "ssr"))]
fn main() {}
