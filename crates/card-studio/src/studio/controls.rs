//! Controls shared by the pack editors. Drafts stay mounted when a save completes.
use std::collections::BTreeMap;

use flow::ui::failure;
use leptos::prelude::*;

use crate::{
    api::StudioSavePackManifest,
    schema::{CardDef, Choice, LoadedPack, PackManifest},
};

/// A `<select>`'s options for something packs say in one word.
pub(super) fn options<T: Choice>(choices: &[T]) -> impl IntoView + use<T> {
    choices.iter().map(|choice| view! { <option value=choice.id()>{choice.label()}</option> }).collect_view()
}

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
    let form = NodeRef::<leptos::html::Form>::new();
    // The browser refuses to submit while a field is invalid, and its message can sit
    // off screen in a collapsed section, so list the fields here too.
    let invalid = RwSignal::new(Vec::<String>::new());
    view! {
        <form
            id="studio-save"
            class="studio-toolbar"
            node_ref=form
            on:submit=move |ev| {
                ev.prevent_default();
                invalid.set(Vec::new());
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
                    <button type="submit" class="btn-primary w-auto" disabled=disabled
                        on:click=move |_| invalid.set(invalid_fields(form))>{label}</button>
                </div>
            </div>
            {move || {
                let fields = invalid.get();
                (!fields.is_empty()).then(|| view! {
                    <div role="alert" class="alert-warning text-xs">
                        <p>"Can't save yet. Fix these fields:"</p>
                        <ul class="list-disc pl-5">
                            {fields.into_iter().map(|f| view! { <li>{f}</li> }).collect_view()}
                        </ul>
                    </div>
                })
            }}
            {failure(result)}
        </form>
    }
}

/// "Label: browser message" for each control of `form` that fails validation.
#[cfg(feature = "hydrate")]
fn invalid_fields(form: NodeRef<leptos::html::Form>) -> Vec<String> {
    use wasm_bindgen::JsValue;
    let Some(form) = form.get_untracked() else {
        return Vec::new();
    };
    let prop = |target: &JsValue, name: &str| {
        js_sys::Reflect::get(target, &JsValue::from_str(name)).unwrap_or(JsValue::UNDEFINED)
    };
    let controls = form.elements();
    (0..controls.length())
        .filter_map(|i| controls.item(i))
        .filter(|el| {
            prop(el, "willValidate").as_bool() == Some(true)
                && prop(&prop(el, "validity"), "valid").as_bool() == Some(false)
        })
        .map(|el| {
            let message = prop(&el, "validationMessage").as_string().unwrap_or_default();
            let label = el
                .get_attribute("aria-label")
                .or_else(|| {
                    el.closest("label, .field-label")
                        .ok()
                        .flatten()
                        .and_then(|l| l.first_child())
                        .and_then(|n| n.text_content())
                })
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "A field".to_string());
            format!("{label}: {message}")
        })
        .collect()
}

#[cfg(not(feature = "hydrate"))]
fn invalid_fields(_form: NodeRef<leptos::html::Form>) -> Vec<String> {
    Vec::new()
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
