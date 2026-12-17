pub mod assets_editor;
pub mod card_editor;
pub mod channels_editor;
mod controls;
pub mod template_editor;
pub mod upload;

use controls::{sample_vars, FlipButton};

use leptos::prelude::*;

use crate::{
    api::{
        studio_get_pack, studio_list_packs, StudioCreatePack, StudioDeletePack, StudioDuplicatePack,
    },
    card_view::{CardView, PackFontsStyle},
    schema::{CardKind, LoadedPack},
    studio::{
        assets_editor::PackAssetsAndFontsEditor, card_editor::PackCardEditor,
        channels_editor::PackMetaAndChannelsEditor, template_editor::PackTemplateEditor,
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum StudioTab {
    Gallery,
    Cards,
    Templates,
    Channels,
    Assets,
}

#[derive(Clone)]
enum Destination {
    Tab(StudioTab),
    Pack(String),
}

#[component]
pub fn CardStudioWorkspace() -> impl IntoView {
    let selected_pack_id = RwSignal::new(Option::<String>::None);
    let active_tab = RwSignal::new(StudioTab::Gallery);
    let refresh_tick = RwSignal::new(0u64);

    // Pack create / duplicate / delete / zip import UI states
    let studio_dirty = RwSignal::new(false);
    let show_pack_browser = RwSignal::new(false);
    let show_create = RwSignal::new(false);
    let new_id = RwSignal::new(String::new());
    let new_name = RwSignal::new(String::new());
    let new_author = RwSignal::new(String::new());
    let new_desc = RwSignal::new(String::new());

    let dup_target = RwSignal::new(Option::<String>::None);
    let dup_new_id = RwSignal::new(String::new());
    let dup_new_name = RwSignal::new(String::new());
    let confirm_delete_id = RwSignal::new(Option::<String>::None);

    let import_overwrite = RwSignal::new(false);
    let import_busy = RwSignal::new(false);
    let import_err = RwSignal::new(Option::<String>::None);
    let import_ok = RwSignal::new(Option::<String>::None);

    let create_pack = ServerAction::<StudioCreatePack>::new();
    let duplicate_pack = ServerAction::<StudioDuplicatePack>::new();
    let delete_pack = ServerAction::<StudioDeletePack>::new();

    let managing_pack = move || {
        import_busy.get()
            || create_pack.pending().get()
            || duplicate_pack.pending().get()
            || delete_pack.pending().get()
    };

    Effect::new(move |_| {
        if let Some(Ok(created)) = create_pack.value().get() {
            show_pack_browser.set(false);
            selected_pack_id.set(Some(created.manifest.pack.id));
            show_create.set(false);
            new_id.set(String::new());
            new_name.set(String::new());
            new_author.set(String::new());
            new_desc.set(String::new());
            refresh_tick.update(|n| *n += 1);
        }
    });

    Effect::new(move |_| {
        if let Some(Ok(duped)) = duplicate_pack.value().get() {
            show_pack_browser.set(false);
            selected_pack_id.set(Some(duped.manifest.pack.id));
            dup_target.set(None);
            dup_new_id.set(String::new());
            dup_new_name.set(String::new());
            refresh_tick.update(|n| *n += 1);
        }
    });

    Effect::new(move |_| {
        if matches!(delete_pack.value().get(), Some(Ok(()))) {
            if confirm_delete_id.get_untracked() == selected_pack_id.get_untracked() {
                selected_pack_id.set(None);
            }
            confirm_delete_id.set(None);
            refresh_tick.update(|n| *n += 1);
        }
    });

    let selected_card_id = RwSignal::new(Option::<String>::None);
    let pending = RwSignal::new(None::<Destination>);

    // Browser leave protection while unsaved edits exist (R3).
    #[cfg(feature = "hydrate")]
    {
        use wasm_bindgen::{closure::Closure, JsCast};
        struct LeaveGuard {
            cb: Closure<dyn FnMut(web_sys::Event)>,
        }
        impl Drop for LeaveGuard {
            fn drop(&mut self) {
                if let Some(w) = web_sys::window() {
                    let _ = w.remove_event_listener_with_callback(
                        "beforeunload",
                        self.cb.as_ref().unchecked_ref(),
                    );
                }
            }
        }
        let guard = StoredValue::new_local(Option::<LeaveGuard>::None);
        if let Some(w) = web_sys::window() {
            let cb = Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
                if studio_dirty.get_untracked() {
                    ev.prevent_default();
                }
            });
            let _ = w.add_event_listener_with_callback("beforeunload", cb.as_ref().unchecked_ref());
            guard.set_value(Some(LeaveGuard { cb }));
        }
        on_cleanup(move || guard.set_value(None));
    }

    let packs_list = Resource::new(move || refresh_tick.get(), |_| studio_list_packs());
    // Auto-select the first readable pack AFTER hydration inside an Effect (never write
    // signals inside the view closure, which causes SSR/client hydration mismatches, C1!).
    Effect::new(move |_| {
        if selected_pack_id.get_untracked().is_none() {
            if let Some(Ok(list)) = packs_list.get() {
                if let Some(first) = list
                    .iter()
                    .find(|p| p.version != "?")
                    .or_else(|| list.first())
                {
                    selected_pack_id.set(Some(first.id.clone()));
                }
            }
        }
    });
    let active_pack = Resource::new(
        move || (selected_pack_id.get(), refresh_tick.get()),
        |(pid, _)| async move {
            match pid {
                Some(id) => Some(studio_get_pack(id).await),
                None => None,
            }
        },
    );

    let trigger_zip_import = move |ev: leptos::ev::Event| {
        #[cfg(feature = "hydrate")]
        {
            use wasm_bindgen::JsCast;
            let Some(input) = ev
                .target()
                .and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok())
            else {
                return;
            };
            let Some(file) = input.files().and_then(|fl| fl.get(0)) else {
                return;
            };
            input.set_value("");
            if studio_dirty.get_untracked() {
                import_err.set(Some(
                    "Save or discard your unsaved edits in the current tab before importing a .zip pack."
                        .to_string(),
                ));
                return;
            }
            let overwrite = import_overwrite.get_untracked();
            import_overwrite.set(false);
            let url = if overwrite {
                "/api/packs/import?overwrite=true"
            } else {
                "/api/packs/import"
            };
            import_busy.set(true);
            import_err.set(None);
            import_ok.set(None);

            wasm_bindgen_futures::spawn_local(async move {
                match crate::studio::upload::upload_file_to_pack_endpoint(url, file).await {
                    Ok(imported) => {
                        let pid = imported.manifest.pack.id.clone();
                        let pname = imported.manifest.pack.name.clone();
                        studio_dirty.set(false);
                        selected_pack_id.set(Some(pid));
                        refresh_tick.update(|n| *n += 1);
                        import_ok.set(Some(format!("Imported ‘{pname}’.")));
                    }
                    Err(e) => import_err.set(Some(e)),
                }
                import_busy.set(false);
            });
        }
        #[cfg(not(feature = "hydrate"))]
        {
            let _ = ev;
        }
    };

    view! {
        <fieldset class="studio min-w-0 space-y-5" disabled=managing_pack>
            // 1. Pack Browser & Create / Import bar
            <section class="card space-y-4">
                <div class="flex flex-wrap items-center justify-between gap-3">
                    <div>
                        <p class="eyebrow">"Card pack"</p>
                        <h2 class="section-title">
                            <Transition fallback=|| "Loading packs…">
                                {move || {
                                    let Some(id) = selected_pack_id.get() else { return "Choose a pack".to_string() };
                                    packs_list.with(|list| {
                                        list.as_ref().and_then(|r| r.as_ref().ok())
                                            .and_then(|items| items.iter().find(|pack| pack.id == id))
                                            .map(|pack| pack.name.clone())
                                            .unwrap_or(id)
                                    })
                                }}
                            </Transition>
                        </h2>
                    </div>
                    <div class="flex flex-wrap items-center gap-2">
                        <button
                            type="button"
                            class="btn-ghost py-1.5 text-xs"
                            aria-expanded=move || show_pack_browser.get().to_string()
                            on:click=move |_| {
                                import_overwrite.set(false);
                                show_pack_browser.update(|v| *v = !*v);
                                show_create.set(false);
                                dup_target.set(None);
                                confirm_delete_id.set(None);
                            }
                        >
                            {move || if show_pack_browser.get() { "Close packs" } else { "Manage packs" }}
                        </button>
                    </div>
                </div>
                <Show when=move || show_pack_browser.get() || selected_pack_id.get().is_none()>
                    <div class="flex flex-wrap items-center gap-3">
                        <button
                            type="button"
                            class="btn-primary w-auto py-1.5 text-xs"
                            on:click=move |_| {
                                show_pack_browser.set(true);
                                dup_target.set(None);
                                show_create.update(|v| *v = !*v);
                            }
                        >
                            {move || if show_create.get() { "Close" } else { "+ New Pack" }}
                        </button>

                        <label class="btn-secondary focus-within:ring-2 focus-within:ring-cyan-400">
                            {move || if import_busy.get() { "Importing..." } else { "Import ZIP" }}
                            <input
                                type="file"
                                accept=".zip,application/zip"
                                disabled=import_busy
                                class="sr-only"
                                on:change=trigger_zip_import
                            />
                        </label>

                        <label class="inline-flex items-center gap-1.5 text-xs text-slate-400 cursor-pointer">
                            <input
                                type="checkbox"
                                prop:checked=move || import_overwrite.get()
                                on:change=move |ev| import_overwrite.set(event_target_checked(&ev))
                            />
                            "Replace an existing pack on import"
                        </label>
                    </div>
                </Show>

                {move || import_err.get().map(|e| view! { <div class="alert-error whitespace-pre-wrap text-xs">{e}</div> })}
                {move || import_ok.get().map(|m| view! { <div class="alert-success text-xs">{m}</div> })}
                {move || match create_pack.value().get() {
                    Some(Err(e)) => view! { <div class="alert-error">{format!("{e}")}</div> }.into_any(),
                    _ => ().into_any(),
                }}
                {move || match duplicate_pack.value().get() {
                    Some(Err(e)) => view! { <div class="alert-error">{format!("{e}")}</div> }.into_any(),
                    _ => ().into_any(),
                }}
                {move || match delete_pack.value().get() {
                    Some(Err(e)) => view! { <div class="alert-error">{format!("{e}")}</div> }.into_any(),
                    _ => ().into_any(),
                }}

                // Collapsible Create New Pack form
                <Show when=move || show_create.get()>
                    <form class="card-subtle space-y-3"
                        on:submit=move |ev| {
                            ev.prevent_default();
                            if studio_dirty.get_untracked() {
                                import_err.set(Some(
                                    "Save or discard your unsaved edits before creating a new pack."
                                        .to_string(),
                                ));
                                return;
                            }
                            import_err.set(None);
                            create_pack.dispatch(StudioCreatePack {
                                pack_id: new_id.get_untracked(),
                                name: new_name.get_untracked(),
                                author: new_author.get_untracked(),
                                description: new_desc.get_untracked(),
                            });
                        }
                    >
                        <p class="field-label">"Create a pack"</p>
                        <div class="form-grid">
                            <label class="field-label">
                                "Pack ID"
                                <input required maxlength="64" pattern="[a-z0-9_\\-]+" title="Use lowercase letters, numbers, underscores or hyphens."
                                    type="text"
                                    placeholder="melbourne-cbd"
                                    class="input font-mono"
                                    prop:value=move || new_id.get()
                                    on:input=move |ev| new_id.set(event_target_value(&ev))
                                />
                            </label>
                            <label class="field-label">
                                "Display name"
                                <input
                                    type="text"
                                    placeholder="Melbourne CBD Pack"
                                    class="input"
                                    prop:value=move || new_name.get()
                                    on:input=move |ev| new_name.set(event_target_value(&ev))
                                />
                            </label>
                            <label class="field-label">
                                "Author (optional)"
                                <input
                                    type="text"
                                    placeholder="e.g. Alex"
                                    class="input"
                                    prop:value=move || new_author.get()
                                    on:input=move |ev| new_author.set(event_target_value(&ev))
                                />
                            </label>
                            <label class="field-label">
                                "Description (optional)"
                                <input
                                    type="text"
                                    placeholder="Custom challenges & curses"
                                    class="input"
                                    prop:value=move || new_desc.get()
                                    on:input=move |ev| new_desc.set(event_target_value(&ev))
                                />
                            </label>
                        </div>
                        <div class="form-actions">
                            <button
                                type="submit"
                                disabled=create_pack.pending()
                                class="btn-primary w-auto py-1.5 text-xs"
                            >
                                {move || if create_pack.pending().get() { "Creating..." } else { "Create Pack" }}
                            </button>
                        </div>
                    </form>
                </Show>

                // Collapsible Duplicate pack bar
                {move || dup_target.get().map(|src_id| {
                    let src_for_btn = src_id.clone();
                    view! {
                        <form class="card-subtle space-y-3"
                            on:submit=move |ev| {
                                ev.prevent_default();
                                if studio_dirty.get_untracked() {
                                    import_err.set(Some(
                                        "Save or discard your unsaved edits before duplicating a pack."
                                            .to_string(),
                                    ));
                                    return;
                                }
                                import_err.set(None);
                                duplicate_pack.dispatch(StudioDuplicatePack {
                                    src_pack_id: src_for_btn.clone(),
                                    new_pack_id: dup_new_id.get_untracked(),
                                    new_name: dup_new_name.get_untracked(),
                                });
                            }
                        >
                            <p class="field-label">{format!("Duplicate pack '{src_id}'")}</p>
                            <div class="form-grid">
                                <label class="field-label">
                                    "Pack ID"
                                    <input required maxlength="64" pattern="[a-z0-9_\\-]+" title="Use lowercase letters, numbers, underscores or hyphens."
                                        type="text"
                                        placeholder="my-pack-copy"
                                        class="input font-mono"
                                        prop:value=move || dup_new_id.get()
                                        on:input=move |ev| dup_new_id.set(event_target_value(&ev))
                                    />
                                </label>
                                <label class="field-label">
                                    "Display name"
                                    <input
                                        type="text"
                                        placeholder="My Custom Pack"
                                        class="input"
                                        prop:value=move || dup_new_name.get()
                                        on:input=move |ev| dup_new_name.set(event_target_value(&ev))
                                    />
                                </label>
                                <div class="form-actions sm:col-span-2">
                                    <button
                                        type="button"
                                        class="btn-ghost py-1.5 text-xs"
                                        on:click=move |_| dup_target.set(None)
                                    >
                                        "Cancel"
                                    </button>
                                    <button
                                        type="submit"
                                        disabled=duplicate_pack.pending()
                                        class="btn-secondary py-1.5 text-xs"
                                    >
                                        "Duplicate"
                                    </button>
                                </div>
                            </div>
                        </form>
                    }
                })}

                <Show when=move || show_pack_browser.get() || selected_pack_id.get().is_none()>
                <Transition fallback=|| view! { <p class="loading-text">"Scanning packs..."</p> }>
                    {move || {
                        packs_list.get().map(|res| match res {
                            Ok(list) if list.is_empty() => view! {
                                <p class="empty-state">"No card packs found — create one or import a .zip above."</p>
                            }
                            .into_any(),
                            Ok(list) => {
                                view! {
                                    <div class="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3">
                                        {list
                                            .into_iter()
                                            .map(|p| {
                                                let pid = p.id.clone();
                                                let pid_click = p.id.clone();
                                                let pid_dup = p.id.clone();
                                                let pid_del = p.id.clone();
                                                let pid_del_chk = p.id.clone();
                                                let pid_del_go = p.id.clone();
                                                let pname_dup = p.name.clone();
                                                let export_href = format!("/api/packs/{}/export", p.id);

                                                view! {
                                                    <div
                                                        class=move || {
                                                            if selected_pack_id.get().as_deref() == Some(pid.as_str()) {
                                                                "panel-row-selected flex-col items-stretch gap-2"
                                                            } else {
                                                                "panel-row-interactive flex-col items-stretch gap-2"
                                                            }
                                                        }
                                                    >
                                                        <button type="button" class="min-w-0 space-y-2 cursor-pointer text-left"
                                                            aria-pressed={
                                                                let id = pid_click.clone();
                                                                move || (selected_pack_id.get().as_ref() == Some(&id)).to_string()
                                                            }
                                                            on:click=move |_| {
                                                                show_pack_browser.set(false);
                                                                show_create.set(false);
                                                                dup_target.set(None);
                                                                if selected_pack_id.get_untracked().as_deref()
                                                                    == Some(pid_click.as_str())
                                                                {
                                                                    return;
                                                                }
                                                                if studio_dirty.get_untracked() {
                                                                    pending.set(Some(Destination::Pack(pid_click.clone())));
                                                                } else {
                                                                    selected_pack_id.set(Some(pid_click.clone()));
                                                                }
                                                            }
                                                        >
                                                            <span class="flex items-center justify-between gap-2">
                                                                <span class="truncate font-semibold text-slate-100">{p.name}</span>
                                                                <span class="badge-muted font-mono">{format!("v{}", p.version)}</span>
                                                            </span>
                                                            <span class="block text-xs text-slate-400">{p.description}</span>
                                                            <span class="flex flex-wrap items-center justify-between gap-2 pt-1">
                                                                <span class="meta-text">
                                                                    {format!(
                                                                        "{} cards · {} challenges · {} curses · {} power-ups",
                                                                        p.card_count, p.challenge_count, p.curse_count, p.powerup_count
                                                                    )}
                                                                </span>
                                                                {if p.error_count == 0 {
                                                                    view! { <span class="badge-emerald">"Valid"</span> }.into_any()
                                                                } else {
                                                                    view! { <span class="badge-rose">{format!("{} errors", p.error_count)}</span> }.into_any()
                                                                }}
                                                            </span>
                                                        </button>
                                                        <div
                                                            class="flex flex-wrap items-center gap-1.5 border-t border-slate-800/70 pt-2"
                                                        >
                                                            <a href=export_href class="btn-ghost">
                                                                "Export saved ZIP"
                                                            </a>
                                                            <button
                                                                type="button"
                                                                class="btn-ghost"
                                                                on:click=move |_| {
                                                                    dup_new_id.set(format!("{}-copy", pid_dup));
                                                                    dup_new_name.set(format!("{} (Copy)", pname_dup));
                                                                    show_create.set(false);
                                                                    dup_target.set(Some(pid_dup.clone()));
                                                                }
                                                            >
                                                                "Duplicate"
                                                            </button>
                                                            {move || {
                                                                if confirm_delete_id.get().as_deref() == Some(pid_del_chk.as_str()) {
                                                                    let pd_go = pid_del_go.clone();
                                                                    view! {
                                                                        <button
                                                                            type="button"
                                                                            class="btn-danger-sm"
                                                                            on:click=move |_| {
                                                                                if studio_dirty.get_untracked() {
                                                                                    import_err.set(Some(
                                                                                        "Save or discard your unsaved edits before deleting a pack."
                                                                                            .to_string(),
                                                                                    ));
                                                                                    confirm_delete_id.set(None);
                                                                                    return;
                                                                                }
                                                                                import_err.set(None);
                                                                                delete_pack.dispatch(StudioDeletePack {
                                                                                    pack_id: pd_go.clone(),
                                                                                });
                                                                            }
                                                                        >
                                                                            "Confirm Delete"
                                                                        </button>
                                                                        <button type="button" class="btn-ghost" on:click=move |_| confirm_delete_id.set(None)>
                                                                            "Cancel"
                                                                        </button>
                                                                    }
                                                                    .into_any()
                                                                } else {
                                                                    let pd = pid_del.clone();
                                                                    view! {
                                                                        <button
                                                                            type="button"
                                                                            class="btn-danger-ghost ml-auto"
                                                                            on:click=move |_| confirm_delete_id.set(Some(pd.clone()))
                                                                        >
                                                                            "Delete"
                                                                        </button>
                                                                    }
                                                                    .into_any()
                                                                }
                                                            }}
                                                        </div>
                                                    </div>
                                                }
                                            })
                                            .collect_view()}
                                    </div>
                                }
                                .into_any()
                            }
                            Err(e) => view! {
                                <div class="alert-error">{format!("Could not list packs: {e}")}</div>
                            }
                            .into_any(),
                        })
                    }}
                </Transition>
                </Show>
            </section>

            // 2. Selected Pack 5-Tab Studio Workspace
            <Transition fallback=|| view! { <p class="loading-text">"Loading pack..."</p> }>
                {move || {
                    active_pack.get().flatten().map(|res| match res {
                        Ok(pack) => {
                            // Refresh summaries and diagnostics without replacing the open editor.
                            let pack_for_tabs = RwSignal::new(pack);
                            let on_pack_saved = Callback::new(move |updated: LoadedPack| {
                                pack_for_tabs.set(updated);
                                pending.set(None);
                                packs_list.refetch();
                            });

                            view! {
                                <div class="space-y-5">
                                    {move || pack_for_tabs.with(|pack| {
                                        let validation = &pack.validation;
                                        view! {
                                            {(!validation.errors.is_empty()).then(|| view! {
                                                <div role="alert" class="alert-error space-y-1">
                                                    <p class="font-semibold">"Pack errors"</p>
                                                    {validation.errors.iter().map(|e| view! { <p>{e.clone()}</p> }).collect_view()}
                                                </div>
                                            })}
                                            {(!validation.warnings.is_empty()).then(|| view! {
                                                <div class="alert-warning space-y-1">
                                                    <p class="font-semibold">"Pack warnings"</p>
                                                    {validation.warnings.iter().map(|w| view! { <p>{w.clone()}</p> }).collect_view()}
                                                </div>
                                            })}
                                        }
                                    })}

                                    // Unsaved changes guard banner
                                    {move || {
                                        pending.get().map(|_| {
                                            view! {
                                                <div role="alert" class="alert-warning flex flex-wrap items-center justify-between gap-2">
                                                    <span class="text-xs">
                                                        "You have unsaved changes in this tab. Save first, or discard them to switch."
                                                    </span>
                                                    <div class="flex items-center gap-2">
                                                        <button
                                                            type="button"
                                                            class="btn-ghost py-1 text-xs"
                                                            on:click=move |_| {
                                                                pending.set(None);
                                                            }
                                                        >
                                                            "Stay Here"
                                                        </button>
                                                        <button
                                                            type="button"
                                                            class="btn-danger-ghost py-1 text-xs"
                                                            on:click=move |_| {
                                                                studio_dirty.set(false);
                                                                match pending.get_untracked() {
                                                                    Some(Destination::Tab(tab)) => active_tab.set(tab),
                                                                    Some(Destination::Pack(pid)) => selected_pack_id.set(Some(pid)),
                                                                    None => {}
                                                                }
                                                                pending.set(None);
                                                            }
                                                        >
                                                            "Discard & Switch"
                                                        </button>
                                                    </div>
                                                </div>
                                            }
                                        })
                                    }}

                                    // Wrap onto a second row on small screens.
                                    <div class="flex flex-wrap items-center gap-1 rounded-xl border border-slate-800 bg-slate-950/80 p-1">
                                        {[
                                            (StudioTab::Gallery, "Gallery"),
                                            (StudioTab::Cards, "Cards"),
                                            (StudioTab::Templates, "Templates"),
                                            (StudioTab::Channels, "Channels & settings"),
                                            (StudioTab::Assets, "Assets & fonts"),
                                        ]
                                        .into_iter()
                                        .map(|(tab, label)| {
                                            view! {
                                                <button
                                                    type="button"
                                                    aria-pressed=move || (active_tab.get() == tab).to_string()
                                                        class=move || {
                                                        if active_tab.get() == tab {
                                                            "tab-active grow whitespace-nowrap"
                                                        } else {
                                                            "tab grow whitespace-nowrap"
                                                        }
                                                    }
                                                    on:click=move |_| {
                                                        if active_tab.get_untracked() == tab {
                                                            return;
                                                        }
                                                        if studio_dirty.get_untracked() {
                                                            pending.set(Some(Destination::Tab(tab)));
                                                        } else {
                                                            active_tab.set(tab);
                                                        }
                                                    }
                                                >
                                                    {label}
                                                    {move || {
                                                        (active_tab.get() == tab && studio_dirty.get())
                                                            .then(|| view! { <span class="ml-1 text-amber-300">"•"</span> })
                                                    }}
                                                </button>
                                            }
                                        })
                                        .collect_view()}
                                    </div>

                                    {move || {
                                        let p = pack_for_tabs.get_untracked();
                                        match active_tab.get() {
                                            StudioTab::Gallery => {
                                                view! { <PackGalleryTab pack=p /> }.into_any()
                                            }
                                            StudioTab::Cards => view! {
                                                <PackCardEditor
                                                    pack=p
                                                    on_saved=on_pack_saved
                                                    dirty=studio_dirty
                                                    selected_card_id=selected_card_id
                                                />
                                            }
                                            .into_any(),
                                            StudioTab::Templates => view! {
                                                <PackTemplateEditor pack=p on_saved=on_pack_saved dirty=studio_dirty />
                                            }
                                            .into_any(),
                                            StudioTab::Channels => view! {
                                                <PackMetaAndChannelsEditor pack=p on_saved=on_pack_saved dirty=studio_dirty />
                                            }
                                            .into_any(),
                                            StudioTab::Assets => view! {
                                                <PackAssetsAndFontsEditor pack=p on_saved=on_pack_saved dirty=studio_dirty />
                                            }
                                            .into_any(),
                                        }
                                    }}
                                </div>
                            }
                            .into_any()
                        }
                        Err(e) => view! {
                            <div class="alert-error">{format!("Could not load pack: {e}")}</div>
                        }
                        .into_any(),
                    })
                }}
            </Transition>
        </fieldset>
    }
}

#[component]
fn PackGalleryTab(pack: LoadedPack) -> impl IntoView {
    let card_width_px = RwSignal::new(220u32);
    let flip_all = RwSignal::new(false);
    let show_guides = RwSignal::new(false);
    let kind_filter = RwSignal::new("all".to_string());

    let pack_id = pack.manifest.pack.id.clone();
    let fonts = pack.manifest.fonts.clone();
    let channels = pack.manifest.effective_channels();
    let templates = pack.manifest.templates.clone();
    let cards = pack.cards;

    view! {
        <section class="card space-y-5">
            <div class="flex flex-wrap items-center justify-between gap-4">
                <div>
                    <h3 class="section-title">"Card gallery"</h3>
                </div>

                <div class="flex flex-wrap items-end gap-3 text-sm">
                    <label class="field-label">
                        <span>
                            {move || format!("Width: {}px", card_width_px.get())}
                        </span>
                        <input
                            class="block w-full"
                            type="range"
                            min="140"
                            max="360"
                            step="10"
                            prop:value=move || card_width_px.get().to_string()
                            on:input=move |ev| {
                                if let Ok(v) = event_target_value(&ev).parse::<u32>() {
                                    card_width_px.set(v);
                                }
                            }
                        />
                    </label>

                    <label class="field-label">
                        "Card type"
                        <select
                            class="input"
                            prop:value=move || kind_filter.get()
                            on:change=move |ev| kind_filter.set(event_target_value(&ev))
                        >
                            <option value="all">"All types"</option>
                            <option value="challenge">"Challenges"</option>
                            <option value="curse">"Curses"</option>
                            <option value="powerup">"Power-Ups"</option>
                        </select>
                    </label>

                    <FlipButton back=flip_all />
                    <label class="flex items-center gap-2 text-sm">
                        <input type="checkbox" prop:checked=show_guides
                            on:change=move |ev| show_guides.set(event_target_checked(&ev)) />
                        "Region guides"
                    </label>
                </div>
            </div>

            <PackFontsStyle pack_id=pack_id.clone() fonts=fonts.clone() />

            {if cards.is_empty() {
                view! { <p class="empty-state">"No cards in this pack yet — switch to the Cards tab to create one."</p> }.into_any()
            } else {
                view! {
                    <div class="flex flex-wrap justify-center gap-5 sm:justify-start">
                        {move || {
                            let kf = kind_filter.get();
                            let guides = show_guides.get();
                            let width_style = format!("width: {}px;", card_width_px.get());
                            let back_sig = flip_all.get();
                            cards
                                .iter()
                                .filter(|c| match kf.as_str() {
                                    "challenge" => c.kind == CardKind::Challenge,
                                    "curse" => c.kind == CardKind::Curse,
                                    "powerup" => c.kind == CardKind::Powerup,
                                    _ => true,
                                })
                                .map(|c| {
                                    let vars = sample_vars(c);
                                    let w_style = width_style.clone();
                                    let meta_line = format!("Rarity {} · ×{}", c.rarity, c.copies);
                                    let name = c.title.clone();
                                    let Some(tpl) = templates.get(&c.template).cloned() else {
                                        let missing_tpl = c.template.clone();
                                        let title = c.title.clone();
                                        return view! {
                                            <div class="min-w-0 max-w-full space-y-2" style=w_style>
                                                <div class="alert-error flex aspect-[5/7] flex-col items-center justify-center text-center text-xs p-3 space-y-1">
                                                    <p class="font-semibold">{title}</p>
                                                    <p>{format!("Missing template '{missing_tpl}'")}</p>
                                                </div>
                                                <p class="text-center meta-text">{meta_line}</p>
                                            </div>
                                        }
                                        .into_any();
                                    };
                                    let ch = c
                                        .channel
                                        .as_ref()
                                        .and_then(|k| channels.get(k))
                                        .cloned();
                                    let card = c.clone();
                                    let pid = pack_id.clone();
                                    let fnts = fonts.clone();

                                    view! {
                                        <div class="min-w-0 max-w-full space-y-2" style=w_style>
                                            {if back_sig {
                                                let back_signal = Signal::derive(|| true);
                                                view! {
                                                    <CardView
                                                        pack_id=pid
                                                        card=card
                                                        template=tpl
                                                        fonts=fnts
                                                        channel=ch
                                                        resolved_vars=vars
                                                        show_back=Some(back_signal)
                                                        show_region_guides=guides
                                                    />
                                                }
                                                .into_any()
                                            } else {
                                                view! {
                                                    <CardView
                                                        pack_id=pid
                                                        card=card
                                                        template=tpl
                                                        fonts=fnts
                                                        channel=ch
                                                        resolved_vars=vars
                                                        interactive_flip=true
                                                        show_region_guides=guides
                                                    />
                                                }
                                                .into_any()
                                            }}
                                            <div class="text-center">
                                                <p class="text-sm font-medium">{name}</p>
                                                <p class="meta-text">{meta_line}</p>
                                            </div>
                                        </div>
                                    }
                                    .into_any()
                                })
                                .collect_view()
                        }}
                    </div>
                }
                .into_any()
            }}
        </section>
    }
}
