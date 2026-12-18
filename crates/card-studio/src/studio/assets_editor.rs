use super::controls::{EditorToolbar, ManifestDraft};
use leptos::prelude::*;

use crate::{
    api::StudioDeletePackAsset,
    card_view::resolve_asset_url,
    schema::{LoadedPack, PackFontDef},
};

fn is_image_asset(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".webp", ".svg"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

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
    let draft = ManifestDraft::new(&pack, dirty, on_saved);
    let save_pending = draft.action.pending();
    let manifest_sig = draft.value;
    let assets_sig = RwSignal::new(pack.assets.clone());

    let confirm_delete = RwSignal::new(None::<String>);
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
        if let Some(Ok(updated)) = delete_asset.value().get() {
            // Merge assets list only so unsaved [fonts] manifest edits aren't overwritten (B9).
            assets_sig.set(updated.assets.clone());
            upload_ok.set(Some("Deleted asset.".to_string()));
            if !dirty.get_untracked() {
                on_saved.run(updated);
            }
        }
    });

    let references = pack.asset_references();
    let pid_img = pack_id.clone();
    let pid_font = pack_id.clone();

    let trigger_upload = move |ev: leptos::ev::Event, subdir: Option<&'static str>, pid: String| {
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
                match crate::studio::upload::upload_file_to_pack_endpoint(&url, file).await {
                    Ok(updated) => {
                        // Merge only the assets list so unsaved [fonts] edits aren't discarded (B9).
                        assets_sig.set(updated.assets.clone());
                        upload_ok.set(Some(format!("Uploaded ‘{fname}’.")));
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
        <fieldset class="min-w-0 space-y-5" disabled=save_pending>
            <EditorToolbar label="Save fonts" dirty=dirty pending=save_pending
                result=draft.action.value() save=draft.save />
            {move || upload_err.get().map(|e| view! { <div class="alert-error">{e}</div> })}
            {move || upload_ok.get().map(|m| view! { <div class="alert-success">{m}</div> })}
            {move || match delete_asset.value().get() {
                Some(Err(e)) => view! { <div class="alert-error">{format!("{e}")}</div> }.into_any(),
                _ => ().into_any(),
            }}

            // 1. Upload Card Artwork & Fonts
            <section class="card space-y-4">
                <div>
                    <h3 class="mt-0.5 section-title">"Upload Artwork & Fonts"</h3>
                    <p class="section-subtitle">
                        "Uploads and deletions take effect immediately. To delete artwork, remove it from cards and templates first."
                    </p>
                </div>

                <div class="grid grid-cols-1 gap-4 sm:grid-cols-2">
                    <label class="upload-zone focus-within:ring-2 focus-within:ring-cyan-400">
                        <span class="font-semibold text-slate-200">"Upload Card Artwork"</span>
                        <span class="meta-text">"PNG / JPG / WebP / SVG · max 8 MiB"</span>
                        <input
                            type="file"
                            accept=".png,.jpg,.jpeg,.webp,.svg,image/*"
                            disabled=upload_busy
                            class="sr-only"
                            on:change=move |ev| trigger_upload(ev, None, pid_img.clone())
                        />
                    </label>

                    <label class="upload-zone focus-within:ring-2 focus-within:ring-cyan-400">
                        <span class="font-semibold text-slate-200">"Upload Custom Font"</span>
                        <span class="meta-text">"WOFF2 / WOFF / TTF / OTF"</span>
                        <input
                            type="file"
                            accept=".woff2,.woff,.ttf,.otf"
                            disabled=upload_busy
                            class="sr-only"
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
                            let n = assets_sig.get().iter().filter(|a| is_image_asset(a)).count();
                            format!("{n} images")
                        }}
                    </span>
                </div>

                {move || {
                    let images: Vec<String> = assets_sig
                        .get()
                        .into_iter()
                        .filter(|a| is_image_asset(a))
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
                                        let uses = references.get(&rel).copied().unwrap_or_default();
                                        let pid_del = pid.clone();
                                        let rel_del = rel.clone();
                                        let rel_for_confirmation = rel.clone();
                                        let confirming = Signal::derive(move || confirm_delete.with(|v| v.as_ref() == Some(&rel_for_confirmation)));
                                        view! {
                                            <div class="card-subtle p-2.5 space-y-2">
                                                <div class="aspect-[5/7] w-full overflow-hidden rounded-lg border border-slate-800 bg-slate-950">
                                                    <img
                                                        src=url
                                                        alt=rel.clone()
                                                        class="h-full w-full object-cover"
                                                    />
                                                </div>
                                                <p class="font-mono text-xs text-slate-300" title=rel.clone()>
                                                    {rel.clone()}
                                                </p>
                                                {(uses > 0).then(|| view! {
                                                    <p class="field-hint">
                                                        {format!("Used on {uses} card or template {}", if uses == 1 { "face" } else { "faces" })}
                                                    </p>
                                                })}
                                                <button
                                                    type="button"
                                                    disabled=move || { uses > 0 || delete_asset.pending().get() }
                                                    class="btn-danger-ghost w-full disabled:opacity-50"
                                                    on:click=move |_| {
                                                        if !confirming.get_untracked() {
                                                            confirm_delete.set(Some(rel_del.clone()));
                                                            return;
                                                        }
                                                        confirm_delete.set(None);
                                                        delete_asset.dispatch(StudioDeletePackAsset {
                                                            pack_id: pid_del.clone(),
                                                            rel_path: rel_del.clone(),
                                                        });
                                                    }
                                                >
                                                    {move || if confirming.get() { "Delete file now" } else { "Delete file" }}
                                                </button>
                                                <Show when=move || confirming.get()>
                                                    <button type="button" class="btn-ghost w-full" on:click=move |_| confirm_delete.set(None)>
                                                        "Cancel"
                                                    </button>
                                                </Show>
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
                        <h3 class="mt-0.5 section-title">"Pack Webfonts"</h3>
                        <p class="section-subtitle">
                            "Register a file under a key such as display or body, then save fonts to use it in templates."
                        </p>
                    </div>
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
                                            <div class="panel-row">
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

                <form class="divider pt-4 space-y-3"
                    on:submit=move |ev| {
                        ev.prevent_default();
                        upload_err.set(None);
                        let k = new_font_key.get_untracked().trim().to_ascii_lowercase();
                        let f = new_font_file.get_untracked().trim().to_string();
                        if k.is_empty() || f.is_empty() {
                            upload_err.set(Some("Enter a font key and choose a file.".into()));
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
                    <p class="field-label">"Register Uploaded Font File"</p>
                    <div class="form-grid items-end lg:grid-cols-4">
                        <label class="field-label">
                            "Font key"
                            <input required
                                type="text"
                                placeholder="e.g. display"
                                class="input font-mono"
                                prop:value=move || new_font_key.get()
                                on:input=move |ev| new_font_key.set(event_target_value(&ev))
                            />
                        </label>
                        <label class="field-label">
                            "Font file"
                            <select required
                                class="input font-mono"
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
                        <label class="field-label">
                            "Weight"
                            <input
                                type="text"
                                class="input font-mono"
                                prop:value=move || new_font_weight.get()
                                on:input=move |ev| new_font_weight.set(event_target_value(&ev))
                            />
                        </label>
                        <label class="field-label">
                            "Style"
                            <select
                                class="input"
                                prop:value=move || new_font_style.get()
                                on:change=move |ev| new_font_style.set(event_target_value(&ev))
                            >
                                <option value="normal">"normal"</option>
                                <option value="italic">"italic"</option>
                            </select>
                        </label>
                        <button
                            type="submit"
                            class="btn-secondary sm:col-span-2 lg:col-span-4 justify-self-end"
                        >
                            "Register font"
                        </button>
                    </div>
                </form>
            </section>
        </fieldset>
    }
}
