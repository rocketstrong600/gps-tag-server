//! A drawer that pulls out from the side of the screen over the current tab:
//! the leaderboard and the history ledger sit beside the card table instead of
//! taking a tab of their own. A handle on the screen edge opens it; tapping
//! the backdrop, Escape or the close button puts it away. Tap only, so the
//! handles never fight the fan, the tab swipe or the browser's back gesture.
use leptos::{html, prelude::*};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

#[component]
pub fn SideDrawer(side: Side, label: &'static str, children: ChildrenFn) -> impl IntoView {
    let dialog = NodeRef::<html::Dialog>::new();
    let open = RwSignal::new(false);
    let show = move |_| {
        #[cfg(feature = "hydrate")]
        if let Some(dialog) = dialog.get_untracked() {
            let _ = dialog.show_modal();
            open.set(true);
        }
    };
    let hide = move || {
        #[cfg(feature = "hydrate")]
        if let Some(dialog) = dialog.get_untracked() {
            dialog.close();
        }
    };
    let left = side == Side::Left;
    view! {
        <button type="button" class="drawer-handle" class:left=left class:right=!left
            aria-haspopup="dialog" aria-expanded=move || open.get().to_string() on:click=show>
            <span>{label}</span>
        </button>
        <dialog node_ref=dialog class="side-drawer" class:left=left class:right=!left aria-label=label
            on:close=move |_| open.set(false)
            // A click on the dialog itself, not its contents, is the backdrop.
            on:click=move |ev| {
                #[cfg(feature = "hydrate")]
                {
                    use wasm_bindgen::JsCast;
                    if ev.target().is_some_and(|t| t.has_type::<web_sys::HtmlDialogElement>()) {
                        hide();
                    }
                }
                #[cfg(not(feature = "hydrate"))]
                let _ = ev;
            }>
            // The content brings its own heading; the dialog is named by `label`.
            <header class="drawer-header">
                <button type="button" class="btn-ghost" aria-label=format!("Close {label}")
                    on:click=move |_| hide()>"✕"</button>
            </header>
            // Rendered only while open, so a closed drawer costs nothing.
            <div class="drawer-body">
                <Show when=move || open.get()>{children()}</Show>
            </div>
        </dialog>
    }
}
