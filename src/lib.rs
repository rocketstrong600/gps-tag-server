// Release builds monomorphise the large Leptos view types deeply enough to pass the default limit of 128.
#![recursion_limit = "256"]

pub mod api;
pub mod app;
pub mod card_packs;
pub mod models;
#[cfg(feature = "ssr")]
pub mod server;
pub mod ui;

pub use flow::duration;

#[cfg(feature = "hydrate")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn hydrate() {
    use crate::app::*;
    console_error_panic_hook::set_once();
    card_studio::card_game::install_from_page();
    leptos::mount::hydrate_body(App);
}
