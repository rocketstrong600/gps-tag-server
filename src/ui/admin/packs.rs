use card_studio::studio::CardStudioWorkspace;
use leptos::prelude::*;
use leptos_router::components::A;

use crate::{
    api::{
        auth::{AdminLogin, AdminLogout},
        games::get_admin_home,
    },
    models::AdminHomeState,
    ui::{
        admin::{AdminHeader, AdminLoginCard},
        events::use_live_events,
    },
};

#[component]
pub fn AdminPacksPage() -> impl IntoView {
    let login = ServerAction::<AdminLogin>::new();
    let logout = ServerAction::<AdminLogout>::new();
    let live = use_live_events();

    Effect::new(move |_| {
        if login.version().get() + logout.version().get() > 0 {
            live.reconnect();
        }
    });

    let auth_state = Resource::new(
        move || (login.version().get(), logout.version().get()),
        |_| get_admin_home(),
    );

    view! {
        <div class="page-dashboard">
            <Suspense fallback=|| view! { <p class="loading-text">"Loading Card Studio..."</p> }>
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
                                <AdminHeader logout=logout />
                                <div class="flex flex-wrap items-center justify-between gap-2">
                                    <A href="/admin" attr:class="btn-ghost">
                                        "← Back to Games"
                                    </A>
                                    <span class="badge-cyan">"Card Studio"</span>
                                </div>
                                <CardStudioWorkspace />
                            </div>
                        }
                        .into_any(),
                        Err(e) => view! {
                            <div class="alert-error">{format!("Error: {e}")}</div>
                        }
                        .into_any(),
                    })
                }}
            </Suspense>
        </div>
    }
}
