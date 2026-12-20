use leptos::prelude::*;
use leptos_meta::{provide_meta_context, HashedStylesheet, MetaTags, Title};
use leptos_router::{
    components::{Route, Router, Routes},
    path, SsrMode, StaticSegment,
};

use crate::ui::{
    admin::{game::AdminGamePage, packs::AdminPacksPage, AdminHome},
    claim::ClaimPage,
    dev_bar::DevDiagnosticsBar,
    events::provide_live_events,
    player::HomePage,
    spectator::SpectatorPage,
    ConnectionWarning,
};

pub fn shell(options: LeptosOptions) -> impl IntoView {
    view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8" />
                <meta name="viewport" content="width=device-width, initial-scale=1" />
                <AutoReload options=options.clone() />
                <HashedStylesheet id="leptos" options=options.clone() />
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
pub fn App() -> impl IntoView {
    provide_meta_context();
    provide_live_events();

    view! {
        <Title text="GPS Tag" />

        <Router>
            <main>
                <ConnectionWarning />
                <Routes fallback=|| "Page not found.".into_view()>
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
