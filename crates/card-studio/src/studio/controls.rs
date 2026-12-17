//! Controls shared by the pack editors. Drafts stay mounted when a save completes.
use std::collections::BTreeMap;

use leptos::prelude::*;

use crate::{
    api::StudioSavePackManifest,
    schema::{CardDef, LoadedPack, PackManifest},
};

pub(super) fn sample_vars(card: &CardDef) -> BTreeMap<String, String> {
    let mut vars = BTreeMap::from([("current_time".to_string(), "14:35".to_string())]);
    for (name, spec) in &card.vars {
        if let Some(first) = spec.pick.as_ref().and_then(|pool| pool.first()) {
            vars.insert(name.clone(), first.clone());
        }
    }
    vars
}

#[component]
pub(super) fn FlipButton(back: RwSignal<bool>) -> impl IntoView {
    view! {
        <button type="button" class="btn-ghost" on:click=move |_| back.update(|b| *b = !*b)>
            {move || if back.get() { "Show front" } else { "Show back" }}
        </button>
    }
}

#[component]
pub(super) fn EditorToolbar(
    label: &'static str,
    dirty: RwSignal<bool>,
    pending: Memo<bool>,
    result: leptos::reactive::signal::MappedSignal<Option<Result<LoadedPack, ServerFnError>>>,
    save: Callback<()>,
    #[prop(optional)] blocked: Option<Signal<bool>>,
    #[prop(default = false)] preview: bool,
) -> impl IntoView {
    let disabled = move || pending.get() || blocked.is_some_and(|b| b.get());
    view! {
        <form
            id="studio-save"
            class="studio-toolbar"
            on:submit=move |ev| {
                ev.prevent_default();
                if !disabled() { save.run(()); }
            }
        >
            <div class="flex flex-wrap items-center justify-between gap-2">
                <p role="status" class="text-sm">
                    {move || if pending.get() {
                        "Saving…"
                    } else if dirty.get() {
                        "Unsaved changes"
                    } else {
                        result.with(|r| match r {
                            Some(Ok(pack)) if !pack.validation.errors.is_empty() => "Saved with errors",
                            Some(Ok(_)) => "Saved",
                            _ => "",
                        })
                    }}
                </p>
                <div class="form-actions ml-auto">
                    {preview.then(|| view! {
                        <a href="#studio-preview" class="btn-ghost lg:hidden">"Preview"</a>
                    })}
                    <button type="submit" class="btn-primary w-auto" disabled=disabled>{label}</button>
                </div>
            </div>
            {move || result.with(|r| match r {
                Some(Err(e)) => Some(view! { <p role="alert" class="alert-error">{e.to_string()}</p> }),
                _ => None,
            })}
        </form>
    }
}

#[component]
pub(super) fn ColorField(
    label: &'static str,
    color: Signal<String>,
    change: Callback<String>,
) -> impl IntoView {
    view! {
        <div class="flex items-end gap-2">
            <label class="field-label">
                {label}
                <input type="text" form="studio-save" class="input font-mono" required
                    prop:value=color on:input=move |ev| change.run(event_target_value(&ev)) />
            </label>
            <label>
                <span class="sr-only">{format!("Choose {label}")}</span>
                <input type="color" class="block h-11 w-11 cursor-pointer rounded-lg border border-slate-700 bg-slate-950 p-1"
                    prop:value=color on:input=move |ev| change.run(event_target_value(&ev)) />
            </label>
        </div>
    }
}

#[derive(Clone, Copy)]
pub(super) struct ManifestDraft {
    pub value: RwSignal<PackManifest>,
    pub action: ServerAction<StudioSavePackManifest>,
    pub save: Callback<()>,
}

impl ManifestDraft {
    pub fn new(pack: &LoadedPack, dirty: RwSignal<bool>, on_saved: Callback<LoadedPack>) -> Self {
        let original = StoredValue::new(pack.manifest.clone());
        let revision = StoredValue::new(pack.revision.clone());
        let value = RwSignal::new(pack.manifest.clone());
        let action = ServerAction::<StudioSavePackManifest>::new();
        Effect::new(move |_| {
            dirty.set(value.with(|draft| original.with_value(|saved| draft != saved)));
        });
        Effect::new(move |_| {
            if let Some(Ok(updated)) = action.value().get() {
                original.set_value(updated.manifest.clone());
                revision.set_value(updated.revision.clone());
                value.set(updated.manifest.clone());
                dirty.set(false);
                on_saved.run(updated);
            }
        });
        let save = Callback::new(move |()| {
            action.dispatch(StudioSavePackManifest {
                manifest: value.get_untracked(),
                expected_rev: Some(revision.get_value()),
            });
        });
        Self {
            value,
            action,
            save,
        }
    }
}
