//! Setup forms, and the changes in them that haven't been saved.
use std::collections::BTreeSet;

use leptos::prelude::*;

/// A field's value while the Gamemaster edits it. It takes a newly saved one
/// unless it differs from the last one saved, or sent, so an edit made while a
/// save is on its way stays.
pub struct Edit<T: Send + Sync + 'static> {
    pub value: RwSignal<T>,
    saved: Memo<T>,
    seen: StoredValue<T>,
}

impl<T: Send + Sync> Clone for Edit<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: Send + Sync> Copy for Edit<T> {}

impl<T: Clone + PartialEq + Send + Sync + 'static> Edit<T> {
    pub fn new(saved: impl Fn() -> T + Send + Sync + 'static) -> Self {
        let saved = Memo::new(move |_| saved());
        let first = saved.get_untracked();
        let this = Self { value: RwSignal::new(first.clone()), saved, seen: StoredValue::new(first) };
        Effect::new(move |_| {
            let next = saved.get();
            if this.value.with_untracked(|value| this.seen.with_value(|seen| value == seen)) {
                this.value.set(next.clone());
            }
            this.seen.set_value(next);
        });
        this
    }

    /// The form was sent with the field as it is now.
    pub fn sent(self) {
        self.seen.set_value(self.value.get_untracked());
    }

    /// What was sent wasn't saved, so it's an edit again.
    pub fn refused(self) {
        self.seen.set_value(self.saved.get_untracked());
    }
}

/// The names of forms with unsaved changes. The game page provides it, for
/// the start dialog.
#[derive(Clone, Copy)]
pub struct Unsaved(RwSignal<BTreeSet<String>>);

impl Unsaved {
    pub fn provide() {
        provide_context(Self(RwSignal::new(BTreeSet::new())));
    }

    /// Lists a form for as long as it's on the page with changes in it.
    pub fn track(form: String, changed: Memo<bool>) {
        let Self(forms) = expect_context();
        let name = form.clone();
        Effect::new(move |_| {
            forms.update(|forms| {
                if changed.get() {
                    forms.insert(name.clone());
                } else {
                    forms.remove(&name);
                }
            });
        });
        on_cleanup(move || {
            forms.try_update(|forms| forms.remove(&form));
        });
    }

    /// What starting the game now would leave out.
    pub fn warning() -> Option<String> {
        let Self(forms) = expect_context();
        forms.with(|forms| {
            (!forms.is_empty()).then(|| {
                let forms = forms.iter().map(String::as_str).collect::<Vec<_>>().join(", ");
                format!("Not saved: {forms}. Go back and save, or the game starts without those changes.")
            })
        })
    }
}

/// A form's submit button. It stands out while there's something to save, and
/// says so once there isn't.
#[component]
pub fn SaveButton(
    label: &'static str,
    changed: Memo<bool>,
    #[prop(into)] pending: Signal<bool>,
) -> impl IntoView {
    view! {
        <button type="submit" disabled=move || pending.get() || !changed.get()
            class=move || if changed.get() { "btn-primary w-auto py-1.5 text-xs" } else { "btn-secondary py-1.5 text-xs" }>
            {move || if pending.get() { "Saving…" } else if changed.get() { label } else { "Saved" }}
        </button>
    }
}
