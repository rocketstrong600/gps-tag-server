use leptos::prelude::*;

use crate::{
    api::{StudioDeletePackAsset, StudioSavePackManifest},
    card_view::resolve_asset_url,
    schema::{LoadedPack, PackFontDef},
};

fn is_font_asset(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".woff2")
        || lower.ends_with(".woff")
        || lower.ends_with(".ttf")
        || lower.ends_with(".otf")
}

#[component]
pub fn PackAssetsAndFontsEditor(
    pack: LoadedPack,
    on_saved: Callback<LoadedPack>,
    dirty: RwSignal<bool>,
) -> impl IntoView {
    let pack_id = pack.manifest.pack.id.clone();
    let initial_manifest = StoredValue::new(pack.manifest.clone());
    let pack_rev = RwSignal::new(pack.revision.clone());
    let manifest_sig = RwSignal::new(pack.manifest.clone());
    let assets_sig = RwSignal::new(pack.assets.clone());

    let save_manifest = ServerAction::<StudioSavePackManifest>::new();
    let delete_asset = ServerAction::<StudioDeletePackAsset>::new();

    let upload_busy = RwSignal::new(false);
    let upload_err = RwSignal::new(Option::<String>::None);
    let upload_ok = RwSignal::new(Option::<String>::None);

    // Register font form
    let new_font_key = RwSignal::new(String::new());
    let new_font_file = RwSignal::new(String::new());
    let new_font_weight = RwSignal::new("400".to_string());
    let new_font_style = RwSignal::new("normal".to_string());

    Effect::new(move |_| {
        dirty.set(manifest_sig.get() != initial_manifest.get_value());
    });

    Effect::new(move |_| {
        if let Some(Ok(updated)) = save_manifest.value().get() {
            initial_manifest.set_value(updated.manifest.clone());
            pack_rev.set(updated.revision.clone());
            manifest_sig.set(updated.manifest.clone());
            assets_sig.set(updated.assets.clone());
            dirty.set(false);
            upload_ok.set(Some("Saved [fonts] to pack.toml.".to_string()));
            on_saved.run(updated);
        }
    });

    Effect::new(move |_| {
        if let Some(Ok(updated)) = delete_asset.value().get() {
            // Merge assets list only so unsaved [fonts] manifest edits aren't overwritten (B9).
            assets_sig.set(updated.assets.clone());
            upload_ok.set(Some("Deleted asset.".to_string()));
            if !dirty.get_untracked() {
                on_saved.run(updated);
            }
        }
    });

    let pid_img = pack_id.clone();
    let pid_font = pack_id.clone();

    let trigger_upload =
        move |ev: leptos::ev::Event, subdir: Option<&'static str>, pid: String| {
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
            let fname = file.name();
            input.set_value("");

            let url = match subdir {
                Some(sub) => format!("/api/packs/{pid}/assets?subdir={sub}"),
                None => format!("/api/packs/{pid}/assets"),
            };

            upload_busy.set(true);
            upload_err.set(None);
            upload_ok.set(None);

            wasm_bindgen_futures::spawn_local(async move {
                match crate::studio::upload::upload_file_to_pack_endpoint(&url, file)
                    .await
                {
                    Ok(updated) => {
                        // Merge only the assets list so unsaved [fonts] edits aren't discarded (B9).
                        assets_sig.set(updated.assets.clone());
                        upload_ok.set(Some(format!("Uploaded '{fname}' cleanly.")));
                        if !dirty.get_untracked() {
                            on_saved.run(updated);
                        }
                    }
                    Err(e) => upload_err.set(Some(e)),
                }
                upload_busy.set(false);
            });
        }
        #[cfg(not(feature = "hydrate"))]
        {
            let _ = (ev, subdir, pid);
        }
    };

    view! {
        <div class="space-y-6">
            {move || upload_err.get().map(|e| view! { <div class="alert-error">{e}</div> })}
            {move || upload_ok.get().map(|m| view! { <div class="alert-success">{m}</div> })}
            {move || match save_manifest.value().get() {
                Some(Err(e)) => view! { <div class="alert-error">{format!("{e}")}</div> }.into_any(),
                _ => ().into_any(),
            }}
            {move || match delete_asset.value().get() {
                Some(Err(e)) => view! { <div class="alert-error">{format!("{e}")}</div> }.into_any(),
                _ => ().into_any(),
            }}

            // 1. Upload Card Artwork & Fonts
            <section class="card space-y-4">
                <div>
                    <p class="eyebrow">"packs/<id>/assets/"</p>
                    <h3 class="mt-0.5 section-title">"Upload Artwork & Fonts"</h3>
                    <p class="section-subtitle">
                        "Shared front/back card artwork (.png, .jpg, .webp, .svg) and pack-bundled webfonts (.woff2, .woff, .ttf, .otf)."
                    </p>
                </div>

                <div class="grid grid-cols-1 gap-4 sm:grid-cols-2">
                    <label class="upload-zone">
                        <span class="font-semibold text-slate-200">"Upload Card Artwork"</span>
                        <span class="meta-text">"PNG / JPG / WebP / SVG · max 8 MiB"</span>
                        <input
                            type="file"
                            accept=".png,.jpg,.jpeg,.webp,.svg,image/*"
                            disabled=upload_busy
                            class="hidden"
                            on:change=move |ev| trigger_upload(ev, None, pid_img.clone())
                        />
                    </label>

                    <label class="upload-zone">
                        <span class="font-semibold text-slate-200">"Upload Custom Font"</span>
                        <span class="meta-text">"WOFF2 / WOFF / TTF / OTF → assets/fonts/"</span>
                        <input
                            type="file"
                            accept=".woff2,.woff,.ttf,.otf"
                            disabled=upload_busy
                            class="hidden"
                            on:change=move |ev| trigger_upload(ev, Some("fonts"), pid_font.clone())
                        />
                    </label>
                </div>
            </section>

            // 2. Artwork gallery
            <section class="card space-y-4">
                <div class="flex items-center justify-between gap-2">
                    <h3 class="section-title">"Pack Artwork Files"</h3>
                    <span class="meta-text">
                        {move || {
                            let n = assets_sig.get().iter().filter(|a| !is_font_asset(a)).count();
                            format!("{n} images")
                        }}
                    </span>
                </div>

                {move || {
                    let images: Vec<String> = assets_sig
                        .get()
                        .into_iter()
                        .filter(|a| !is_font_asset(a))
                        .collect();
                    if images.is_empty() {
                        view! { <p class="empty-state">"No image assets uploaded yet."</p> }.into_any()
                    } else {
                        let pid = pack_id.clone();
                        view! {
                            <div class="grid grid-cols-2 gap-4 sm:grid-cols-3 lg:grid-cols-5">
                                {images
                                    .into_iter()
                                    .map(|rel| {
                                        let url = resolve_asset_url(&pid, &rel, None);
                                        let pid_del = pid.clone();
                                        let rel_del = rel.clone();
                                        view! {
                                            <div class="card-subtle p-2.5 space-y-2">
                                                <div class="aspect-[5/7] w-full overflow-hidden rounded-lg border border-slate-800 bg-slate-950">
                                                    <img
                                                        src=url
                                                        alt=rel.clone()
                                                        class="h-full w-full object-cover"
                                                    />
                                                </div>
                                                <p class="truncate font-mono text-[11px] text-slate-300" title=rel.clone()>
                                                    {rel.clone()}
                                                </p>
                                                <button
                                                    type="button"
                                                    disabled=delete_asset.pending()
                                                    class="btn-danger-ghost w-full py-1 text-xs"
                                                    on:click=move |_| {
                                                        delete_asset.dispatch(StudioDeletePackAsset {
                                                            pack_id: pid_del.clone(),
                                                            rel_path: rel_del.clone(),
                                                        });
                                                    }
                                                >
                                                    "Delete"
                                                </button>
                                            </div>
                                        }
                                    })
                                    .collect_view()}
                            </div>
                        }
                        .into_any()
                    }
                }}
            </section>

            // 3. Registered Webfonts ([fonts])
            <section class="card space-y-4">
                <div class="flex flex-wrap items-center justify-between gap-2">
                    <div>
                        <p class="eyebrow">"pack.toml · [fonts]"</p>
                        <h3 class="mt-0.5 section-title">"Pack Webfonts"</h3>
                        <p class="section-subtitle">
                            "Register uploaded font files under keys (e.g. display, body) so templates can reference them."
                        </p>
                    </div>
                    <button
                        type="button"
                        disabled=save_manifest.pending()
                        class="btn-primary w-auto"
                        on:click=move |_| {
                            save_manifest.dispatch(StudioSavePackManifest {
                                manifest: manifest_sig.get_untracked(),
                                expected_rev: Some(pack_rev.get_untracked()),
                            });
                        }
                    >
                        {move || if save_manifest.pending().get() { "Saving..." } else { "Save [fonts]" }}
                    </button>
                </div>

                {move || {
                    let font_entries: Vec<(String, PackFontDef)> = manifest_sig
                        .get()
                        .fonts
                        .into_iter()
                        .collect();
                    if font_entries.is_empty() {
                        view! {
                            <p class="empty-state">
                                "No custom fonts registered (built-in sans, serif, and mono are always available)."
                            </p>
                        }
                        .into_any()
                    } else {
                        view! {
                            <div class="space-y-2">
                                {font_entries
                                    .into_iter()
                                    .map(|(fk, fdef)| {
                                        let fk_del = fk.clone();
                                        view! {
                                            <div class="list-item">
                                                <div class="min-w-0">
                                                    <div class="flex items-center gap-2">
                                                        <code class="font-mono text-sm font-semibold text-cyan-300">{fk}</code>
                                                        <span class="badge-muted">{format!("w{} · {}", fdef.weight, fdef.style)}</span>
                                                    </div>
                                                    <p class="truncate meta-text">{fdef.file}</p>
                                                </div>
                                                <button
                                                    type="button"
                                                    class="btn-danger-ghost py-1 text-xs"
                                                    on:click=move |_| {
                                                        manifest_sig.update(|m| {
                                                            m.fonts.remove(&fk_del);
                                                        });
                                                    }
                                                >
                                                    "Remove"
                                                </button>
                                            </div>
                                        }
                                    })
                                    .collect_view()}
                            </div>
                        }
                        .into_any()
                    }
                }}

                <div class="divider pt-4 space-y-3">
                    <p class="field-label">"Register Uploaded Font File"</p>
                    <div class="grid grid-cols-1 gap-3 sm:grid-cols-12 items-end">
                        <label class="field-label sm:col-span-3">
                            "Font Key"
                            <input
                                type="text"
                                placeholder="e.g. display"
                                class="input py-2 text-xs font-mono"
                                prop:value=move || new_font_key.get()
                                on:input=move |ev| new_font_key.set(event_target_value(&ev))
                            />
                        </label>
                        <label class="field-label sm:col-span-4">
                            "Font Asset"
                            <select
                                class="input py-2 text-xs font-mono"
                                prop:value=move || new_font_file.get()
                                on:change=move |ev| new_font_file.set(event_target_value(&ev))
                            >
                                <option value="">"— select uploaded font —"</option>
                                {move || {
                                    assets_sig
                                        .get()
                                        .into_iter()
                                        .filter(|a| is_font_asset(a))
                                        .map(|f| {
                                            let f_lbl = f.clone();
                                            view! { <option value=f>{f_lbl}</option> }
                                        })
                                        .collect_view()
                                }}
                            </select>
                        </label>
                        <label class="field-label sm:col-span-2">
                            "Weight"
                            <input
                                type="text"
                                class="input py-2 text-xs font-mono"
                                prop:value=move || new_font_weight.get()
                                on:input=move |ev| new_font_weight.set(event_target_value(&ev))
                            />
                        </label>
                        <label class="field-label sm:col-span-1">
                            "Style"
                            <select
                                class="input py-2 text-xs"
                                prop:value=move || new_font_style.get()
                                on:change=move |ev| new_font_style.set(event_target_value(&ev))
                            >
                                <option value="normal">"normal"</option>
                                <option value="italic">"italic"</option>
                            </select>
                        </label>
                        <button
                            type="button"
                            class="btn-secondary py-2 text-xs sm:col-span-2"
                            on:click=move |_| {
                                upload_err.set(None);
                                let k = new_font_key.get_untracked().trim().to_ascii_lowercase();
                                let f = new_font_file.get_untracked().trim().to_string();
                                if k.is_empty() || f.is_empty() {
                                    return;
                                }
                                if crate::schema::is_builtin_font(&k) {
                                    upload_err.set(Some(format!(
                                        "'{k}' is a built-in font key — pick a custom key like 'display' or 'body'."
                                    )));
                                    return;
                                }
                                if manifest_sig.get_untracked().fonts.contains_key(&k) {
                                    upload_err.set(Some(format!(
                                        "Font key '{k}' is already registered — remove it first if you want to replace it."
                                    )));
                                    return;
                                }
                                let w = new_font_weight.get_untracked().trim().to_string();
                                let st = new_font_style.get_untracked();
                                manifest_sig.update(|m| {
                                    m.fonts.insert(
                                        k,
                                        PackFontDef {
                                            file: f,
                                            weight: if w.is_empty() { "400".into() } else { w },
                                            style: st,
                                        },
                                    );
                                });
                                new_font_key.set(String::new());
                                new_font_file.set(String::new());
                            }
                        >
                            "+ Register"
                        </button>
                    </div>
                </div>
            </section>
        </div>
    }
}
