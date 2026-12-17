pub mod assets_editor;
pub mod card_editor;
pub mod channels_editor;
pub mod template_editor;
pub mod upload;

use std::collections::BTreeMap;

use leptos::prelude::*;

use crate::{
    api::{
        studio_get_pack, studio_list_packs, StudioCreatePack, StudioDeletePack,
        StudioDuplicatePack,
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

#[component]
pub fn CardStudioWorkspace() -> impl IntoView {
    let selected_pack_id = RwSignal::new(Option::<String>::None);
    let active_tab = RwSignal::new(StudioTab::Gallery);
    let refresh_tick = RwSignal::new(0u64);

    // Pack create / duplicate / delete / zip import UI states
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

    Effect::new(move |_| {
        if let Some(Ok(created)) = create_pack.value().get() {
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

    let studio_dirty = RwSignal::new(false);
    let show_pack_browser = RwSignal::new(true);
    let selected_card_id = RwSignal::new(Option::<String>::None);
    let pending_tab = RwSignal::new(Option::<StudioTab>::None);
    let pending_pack = RwSignal::new(Option::<String>::None);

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

    let on_pack_saved = Callback::new(move |updated: LoadedPack| {
        let cur = selected_pack_id.get_untracked();
        if cur.is_none() || cur.as_deref() == Some(updated.manifest.pack.id.as_str()) {
            selected_pack_id.set(Some(updated.manifest.pack.id));
            studio_dirty.set(false);
            pending_tab.set(None);
            pending_pack.set(None);
        }
        refresh_tick.update(|n| *n += 1);
    });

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
            let url = if overwrite {
                "/api/packs/import?overwrite=true"
            } else {
                "/api/packs/import"
            };
            import_busy.set(true);
            import_err.set(None);
            import_ok.set(None);

            wasm_bindgen_futures::spawn_local(async move {
                match crate::studio::upload::upload_file_to_pack_endpoint(url, file).await
                {
                    Ok(imported) => {
                        let pid = imported.manifest.pack.id.clone();
                        let pname = imported.manifest.pack.name.clone();
                        // Reset overwrite flag after each import so it doesn't silently apply next time (R3).
                        import_overwrite.set(false);
                        studio_dirty.set(false);
                        selected_pack_id.set(Some(pid));
                        refresh_tick.update(|n| *n += 1);
                        import_ok.set(Some(format!("Imported pack '{pname}' cleanly.")));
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
        <div class="space-y-6">
            // 1. Pack Browser & Create / Import bar
            <section class="card space-y-4">
                <div class="flex flex-wrap items-center justify-between gap-3">
                    <div>
                        <p class="eyebrow">"packs_dir"</p>
                        <h2 class="mt-0.5 section-title">"Installed Card Packs"</h2>
                    </div>
                    <div class="flex flex-wrap items-center gap-2">
                        <button
                            type="button"
                            class="btn-ghost py-1.5 text-xs"
                            on:click=move |_| show_pack_browser.update(|v| *v = !*v)
                        >
                            {move || if show_pack_browser.get() { "Collapse List" } else { "Show Packs" }}
                        </button>
                        <button
                            type="button"
                            class="btn-primary w-auto py-1.5 text-xs"
                            on:click=move |_| {
                                show_pack_browser.set(true);
                                show_create.update(|v| *v = !*v);
                            }
                        >
                            {move || if show_create.get() { "Close" } else { "+ New Pack" }}
                        </button>

                        <label class="btn-secondary py-1.5 text-xs cursor-pointer">
                            {move || if import_busy.get() { "Importing..." } else { "Import .zip" }}
                            <input
                                type="file"
                                accept=".zip,application/zip"
                                disabled=import_busy
                                class="hidden"
                                on:change=trigger_zip_import
                            />
                        </label>

                        <label class="inline-flex items-center gap-1.5 text-xs text-slate-400 cursor-pointer">
                            <input
                                type="checkbox"
                                prop:checked=move || import_overwrite.get()
                                on:change=move |ev| import_overwrite.set(event_target_checked(&ev))
                            />
                            "Overwrite on import"
                        </label>
                    </div>
                </div>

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
                    <div class="card-subtle space-y-3">
                        <p class="field-label">"Create New Card Pack"</p>
                        <div class="grid grid-cols-1 gap-3 sm:grid-cols-4">
                            <label class="field-label">
                                "Pack ID"
                                <input
                                    type="text"
                                    placeholder="melbourne-cbd"
                                    class="input py-1.5 text-xs font-mono"
                                    prop:value=move || new_id.get()
                                    on:input=move |ev| new_id.set(event_target_value(&ev))
                                />
                            </label>
                            <label class="field-label">
                                "Display Name"
                                <input
                                    type="text"
                                    placeholder="Melbourne CBD Pack"
                                    class="input py-1.5 text-xs"
                                    prop:value=move || new_name.get()
                                    on:input=move |ev| new_name.set(event_target_value(&ev))
                                />
                            </label>
                            <label class="field-label">
                                "Author"
                                <input
                                    type="text"
                                    placeholder="Ethan"
                                    class="input py-1.5 text-xs"
                                    prop:value=move || new_author.get()
                                    on:input=move |ev| new_author.set(event_target_value(&ev))
                                />
                            </label>
                            <label class="field-label">
                                "Description"
                                <input
                                    type="text"
                                    placeholder="Custom challenges & curses"
                                    class="input py-1.5 text-xs"
                                    prop:value=move || new_desc.get()
                                    on:input=move |ev| new_desc.set(event_target_value(&ev))
                                />
                            </label>
                        </div>
                        <div class="flex justify-end">
                            <button
                                type="button"
                                disabled=create_pack.pending()
                                class="btn-primary w-auto py-1.5 text-xs"
                                on:click=move |_| {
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
                                {move || if create_pack.pending().get() { "Creating..." } else { "Create Pack" }}
                            </button>
                        </div>
                    </div>
                </Show>

                // Collapsible Duplicate Pack bar
                {move || dup_target.get().map(|src_id| {
                    let src_for_btn = src_id.clone();
                    view! {
                        <div class="card-subtle space-y-3">
                            <p class="field-label">{format!("Duplicate Pack '{src_id}'")}</p>
                            <div class="grid grid-cols-1 gap-3 sm:grid-cols-3 items-end">
                                <label class="field-label">
                                    "New Pack ID"
                                    <input
                                        type="text"
                                        placeholder="my-pack-copy"
                                        class="input py-1.5 text-xs font-mono"
                                        prop:value=move || dup_new_id.get()
                                        on:input=move |ev| dup_new_id.set(event_target_value(&ev))
                                    />
                                </label>
                                <label class="field-label">
                                    "New Display Name"
                                    <input
                                        type="text"
                                        placeholder="My Custom Pack"
                                        class="input py-1.5 text-xs"
                                        prop:value=move || dup_new_name.get()
                                        on:input=move |ev| dup_new_name.set(event_target_value(&ev))
                                    />
                                </label>
                                <div class="flex items-center gap-2 justify-end">
                                    <button
                                        type="button"
                                        class="btn-ghost py-1.5 text-xs"
                                        on:click=move |_| dup_target.set(None)
                                    >
                                        "Cancel"
                                    </button>
                                    <button
                                        type="button"
                                        disabled=duplicate_pack.pending()
                                        class="btn-secondary py-1.5 text-xs"
                                        on:click=move |_| {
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
                                        "Duplicate"
                                    </button>
                                </div>
                            </div>
                        </div>
                    }
                })}

                <Show when=move || show_pack_browser.get()>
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
                                                                "list-item-selected min-w-0 cursor-pointer flex-col items-stretch gap-2"
                                                            } else {
                                                                "list-item-interactive min-w-0 cursor-pointer flex-col items-stretch gap-2"
                                                            }
                                                        }
                                                        on:click=move |_| {
                                                            if selected_pack_id.get_untracked().as_deref()
                                                                == Some(pid_click.as_str())
                                                            {
                                                                return;
                                                            }
                                                            if studio_dirty.get_untracked() {
                                                                pending_pack.set(Some(pid_click.clone()));
                                                            } else {
                                                                selected_pack_id.set(Some(pid_click.clone()));
                                                            }
                                                        }
                                                    >
                                                        <div class="flex items-center justify-between gap-2">
                                                            <span class="truncate font-semibold text-slate-100">{p.name}</span>
                                                            <span class="badge-muted font-mono">{format!("v{}", p.version)}</span>
                                                        </div>
                                                        <p class="truncate text-xs text-slate-400">{p.description}</p>
                                                        <div class="flex flex-wrap items-center justify-between gap-2 pt-1">
                                                            <span class="meta-text">
                                                                {format!(
                                                                    "{} cards ({}C / {}X / {}P)",
                                                                    p.card_count, p.challenge_count, p.curse_count, p.powerup_count
                                                                )}
                                                            </span>
                                                            {if p.error_count == 0 {
                                                                view! { <span class="badge-emerald">"Valid"</span> }.into_any()
                                                            } else {
                                                                view! { <span class="badge-rose">{format!("{} err", p.error_count)}</span> }.into_any()
                                                            }}
                                                        </div>
                                                        <div
                                                            class="flex flex-wrap items-center gap-1.5 border-t border-slate-800/70 pt-2"
                                                            on:click=move |ev| ev.stop_propagation()
                                                        >
                                                            <a href=export_href class="btn-ghost py-0.5 text-[11px]">
                                                                "Export .zip"
                                                            </a>
                                                            <button
                                                                type="button"
                                                                class="btn-ghost py-0.5 text-[11px]"
                                                                on:click=move |_| {
                                                                    dup_new_id.set(format!("{}-copy", pid_dup));
                                                                    dup_new_name.set(format!("{} (Copy)", pname_dup));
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
                                                                            class="btn-danger-sm py-0.5 text-[11px]"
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
                                                                    }
                                                                    .into_any()
                                                                } else {
                                                                    let pd = pid_del.clone();
                                                                    view! {
                                                                        <button
                                                                            type="button"
                                                                            class="btn-danger-ghost py-0.5 text-[11px] ml-auto"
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
                            let validation = pack.validation.clone();
                            let pack_for_tabs = StoredValue::new(pack);

                            view! {
                                <div class="space-y-5">
                                    // Diagnostics banner (always visible across tabs)
                                    {(!validation.errors.is_empty()).then(|| view! {
                                        <div class="alert-error space-y-1">
                                            <p class="font-semibold">"Pack Validation Errors:"</p>
                                            {validation.errors.into_iter().map(|e| view! { <p class="text-xs">{format!("• {e}")}</p> }).collect_view()}
                                        </div>
                                    })}
                                    {(!validation.warnings.is_empty()).then(|| view! {
                                        <div class="alert-warning space-y-1">
                                            <p class="font-semibold">"Pack Warnings:"</p>
                                            {validation.warnings.into_iter().map(|w| view! { <p class="text-xs">{format!("• {w}")}</p> }).collect_view()}
                                        </div>
                                    })}

                                    // Unsaved changes guard banner
                                    {move || {
                                        let p_tab = pending_tab.get();
                                        let p_pack = pending_pack.get();
                                        (p_tab.is_some() || p_pack.is_some()).then(|| {
                                            view! {
                                                <div class="alert-warning flex flex-wrap items-center justify-between gap-2">
                                                    <span class="text-xs">
                                                        "You have unsaved changes in this tab. Save first, or discard them to switch."
                                                    </span>
                                                    <div class="flex items-center gap-2">
                                                        <button
                                                            type="button"
                                                            class="btn-ghost py-1 text-xs"
                                                            on:click=move |_| {
                                                                pending_tab.set(None);
                                                                pending_pack.set(None);
                                                            }
                                                        >
                                                            "Stay Here"
                                                        </button>
                                                        <button
                                                            type="button"
                                                            class="btn-danger-ghost py-1 text-xs"
                                                            on:click=move |_| {
                                                                studio_dirty.set(false);
                                                                if let Some(t) = pending_tab.get_untracked() {
                                                                    active_tab.set(t);
                                                                }
                                                                if let Some(pid) = pending_pack.get_untracked() {
                                                                    selected_pack_id.set(Some(pid));
                                                                }
                                                                pending_tab.set(None);
                                                                pending_pack.set(None);
                                                            }
                                                        >
                                                            "Discard & Switch"
                                                        </button>
                                                    </div>
                                                </div>
                                            }
                                        })
                                    }}

                                    // 5-Tab Navigation Bar (intrinsic-width flex scroller so mobile never overflows sideways, U1)
                                    <div class="flex items-center gap-1 overflow-x-auto rounded-xl border border-slate-800 bg-slate-950/80 p-1">
                                        {[
                                            (StudioTab::Gallery, "Gallery"),
                                            (StudioTab::Cards, "Cards"),
                                            (StudioTab::Templates, "Templates"),
                                            (StudioTab::Channels, "Channels & Meta"),
                                            (StudioTab::Assets, "Assets & Fonts"),
                                        ]
                                        .into_iter()
                                        .map(|(tab, label)| {
                                            view! {
                                                <button
                                                    type="button"
                                                    class=move || {
                                                        if active_tab.get() == tab {
                                                            "tab-active flex-1 whitespace-nowrap shrink-0"
                                                        } else {
                                                            "tab flex-1 whitespace-nowrap shrink-0"
                                                        }
                                                    }
                                                    on:click=move |_| {
                                                        if active_tab.get_untracked() == tab {
                                                            return;
                                                        }
                                                        if studio_dirty.get_untracked() {
                                                            pending_tab.set(Some(tab));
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
                                        let p = pack_for_tabs.get_value();
                                        match active_tab.get() {
                                            StudioTab::Gallery => {
                                                studio_dirty.set(false);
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
        </div>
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
                    <p class="eyebrow">"Proportional CardView Preview"</p>
                    <h3 class="mt-0.5 section-title">"Live Card Gallery"</h3>
                </div>

                <div class="flex flex-wrap items-center gap-3 text-xs">
                    <label class="flex items-center gap-2 text-slate-300">
                        <span class="meta-text">
                            {move || format!("Width: {}px", card_width_px.get())}
                        </span>
                        <input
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

                    <select
                        class="input mt-0 w-auto py-1 text-xs"
                        prop:value=move || kind_filter.get()
                        on:change=move |ev| kind_filter.set(event_target_value(&ev))
                    >
                        <option value="all">"All kinds"</option>
                        <option value="challenge">"Challenges"</option>
                        <option value="curse">"Curses"</option>
                        <option value="powerup">"Power-Ups"</option>
                    </select>

                    <button
                        type="button"
                        class=move || if flip_all.get() { "btn-secondary py-1 text-xs" } else { "btn-ghost" }
                        on:click=move |_| flip_all.update(|f| *f = !*f)
                    >
                        {move || if flip_all.get() { "Showing Backs" } else { "Flip All" }}
                    </button>

                    <button
                        type="button"
                        class=move || if show_guides.get() { "btn-secondary py-1 text-xs" } else { "btn-ghost" }
                        on:click=move |_| show_guides.update(|g| *g = !*g)
                    >
                        {move || if show_guides.get() { "Guides: ON" } else { "Region Guides" }}
                    </button>
                </div>
            </div>

            <PackFontsStyle pack_id=pack_id.clone() fonts=fonts.clone() />

            {if cards.is_empty() {
                view! { <p class="empty-state">"No cards in this pack yet — switch to the Cards tab to create one."</p> }.into_any()
            } else {
                view! {
                    <div class="flex flex-wrap gap-5">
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
                                    // Per-card sample variable map (U4) + diagnostic tile for missing templates!
                                    let mut vars = BTreeMap::new();
                                    vars.insert("current_time".to_string(), "14:35".to_string());
                                    for (vk, vspec) in &c.vars {
                                        if let Some(first) = vspec.pick.as_ref().and_then(|v| v.first()) {
                                            vars.insert(vk.clone(), first.clone());
                                        }
                                    }
                                    let w_style = width_style.clone();
                                    let meta_line = format!(
                                        "{} · R{} · ×{}",
                                        c.id, c.rarity, c.copies
                                    );
                                    let Some(tpl) = templates.get(&c.template).cloned() else {
                                        let missing_tpl = c.template.clone();
                                        let title = c.title.clone();
                                        return view! {
                                            <div class="space-y-2" style=w_style>
                                                <div class="alert-error flex aspect-[5/7] flex-col items-center justify-center text-center text-xs p-3 space-y-1">
                                                    <p class="font-semibold">{title}</p>
                                                    <p>{format!("Missing template '{missing_tpl}'")}</p>
                                                </div>
                                                <p class="truncate text-center meta-text">{meta_line}</p>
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
                                        <div class="space-y-2" style=w_style>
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
                                            <p class="truncate text-center meta-text">{meta_line}</p>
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
