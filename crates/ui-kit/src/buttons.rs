//! Buttons that act on the game: a switch, and one that asks first.
use leptos::{html, prelude::*};

/// Something that's on or off. It shows the state it's given; the host makes
/// the change and passes the new state back.
#[component]
pub fn Switch(
    /// What it switches, for screen readers. The row beside it shows the name.
    label: String,
    on: bool,
    #[prop(into)] disabled: Signal<bool>,
    /// Called with the state asked for.
    #[prop(into)]
    on_toggle: Callback<bool>,
) -> impl IntoView {
    view! {
        <button type="button" role="switch" class="switch" aria-checked=on.to_string() aria-label=label
            disabled=disabled on:click=move |_| on_toggle.run(!on)></button>
    }
}

/// A button that asks before it acts: pressing it opens a dialog that says
/// what will happen, and only the button in there goes ahead.
#[component]
pub fn Confirm(
    /// On the page's button.
    #[prop(into)]
    label: Signal<String>,
    /// What the page's button is called when its label is only a symbol.
    #[prop(optional, into)]
    called: Option<String>,
    /// The page button's class.
    #[prop(default = "btn-danger-ghost")]
    class: &'static str,
    /// The question, as the dialog's heading.
    title: String,
    /// What going ahead does.
    #[prop(into)]
    text: String,
    /// On the button that goes ahead.
    action: &'static str,
    /// Something that can be undone gets the plain button, not the red one.
    #[prop(optional)]
    safe: bool,
    #[prop(into)] disabled: Signal<bool>,
    #[prop(into)] on_confirm: Callback<()>,
    /// More to weigh up, under the text. Made afresh each time it opens.
    #[prop(optional, into)]
    details: ViewFn,
) -> impl IntoView {
    let dialog = NodeRef::<html::Dialog>::new();
    let name = title.clone();
    let open = RwSignal::new(false);
    let show = move |_| {
        open.set(true);
        #[cfg(feature = "hydrate")]
        if let Some(dialog) = dialog.get_untracked() {
            let _ = dialog.show_modal();
        }
    };
    let hide = move || {
        #[cfg(feature = "hydrate")]
        if let Some(dialog) = dialog.get_untracked() {
            dialog.close();
        }
    };
    view! {
        <button type="button" class=class aria-label=called aria-haspopup="dialog" disabled=disabled on:click=show>{label}</button>
        <dialog node_ref=dialog class="confirm" aria-label=name on:close=move |_| open.set(false)>
            <h2 class="section-title">{title}</h2>
            <p class="text-sm text-slate-300">{text}</p>
            <Show when=move || open.get()>{details.run()}</Show>
            <div class="form-actions">
                // First, so a stray Enter backs out.
                <button type="button" class="btn-secondary" on:click=move |_| hide()>"Cancel"</button>
                <button type="button" class=if safe { "btn-success" } else { "btn-danger" } disabled=disabled
                    on:click=move |_| {
                        hide();
                        on_confirm.run(());
                    }>{action}</button>
            </div>
        </dialog>
    }
}
