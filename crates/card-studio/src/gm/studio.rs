//! Card Studio on a page of its own, once the Gamemaster has signed in.
use flow::{
    api::{
        auth::{AdminLogin, AdminLogout},
        games::get_admin_home,
    },
    live::use_live_events,
    model::AdminHomeState,
    ui::{AdminHeader, AdminLoginCard},
};
use leptos::prelude::*;
use ui_kit::error_note;

use crate::studio::CardStudioWorkspace;

/// Card Studio (`/admin/packs`), which the panel for a game's packs links to.
#[component]
pub fn AdminPacksPage() -> impl IntoView {
    let login = ServerAction::<AdminLogin>::new();
    let logout = ServerAction::<AdminLogout>::new();
    let live = use_live_events();

    live.watch_auth(login.value(), |success| *success);
    live.watch_auth(logout.value(), |_| true);

    let auth_state = Resource::new(
        move || (login.version().get(), logout.version().get()),
        |_| get_admin_home(),
    );

    view! {
        <div class="page-dashboard max-w-7xl">
            <Suspense fallback=|| view! { <p class="loading-text">"Loading Card Studio…"</p> }>
                {move || {
                    auth_state.get().map(|res| match res {
                        Ok(AdminHomeState::Unauthorized) => view! {
                            <div class="mx-auto max-w-md">
                                <AdminLoginCard login=login />
                            </div>
                        }
                        .into_any(),
                        Ok(AdminHomeState::Authorized { .. }) => view! {
                            <div class="space-y-6">
                                <AdminHeader logout=logout title="Card Studio">
                                    // Let the browser run the workspace's unsaved changes guard.
                                    <a href="/admin" rel="external" class="btn-ghost">"← Back to games"</a>
                                </AdminHeader>
                                <CardStudioWorkspace />
                            </div>
                        }
                        .into_any(),
                        Err(e) => error_note(&e),
                    })
                }}
            </Suspense>
        </div>
    }
}
