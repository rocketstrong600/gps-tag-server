//! Standalone UI development sandbox for testing card motion, hand fan,
//! inspection, and shop interactions with local fixtures.
use card_studio::schema::LoadedPack;
use leptos::prelude::*;
use leptos_meta::{provide_meta_context, MetaTags, Stylesheet, Title};

mod lab;
mod state;

/// GPS Tag's card types, and one more that only the lab has.
#[cfg(feature = "ssr")]
pub fn install_card_types() {
    use card_studio::card_type::{install, CardTypes};
    let types = concat!(include_str!("../../../card-types.toml"), include_str!("card-types.toml"));
    install(CardTypes::parse(types).expect("the lab's card types"));
}

/// Load the illustrated sample pack combined with local lab test scenarios.
#[server]
pub async fn lab_samples() -> Result<LoadedPack, ServerFnError> {
    let axum::Extension(artwork): axum::Extension<card_studio::storage::CardStudioState> =
        leptos_axum::extract().await?;
    let mut pack = card_studio::storage::load_pack(&artwork.packs_dir, "gps-tag-art")
        .map_err(ServerFnError::new)?;
    let scenarios: card_studio::schema::CardsFile =
        toml::from_str(include_str!("scenarios.toml")).map_err(ServerFnError::new)?;
    // Gallery examples omit labels for print. The lab uses the visible Studio regions.
    for card in &mut pack.cards {
        card.hide_regions
            .retain(|r| r != "category" && r != "title");
    }
    pack.cards.extend(scenarios.cards);
    // A type the pack has no artwork for gets its plain cards.
    for kind in card_studio::schema::CardKind::all() {
        let plain = || card_studio::storage::plain_template(kind);
        pack.manifest.templates.entry(kind.id.clone()).or_insert_with(plain);
    }
    Ok(pack)
}

pub fn shell(options: LeptosOptions) -> impl IntoView {
    view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8" />
                <meta name="viewport" content="width=device-width, initial-scale=1" />
                <AutoReload options=options.clone() />
                <card_studio::card_type::CardTypesData />
                <HydrationScripts options />
                <MetaTags />
            </head>
            <body class="bg-slate-950 text-cyan-200">
                <CardLabApp />
            </body>
        </html>
    }
}

#[component]
pub fn CardLabApp() -> impl IntoView {
    provide_meta_context();
    view! {
        <Stylesheet id="leptos" href="/pkg/card-lab.css" />
        <Stylesheet id="card-lab-extra" href="/lab.css" />
        <Title text="GPS Tag · Card Lab" />
        <main>
            <lab::CardLabPage />
        </main>
    }
}

#[cfg(feature = "hydrate")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn hydrate() {
    console_error_panic_hook::set_once();
    card_studio::card_type::install_from_page();
    leptos::mount::hydrate_body(CardLabApp);
}
