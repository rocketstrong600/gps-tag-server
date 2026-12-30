use card_studio::card_game::CardGameData;
use flow::ui::provide_screens;
use leptos::prelude::*;
use leptos_meta::{provide_meta_context, HashedStylesheet, MetaTags, Title};
use leptos_router::{
    components::{Route, Router, Routes, A},
    path, SsrMode, StaticSegment,
};

use crate::ui::{
    admin::{game::AdminGamePage, packs::AdminPacksPage, AdminHome},
    claim::ClaimPage,
    dev_bar::DevDiagnosticsBar,
    events::{provide_live_events, stale},
    player::HomePage,
    spectator::SpectatorPage,
    ConnectionWarning, GpsTagScreens,
};

pub fn shell(options: LeptosOptions) -> impl IntoView {
    view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8" />
                <meta name="viewport" content="width=device-width, initial-scale=1" />
                <meta name="theme-color" content="#020617" />
                <link rel="icon" href="/icon.svg" type="image/svg+xml" />
                <link rel="icon" href="/favicon.ico" sizes="48x48" />
                <link rel="apple-touch-icon" href="/apple-touch-icon.png" />
                <AutoReload options=options.clone() />
                <HashedStylesheet id="leptos" options=options.clone() />
                <CardGameData />
                <HydrationScripts options />
                <MetaTags />
            </head>
            <body class="bg-slate-950 text-cyan-200">
                <App />
            </body>
        </html>
    }
}

#[component]
fn NotFound() -> impl IntoView {
    #[cfg(feature = "ssr")]
    if let Some(response) = use_context::<leptos_axum::ResponseOptions>() {
        response.set_status(axum::http::StatusCode::NOT_FOUND);
    }
    view! {
        <div class="page-narrow pt-12">
            <section class="card space-y-4">
                <h1 class="page-title">"Page not found"</h1>
                <p class="section-subtitle">"The link may be old or mistyped."</p>
                <A href="/" attr:class="btn-primary text-center">"Go to the game"</A>
            </section>
        </div>
    }
}

#[component]
pub fn App() -> impl IntoView {
    provide_meta_context();
    provide_live_events(stale);
    provide_screens(GpsTagScreens);

    view! {
        <Title text="GPS Tag" />

        <Router>
            <main>
                <ConnectionWarning />
                <Routes fallback=NotFound>
                    <Route path=StaticSegment("") view=HomePage ssr=SsrMode::Async />
                    <Route path=path!("/claim/:code") view=ClaimPage ssr=SsrMode::Async />
                    <Route path=path!("/spectate") view=SpectatorPage ssr=SsrMode::Async />
                    <Route path=path!("/spectate/:code") view=SpectatorPage ssr=SsrMode::Async />
                    <Route path=path!("/admin") view=AdminHome ssr=SsrMode::Async />
                    <Route path=path!("/admin/packs") view=AdminPacksPage ssr=SsrMode::Async />
                    <Route path=path!("/admin/game/:id") view=AdminGamePage ssr=SsrMode::Async />
                </Routes>
            </main>
            <DevDiagnosticsBar />
        </Router>
    }
}
