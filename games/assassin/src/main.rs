#![recursion_limit = "256"]

#[cfg(feature = "ssr")]
#[tokio::main]
async fn main() {
    use assassin::server::AppState;
    use flow::server::Config;

    let options = leptos::prelude::get_configuration(None).expect("Leptos's settings").leptos_options;
    let Ok(admin_password) = std::env::var("ADMIN_PASSWORD") else {
        eprintln!("Set ADMIN_PASSWORD to what the Gamemaster signs in with.");
        std::process::exit(1);
    };
    let config = Config {
        admin_password,
        secure_cookies: std::env::var("SECURE_COOKIES").is_ok(),
        ..Config::default()
    };
    let folder = std::env::var("DATA_DIR").unwrap_or_else(|_| "data".into());
    let address = options.site_addr;
    let state = AppState::open(&folder, config, options).await.expect("the game's folder");

    println!("Assassin is on http://{address}");
    let listener = tokio::net::TcpListener::bind(address).await.expect("a free address");
    axum::serve(listener, state.routes()).await.expect("the web server");
}

#[cfg(not(feature = "ssr"))]
fn main() {}
