//! A photo that fills the screen when it's tapped. It opens over the page
//! rather than as a page of its own, which a phone may offer no way back from.
use leptos::{html, portal::Portal, prelude::*};

#[component]
pub fn Photo(
    src: String,
    /// A smaller copy for its place on the page. `src` then only loads once it's opened.
    #[prop(optional, into)]
    small: Option<String>,
    /// Whose it is, such as "Their photo".
    alt: String,
    /// On the photo in its place on the page.
    class: &'static str,
    #[prop(optional)] lazy: bool,
) -> impl IntoView {
    let open = RwSignal::new(false);
    let full = StoredValue::new((src.clone(), alt.clone()));
    let src = small.unwrap_or(src);
    view! {
        // Not draggable, so a mouse can swipe whatever it's on by its photo.
        <button type="button" class=class aria-haspopup="dialog" aria-label=format!("{alt}: see it full screen")
            on:click=move |_| open.set(true)>
            <img src=src alt=alt.clone() loading=if lazy { "lazy" } else { "eager" } draggable="false" />
        </button>
        // Outside the card or list it's on, so neither gets its taps.
        <Show when=move || open.get()>
            <Portal>{full.with_value(|(src, alt)| view! { <FullScreen src=src.clone() alt=alt.clone() open=open /> })}</Portal>
        </Show>
    }
}

#[component]
fn FullScreen(src: String, alt: String, open: RwSignal<bool>) -> impl IntoView {
    let dialog = NodeRef::<html::Dialog>::new();
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        if let Some(dialog) = dialog.get() {
            let _ = dialog.show_modal();
        }
    });
    // Closed rather than just taken away, so the focus goes back to the photo.
    let close = move |_| {
        #[cfg(feature = "hydrate")]
        if let Some(dialog) = dialog.get_untracked() {
            dialog.close();
        }
    };
    view! {
        // A tap anywhere closes it, the button included.
        <dialog node_ref=dialog class="photo-view" aria-label=alt.clone()
            on:close=move |_| open.set(false) on:click=close>
            <img src=src alt=alt.clone() draggable="false" />
            <button type="button">"× Close"</button>
        </dialog>
    }
}
