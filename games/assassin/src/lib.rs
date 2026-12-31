//! Assassin, a small wide game made of the parts in `crates/`. Each team is
//! secretly after another. A photo of them is a point, and the next team to go
//! after.
#![recursion_limit = "256"]

pub mod api;
pub mod app;
#[cfg(feature = "ssr")]
pub mod server;

#[cfg(feature = "hydrate")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn hydrate() {
    console_error_panic_hook::set_once();
    card_studio::card_game::install_from_page();
    leptos::mount::hydrate_body(app::App);
}
