//! The card game: packs, Card Studio, the player's hand, and the server's side
//! of getting, playing and proving cards. `docs/CARDS.md` says how a game uses
//! it.

// Release builds monomorphise the large Leptos view types deeply enough to pass the default limit of 128.
#![recursion_limit = "256"]

pub mod api;
pub mod card_drawing;
pub mod card_game;
pub mod card_motion;
pub mod card_table;
pub mod card_type;
pub mod card_view;
pub mod effect;
pub mod events;
pub mod gm;
pub mod hand;
pub mod model;
pub mod proving;
pub mod registry;
pub mod role;
pub mod rules;
pub mod schema;
#[cfg(feature = "ssr")]
pub mod server;
#[cfg(feature = "ssr")]
pub mod storage;
pub mod studio;

#[cfg(feature = "standalone")]
pub mod standalone {
    use leptos::prelude::*;
    use leptos_meta::{provide_meta_context, MetaTags, Stylesheet, Title};

    use crate::{
        card_game::{card_game, CardGameData},
        studio::CardStudioWorkspace,
    };

    pub fn shell(options: LeptosOptions) -> impl IntoView {
        view! {
            <!DOCTYPE html>
            <html lang="en">
                <head>
                    <meta charset="utf-8" />
                    <meta name="viewport" content="width=device-width, initial-scale=1" />
                    <CardGameData />
                    <AutoReload options=options.clone() />
                    <HydrationScripts options />
                    <MetaTags />
                </head>
                <body class="min-h-screen bg-slate-950 text-slate-100 antialiased">
                    <StandaloneStudioApp />
                </body>
            </html>
        }
    }

    #[component]
    pub fn StandaloneStudioApp() -> impl IntoView {
        provide_meta_context();
        view! {
            <Stylesheet id="leptos" href="/pkg/card-studio.css" />
            <Title text=format!("{} · Card Studio", card_game().name) />
            <main class="page-dashboard max-w-7xl">
                <header class="page-header">
                    <h1 class="page-title">"Card Studio"</h1>
                    <span class="meta-text">"Standalone · open editing"</span>
                </header>
                <CardStudioWorkspace />
            </main>
        }
    }
}

#[cfg(all(feature = "hydrate", feature = "standalone"))]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn hydrate() {
    console_error_panic_hook::set_once();
    card_game::install_from_page();
    leptos::mount::hydrate_body(standalone::StandaloneStudioApp);
}
