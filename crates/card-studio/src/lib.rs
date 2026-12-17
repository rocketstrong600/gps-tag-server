pub mod api;
pub mod card_view;
pub mod schema;
#[cfg(feature = "ssr")]
pub mod storage;
pub mod studio;

#[cfg(feature = "standalone")]
pub mod standalone {
    use leptos::prelude::*;
    use leptos_meta::{provide_meta_context, MetaTags, Stylesheet, Title};

    use crate::studio::CardStudioWorkspace;

    pub fn shell(options: LeptosOptions) -> impl IntoView {
        view! {
            <!DOCTYPE html>
            <html lang="en">
                <head>
                    <meta charset="utf-8" />
                    <meta name="viewport" content="width=device-width, initial-scale=1" />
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
            <Title text="GPS Tag · Card Studio" />
            <main class="page-dashboard">
                <header class="page-header">
                    <div>
                        <p class="eyebrow">"Standalone Authoring Server"</p>
                        <h1 class="page-title">"GPS Tag · Card Studio"</h1>
                    </div>
                    <span class="badge-emerald">"Independent Mode"</span>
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
    leptos::mount::hydrate_body(standalone::StandaloneStudioApp);
}
