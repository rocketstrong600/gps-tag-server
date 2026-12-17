use std::collections::BTreeMap;

use leptos::prelude::*;

use crate::{
    api::StudioSavePackManifest,
    card_view::{CardView, PackFontsStyle},
    schema::{
        CardDef, CardKind, CardTemplateDef, CheckpointMode, LoadedPack, TextAlign,
        TextOverflowMode, TextRegionDef, TextTransform, TextVAlign,
    },
};

fn is_image_asset(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".webp")
        || lower.ends_with(".svg")
}

fn default_region() -> TextRegionDef {
    TextRegionDef {
        x: 10.0,
        y: 30.0,
        w: 80.0,
        h: 20.0,
        font: "sans".to_string(),
        size_cqh: 3.2,
        min_size_cqh: 2.0,
        weight: 400,
        italic: false,
        align: TextAlign::Left,
        valign: TextVAlign::Top,
        transform: TextTransform::None,
        line_height: 1.3,
        letter_spacing: "normal".to_string(),
        color: "#f8fafc".to_string(),
        shadow: None,
        overflow: TextOverflowMode::Shrink,
    }
}

fn fallback_sample_card(tpl_key: &str) -> CardDef {
    CardDef {
        id: "preview-sample".to_string(),
        kind: CardKind::Challenge,
        category: "Tourist".to_string(),
        channel: Some("box_movement".to_string()),
        template: tpl_key.to_string(),
        front_image: None,
        back_image: None,
        title: "Sample Card Title".to_string(),
        body: "This preview text scales live with your % region bounds, font family, and cqh font-size hints.".to_string(),
        badge: Some("$75".to_string()),
        rarity: 50,
        can_backfire: true,
        copies: 1,
        tags: Vec::new(),
        checkpoint_mode: CheckpointMode::AnyOrder,
        economy: None,
        vars: BTreeMap::new(),
        verify: None,
        checkpoints: Vec::new(),
        targeting: None,
        play_inputs: Vec::new(),
        usage: None,
        effects: Vec::new(),
        on_play: Vec::new(),
        on_violation: Vec::new(),
        on_complete: Vec::new(),
        on_expire: Vec::new(),
    }
}

#[component]
pub fn PackTemplateEditor(
    pack: LoadedPack,
    on_saved: Callback<LoadedPack>,
    dirty: RwSignal<bool>,
) -> impl IntoView {
    let pack_id = pack.manifest.pack.id.clone();
    let image_assets: Vec<String> = pack
        .assets
        .iter()
        .filter(|a| is_image_asset(a))
        .cloned()
        .collect();
    let pack_cards = StoredValue::new(pack.cards.clone());

    let first_tpl = pack.manifest.templates.keys().next().cloned().unwrap_or_default();
    let first_region = pack
        .manifest
        .templates
        .get(&first_tpl)
        .and_then(|t| t.regions.keys().next().cloned());

    let initial_manifest = StoredValue::new(pack.manifest.clone());
    let pack_rev = RwSignal::new(pack.revision.clone());
    let manifest_sig = RwSignal::new(pack.manifest.clone());
    let selected_tpl = RwSignal::new(first_tpl);
    let selected_region = RwSignal::new(first_region);
    let show_back = RwSignal::new(false);
    let show_guides = RwSignal::new(true);
    let ignore_card_overrides = RwSignal::new(true);

    let new_tpl_key = RwSignal::new(String::new());
    let new_reg_key = RwSignal::new(String::new());
    let key_err = RwSignal::new(Option::<String>::None);
    let saved_banner = RwSignal::new(Option::<(bool, String)>::None);

    let save_manifest = ServerAction::<StudioSavePackManifest>::new();
    let save_pending = save_manifest.pending();

    Effect::new(move |_| {
        dirty.set(manifest_sig.get() != initial_manifest.get_value());
    });

    Effect::new(move |_| {
        if let Some(Ok(updated)) = save_manifest.value().get() {
            initial_manifest.set_value(updated.manifest.clone());
            pack_rev.set(updated.revision.clone());
            manifest_sig.set(updated.manifest.clone());
            dirty.set(false);
            let err_n = updated.validation.errors.len();
            if err_n == 0 {
                saved_banner.set(Some((true, "Saved templates to pack.toml.".to_string())));
            } else {
                saved_banner.set(Some((
                    false,
                    format!(
                        "Saved templates with {err_n} validation error(s) — check banner above."
                    ),
                )));
            }
            on_saved.run(updated);
        }
    });

    let img_assets_new = image_assets.clone();
    let img_assets_front = image_assets.clone();
    let img_assets_back = image_assets;

    view! {
        <div class="space-y-5">
            {move || match save_manifest.value().get() {
                Some(Err(e)) => view! { <div class="alert-error">{format!("{e}")}</div> }.into_any(),
                _ => ().into_any(),
            }}
            {move || key_err.get().map(|e| view! { <div class="alert-error text-xs">{e}</div> })}
            {move || saved_banner.get().map(|(ok, msg)| {
                let cls = if ok { "alert-success" } else { "alert-warning" };
                view! { <div class=cls>{msg}</div> }
            })}

            // Top bar: template selector + create + save
            <section class="card space-y-4">
                <div class="flex flex-wrap items-end justify-between gap-3">
                    <div class="flex flex-wrap items-end gap-3">
                        <label class="field-label">
                            "Template"
                            <select
                                class="input mt-1 w-56 py-2 text-xs font-mono"
                                prop:value=move || selected_tpl.get()
                                on:change=move |ev| {
                                    let next = event_target_value(&ev);
                                    let first_r = manifest_sig
                                        .get_untracked()
                                        .templates
                                        .get(&next)
                                        .and_then(|t| t.regions.keys().next().cloned());
                                    selected_tpl.set(next);
                                    selected_region.set(first_r);
                                }
                            >
                                {move || {
                                    manifest_sig
                                        .get()
                                        .templates
                                        .keys()
                                        .cloned()
                                        .map(|k| {
                                            let k_lbl = k.clone();
                                            view! { <option value=k>{k_lbl}</option> }
                                        })
                                        .collect_view()
                                }}
                            </select>
                        </label>

                        <div class="flex items-end gap-2">
                            <label class="field-label">
                                "New Template Key"
                                <input
                                    type="text"
                                    placeholder="e.g. challenge_gold"
                                    class="input mt-1 w-44 py-2 text-xs font-mono"
                                    prop:value=move || new_tpl_key.get()
                                    on:input=move |ev| new_tpl_key.set(event_target_value(&ev))
                                />
                            </label>
                            <button
                                type="button"
                                class="btn-secondary py-2 text-xs"
                                on:click=move |_| {
                                    key_err.set(None);
                                    let key = new_tpl_key
                                        .get_untracked()
                                        .trim()
                                        .to_ascii_lowercase()
                                        .replace(' ', "_");
                                    if key.is_empty() {
                                        return;
                                    }
                                    if manifest_sig.get_untracked().templates.contains_key(&key) {
                                        key_err.set(Some(format!(
                                            "Template '{key}' already exists — choose a new key."
                                        )));
                                        return;
                                    }
                                    let default_img = img_assets_new
                                        .first()
                                        .cloned()
                                        .unwrap_or_else(|| "assets/front_challenge.svg".to_string());
                                    let cloned_regions = manifest_sig
                                        .get_untracked()
                                        .templates
                                        .get(&selected_tpl.get_untracked())
                                        .map(|t| t.regions.clone())
                                        .unwrap_or_default();
                                    manifest_sig.update(|m| {
                                        m.templates.insert(
                                            key.clone(),
                                            CardTemplateDef {
                                                front_image: default_img.clone(),
                                                back_image: default_img,
                                                aspect_ratio: "5:7".to_string(),
                                                regions: cloned_regions,
                                            },
                                        );
                                    });
                                    let first_r = manifest_sig
                                        .get_untracked()
                                        .templates
                                        .get(&key)
                                        .and_then(|t| t.regions.keys().next().cloned());
                                    selected_tpl.set(key);
                                    selected_region.set(first_r);
                                    new_tpl_key.set(String::new());
                                }
                            >
                                "+ New"
                            </button>
                        </div>
                    </div>

                    <div class="flex items-center gap-2">
                        <button
                            type="button"
                            class="btn-danger-ghost py-2 text-xs"
                            on:click=move |_| {
                                let cur = selected_tpl.get_untracked();
                                manifest_sig.update(|m| {
                                    m.templates.remove(&cur);
                                });
                                let next = manifest_sig
                                    .get_untracked()
                                    .templates
                                    .keys()
                                    .next()
                                    .cloned()
                                    .unwrap_or_default();
                                selected_tpl.set(next);
                                selected_region.set(None);
                            }
                        >
                            "Delete Template"
                        </button>
                        <button
                            type="button"
                            disabled=save_pending
                            class="btn-primary w-auto"
                            on:click=move |_| {
                                saved_banner.set(None);
                                save_manifest.dispatch(StudioSavePackManifest {
                                    manifest: manifest_sig.get_untracked(),
                                    expected_rev: Some(pack_rev.get_untracked()),
                                });
                            }
                        >
                            {move || if save_pending.get() { "Saving..." } else { "Save Templates" }}
                        </button>
                    </div>
                </div>
            </section>

            // Split workspace: Editor controls (left) + sticky live CardView (right)
            <div class="grid grid-cols-1 gap-6 lg:grid-cols-12 items-start">
                <div class="space-y-5 lg:col-span-7">
                    // Artwork & aspect ratio
                    <section class="card space-y-4">
                        <p class="field-label">"Template Artwork & Frame"</p>
                        <div class="grid grid-cols-1 gap-3 sm:grid-cols-3">
                            <label class="field-label">
                                "Front Image"
                                <select
                                    class="input py-2 text-xs font-mono"
                                    prop:value=move || {
                                        let tk = selected_tpl.get();
                                        manifest_sig.get().templates.get(&tk).map(|t| t.front_image.clone()).unwrap_or_default()
                                    }
                                    on:change=move |ev| {
                                        let v = event_target_value(&ev);
                                        let tk = selected_tpl.get_untracked();
                                        manifest_sig.update(|m| {
                                            if let Some(t) = m.templates.get_mut(&tk) {
                                                t.front_image = v;
                                            }
                                        });
                                    }
                                >
                                    {img_assets_front
                                        .iter()
                                        .map(|a| view! { <option value=a.clone()>{a.clone()}</option> })
                                        .collect_view()}
                                </select>
                            </label>

                            <label class="field-label">
                                "Back Image"
                                <select
                                    class="input py-2 text-xs font-mono"
                                    prop:value=move || {
                                        let tk = selected_tpl.get();
                                        manifest_sig.get().templates.get(&tk).map(|t| t.back_image.clone()).unwrap_or_default()
                                    }
                                    on:change=move |ev| {
                                        let v = event_target_value(&ev);
                                        let tk = selected_tpl.get_untracked();
                                        manifest_sig.update(|m| {
                                            if let Some(t) = m.templates.get_mut(&tk) {
                                                t.back_image = v;
                                            }
                                        });
                                    }
                                >
                                    {img_assets_back
                                        .iter()
                                        .map(|a| view! { <option value=a.clone()>{a.clone()}</option> })
                                        .collect_view()}
                                </select>
                            </label>

                            <label class="field-label">
                                "Aspect Ratio"
                                <input
                                    type="text"
                                    placeholder="5:7"
                                    class="input py-2 text-xs font-mono"
                                    prop:value=move || {
                                        let tk = selected_tpl.get();
                                        manifest_sig.get().templates.get(&tk).map(|t| t.aspect_ratio.clone()).unwrap_or_else(|| "5:7".into())
                                    }
                                    on:input=move |ev| {
                                        let v = event_target_value(&ev);
                                        let tk = selected_tpl.get_untracked();
                                        manifest_sig.update(|m| {
                                            if let Some(t) = m.templates.get_mut(&tk) {
                                                t.aspect_ratio = v;
                                            }
                                        });
                                    }
                                />
                            </label>
                        </div>
                    </section>

                    // Region selector & live inspector
                    <section class="card space-y-4">
                        <div class="flex flex-wrap items-center justify-between gap-2">
                            <p class="field-label">"Text Regions (% Bounds & Font Hints)"</p>
                            <div class="flex items-center gap-2">
                                <input
                                    type="text"
                                    placeholder="category / title / body / badge / channel / rarity"
                                    class="input mt-0 w-52 py-1 text-xs font-mono"
                                    prop:value=move || new_reg_key.get()
                                    on:input=move |ev| new_reg_key.set(event_target_value(&ev))
                                />
                                <button
                                    type="button"
                                    class="btn-secondary py-1 text-xs"
                                    on:click=move |_| {
                                        let rk = new_reg_key.get_untracked().trim().to_ascii_lowercase();
                                        let tk = selected_tpl.get_untracked();
                                        if rk.is_empty() || tk.is_empty() {
                                            return;
                                        }
                                        manifest_sig.update(|m| {
                                            if let Some(t) = m.templates.get_mut(&tk) {
                                                t.regions.entry(rk.clone()).or_insert_with(default_region);
                                            }
                                        });
                                        selected_region.set(Some(rk));
                                        new_reg_key.set(String::new());
                                    }
                                >
                                    "+ Region"
                                </button>
                            </div>
                        </div>

                        <div class="flex flex-wrap gap-1.5">
                            {move || {
                                let tk = selected_tpl.get();
                                let keys: Vec<String> = manifest_sig
                                    .get()
                                    .templates
                                    .get(&tk)
                                    .map(|t| t.regions.keys().cloned().collect())
                                    .unwrap_or_default();
                                keys.into_iter()
                                    .map(|rk| {
                                        let rk_chk = rk.clone();
                                        let rk_click = rk.clone();
                                        view! {
                                            <button
                                                type="button"
                                                class=move || {
                                                    if selected_region.get().as_deref() == Some(rk_chk.as_str()) {
                                                        "badge-cyan cursor-pointer font-mono"
                                                    } else {
                                                        "badge-muted cursor-pointer font-mono hover:text-slate-100"
                                                    }
                                                }
                                                on:click=move |_| selected_region.set(Some(rk_click.clone()))
                                            >
                                                {rk}
                                            </button>
                                        }
                                    })
                                    .collect_view()
                            }}
                        </div>

                        {move || {
                            let tk = selected_tpl.get();
                            let Some(rk) = selected_region.get() else {
                                return view! {
                                    <p class="empty-state">"Select or add a region above to tune its bounds and typography."</p>
                                }
                                .into_any();
                            };
                            let Some(reg) = manifest_sig
                                .get()
                                .templates
                                .get(&tk)
                                .and_then(|t| t.regions.get(&rk))
                                .cloned()
                            else {
                                return ().into_any();
                            };

                            let font_keys: Vec<String> = manifest_sig
                                .get()
                                .fonts
                                .keys()
                                .cloned()
                                .collect();

                            let update_reg = move |f: Box<dyn FnOnce(&mut TextRegionDef)>| {
                                let tk_now = selected_tpl.get_untracked();
                                let Some(rk_now) = selected_region.get_untracked() else {
                                    return;
                                };
                                manifest_sig.update(|m| {
                                    if let Some(r) = m
                                        .templates
                                        .get_mut(&tk_now)
                                        .and_then(|t| t.regions.get_mut(&rk_now))
                                    {
                                        f(r);
                                    }
                                });
                            };

                            let rk_del = rk.clone();
                            view! {
                                <div class="card-subtle space-y-4">
                                    <div class="flex items-center justify-between">
                                        <code class="font-mono text-sm font-semibold text-cyan-300">{rk}</code>
                                        <button
                                            type="button"
                                            class="btn-danger-ghost py-1 text-xs"
                                            on:click=move |_| {
                                                let tk_now = selected_tpl.get_untracked();
                                                manifest_sig.update(|m| {
                                                    if let Some(t) = m.templates.get_mut(&tk_now) {
                                                        t.regions.remove(&rk_del);
                                                    }
                                                });
                                                selected_region.set(None);
                                            }
                                        >
                                            "Remove Region"
                                        </button>
                                    </div>

                                    // Bounds: X, Y, W, H (%)
                                    <div class="grid grid-cols-2 gap-3 sm:grid-cols-4">
                                        <label class="field-label">
                                            {format!("X ({:.1}%)", reg.x)}
                                            <input
                                                type="range"
                                                min="0"
                                                max="95"
                                                step="0.5"
                                                class="mt-1 w-full"
                                                prop:value=reg.x.to_string()
                                                on:input=move |ev| {
                                                    if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                                        update_reg(Box::new(move |r| r.x = v));
                                                    }
                                                }
                                            />
                                        </label>
                                        <label class="field-label">
                                            {format!("Y ({:.1}%)", reg.y)}
                                            <input
                                                type="range"
                                                min="0"
                                                max="95"
                                                step="0.5"
                                                class="mt-1 w-full"
                                                prop:value=reg.y.to_string()
                                                on:input=move |ev| {
                                                    if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                                        update_reg(Box::new(move |r| r.y = v));
                                                    }
                                                }
                                            />
                                        </label>
                                        <label class="field-label">
                                            {format!("W ({:.1}%)", reg.w)}
                                            <input
                                                type="range"
                                                min="5"
                                                max="100"
                                                step="0.5"
                                                class="mt-1 w-full"
                                                prop:value=reg.w.to_string()
                                                on:input=move |ev| {
                                                    if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                                        update_reg(Box::new(move |r| r.w = v));
                                                    }
                                                }
                                            />
                                        </label>
                                        <label class="field-label">
                                            {format!("H ({:.1}%)", reg.h)}
                                            <input
                                                type="range"
                                                min="4"
                                                max="100"
                                                step="0.5"
                                                class="mt-1 w-full"
                                                prop:value=reg.h.to_string()
                                                on:input=move |ev| {
                                                    if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                                        update_reg(Box::new(move |r| r.h = v));
                                                    }
                                                }
                                            />
                                        </label>
                                    </div>

                                    // Font hints
                                    <div class="grid grid-cols-2 gap-3 sm:grid-cols-4">
                                        <label class="field-label">
                                            "Font"
                                            <select
                                                class="input py-1.5 text-xs font-mono"
                                                prop:value=reg.font.clone()
                                                on:change=move |ev| {
                                                    let v = event_target_value(&ev);
                                                    update_reg(Box::new(move |r| r.font = v));
                                                }
                                            >
                                                <option value="sans">"sans (built-in)"</option>
                                                <option value="serif">"serif (built-in)"</option>
                                                <option value="mono">"mono (built-in)"</option>
                                                {font_keys
                                                    .into_iter()
                                                    .map(|fk| view! { <option value=fk.clone()>{format!("{fk} (pack)")}</option> })
                                                    .collect_view()}
                                            </select>
                                        </label>

                                        <label class="field-label">
                                            "Size (cqh)"
                                            <input
                                                type="number"
                                                step="0.1"
                                                min="1.0"
                                                max="14.0"
                                                class="input py-1.5 text-xs font-mono"
                                                prop:value=format!("{:.1}", reg.size_cqh)
                                                on:input=move |ev| {
                                                    if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                                        update_reg(Box::new(move |r| r.size_cqh = v));
                                                    }
                                                }
                                            />
                                        </label>

                                        <label class="field-label">
                                            "Min Size (cqh)"
                                            <input
                                                type="number"
                                                step="0.1"
                                                min="1.0"
                                                max="10.0"
                                                class="input py-1.5 text-xs font-mono"
                                                prop:value=format!("{:.1}", reg.min_size_cqh)
                                                on:input=move |ev| {
                                                    if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                                        update_reg(Box::new(move |r| r.min_size_cqh = v));
                                                    }
                                                }
                                            />
                                        </label>

                                        <label class="field-label">
                                            "Weight"
                                            <input
                                                type="number"
                                                step="100"
                                                min="100"
                                                max="900"
                                                class="input py-1.5 text-xs font-mono"
                                                prop:value=reg.weight.to_string()
                                                on:input=move |ev| {
                                                    if let Ok(v) = event_target_value(&ev).parse::<u16>() {
                                                        update_reg(Box::new(move |r| r.weight = v));
                                                    }
                                                }
                                            />
                                        </label>
                                    </div>

                                    // Alignment, transform, overflow, color
                                    <div class="grid grid-cols-2 gap-3 sm:grid-cols-4">
                                        <label class="field-label">
                                            "Align"
                                            <select
                                                class="input py-1.5 text-xs"
                                                prop:value=match reg.align {
                                                    TextAlign::Left => "left",
                                                    TextAlign::Center => "center",
                                                    TextAlign::Right => "right",
                                                }
                                                on:change=move |ev| {
                                                    let a = match event_target_value(&ev).as_str() {
                                                        "center" => TextAlign::Center,
                                                        "right" => TextAlign::Right,
                                                        _ => TextAlign::Left,
                                                    };
                                                    update_reg(Box::new(move |r| r.align = a));
                                                }
                                            >
                                                <option value="left">"Left"</option>
                                                <option value="center">"Center"</option>
                                                <option value="right">"Right"</option>
                                            </select>
                                        </label>

                                        <label class="field-label">
                                            "Vertical"
                                            <select
                                                class="input py-1.5 text-xs"
                                                prop:value=match reg.valign {
                                                    TextVAlign::Top => "top",
                                                    TextVAlign::Middle => "middle",
                                                    TextVAlign::Bottom => "bottom",
                                                }
                                                on:change=move |ev| {
                                                    let va = match event_target_value(&ev).as_str() {
                                                        "middle" => TextVAlign::Middle,
                                                        "bottom" => TextVAlign::Bottom,
                                                        _ => TextVAlign::Top,
                                                    };
                                                    update_reg(Box::new(move |r| r.valign = va));
                                                }
                                            >
                                                <option value="top">"Top"</option>
                                                <option value="middle">"Middle"</option>
                                                <option value="bottom">"Bottom"</option>
                                            </select>
                                        </label>

                                        <label class="field-label">
                                            "Transform"
                                            <select
                                                class="input py-1.5 text-xs"
                                                prop:value=match reg.transform {
                                                    TextTransform::None => "none",
                                                    TextTransform::Uppercase => "uppercase",
                                                    TextTransform::Lowercase => "lowercase",
                                                    TextTransform::Capitalize => "capitalize",
                                                }
                                                on:change=move |ev| {
                                                    let t = match event_target_value(&ev).as_str() {
                                                        "uppercase" => TextTransform::Uppercase,
                                                        "lowercase" => TextTransform::Lowercase,
                                                        "capitalize" => TextTransform::Capitalize,
                                                        _ => TextTransform::None,
                                                    };
                                                    update_reg(Box::new(move |r| r.transform = t));
                                                }
                                            >
                                                <option value="none">"None"</option>
                                                <option value="uppercase">"UPPERCASE"</option>
                                                <option value="lowercase">"lowercase"</option>
                                                <option value="capitalize">"Capitalize"</option>
                                            </select>
                                        </label>

                                        <label class="field-label">
                                            "Overflow"
                                            <select
                                                class="input py-1.5 text-xs"
                                                prop:value=match reg.overflow {
                                                    TextOverflowMode::Shrink => "shrink",
                                                    TextOverflowMode::Scroll => "scroll",
                                                    TextOverflowMode::Ellipsis => "ellipsis",
                                                }
                                                on:change=move |ev| {
                                                    let o = match event_target_value(&ev).as_str() {
                                                        "scroll" => TextOverflowMode::Scroll,
                                                        "ellipsis" => TextOverflowMode::Ellipsis,
                                                        _ => TextOverflowMode::Shrink,
                                                    };
                                                    update_reg(Box::new(move |r| r.overflow = o));
                                                }
                                            >
                                                <option value="shrink">"Shrink"</option>
                                                <option value="scroll">"Scroll"</option>
                                                <option value="ellipsis">"Ellipsis"</option>
                                            </select>
                                        </label>
                                    </div>

                                    <div class="grid grid-cols-1 gap-3 sm:grid-cols-3">
                                        <label class="field-label">
                                            "Color"
                                            <div class="mt-1.5 flex items-center gap-2">
                                                <input
                                                    type="color"
                                                    class="h-8 w-10 cursor-pointer rounded border border-slate-700 bg-slate-950 p-0.5"
                                                    prop:value=reg.color.clone()
                                                    on:input=move |ev| {
                                                        let v = event_target_value(&ev);
                                                        update_reg(Box::new(move |r| r.color = v));
                                                    }
                                                />
                                                <input
                                                    type="text"
                                                    class="input mt-0 py-1.5 text-xs font-mono"
                                                    prop:value=reg.color.clone()
                                                    on:input=move |ev| {
                                                        let v = event_target_value(&ev);
                                                        update_reg(Box::new(move |r| r.color = v));
                                                    }
                                                />
                                            </div>
                                        </label>

                                        <label class="field-label">
                                            "Line Height"
                                            <input
                                                type="number"
                                                step="0.05"
                                                min="0.9"
                                                max="2.5"
                                                class="input py-1.5 text-xs font-mono"
                                                prop:value=format!("{:.2}", reg.line_height)
                                                on:input=move |ev| {
                                                    if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                                        update_reg(Box::new(move |r| r.line_height = v));
                                                    }
                                                }
                                            />
                                        </label>

                                        <label class="field-label">
                                            "Text Shadow (optional)"
                                            <input
                                                type="text"
                                                placeholder="0 1px 3px rgba(0,0,0,0.8)"
                                                class="input py-1.5 text-xs font-mono"
                                                prop:value=reg.shadow.clone().unwrap_or_default()
                                                on:input=move |ev| {
                                                    let v = event_target_value(&ev);
                                                    let opt = (!v.trim().is_empty()).then_some(v);
                                                    update_reg(Box::new(move |r| r.shadow = opt));
                                                }
                                            />
                                        </label>
                                    </div>
                                </div>
                            }
                            .into_any()
                        }}
                    </section>
                </div>

                // Sticky live CardView preview (right)
                <aside class="card space-y-4 lg:col-span-5 lg:sticky lg:top-6">
                    <div class="flex items-center justify-between gap-2">
                        <p class="field-label">"Live Template Preview"</p>
                        <div class="flex items-center gap-1.5">
                            <button
                                type="button"
                                class="btn-ghost py-1 text-xs"
                                on:click=move |_| show_back.update(|b| *b = !*b)
                            >
                                {move || if show_back.get() { "Show Front" } else { "Show Back" }}
                            </button>
                            <button
                                type="button"
                                class="btn-ghost py-1 text-xs"
                                on:click=move |_| ignore_card_overrides.update(|v| *v = !*v)
                            >
                                {move || if ignore_card_overrides.get() { "Template Art Only" } else { "Card Overrides" }}
                            </button>
                            <button
                                type="button"
                                class="btn-ghost py-1 text-xs"
                                on:click=move |_| show_guides.update(|g| *g = !*g)
                            >
                                {move || if show_guides.get() { "Guides: ON" } else { "Guides: OFF" }}
                            </button>
                        </div>
                    </div>

                    {move || {
                        let m = manifest_sig.get();
                        let tk = selected_tpl.get();
                        let Some(tpl) = m.templates.get(&tk).cloned() else {
                            return view! { <p class="empty-state">"Select a template to preview."</p> }.into_any();
                        };
                        let mut sample = pack_cards.with_value(|cards| {
                            cards
                                .iter()
                                .find(|c| c.template == tk)
                                .cloned()
                                .unwrap_or_else(|| fallback_sample_card(&tk))
                        });
                        if ignore_card_overrides.get() {
                            sample.front_image = None;
                            sample.back_image = None;
                        }
                        let mut sample_vars = BTreeMap::new();
                        sample_vars.insert("current_time".to_string(), "14:35".to_string());
                        for (vk, vspec) in &sample.vars {
                            if let Some(first) = vspec.pick.as_ref().and_then(|v| v.first()) {
                                sample_vars.insert(vk.clone(), first.clone());
                            }
                        }
                        let channels = m.effective_channels();
                        let ch = sample.channel.as_ref().and_then(|ck| channels.get(ck)).cloned();
                        let guides = show_guides.get();

                        view! {
                            <div class="mx-auto max-w-[300px]">
                                <PackFontsStyle pack_id=pack_id.clone() fonts=m.fonts.clone() />
                                <CardView
                                    pack_id=pack_id.clone()
                                    card=sample
                                    template=tpl
                                    fonts=m.fonts
                                    channel=ch
                                    resolved_vars=sample_vars
                                    show_back=Some(show_back.into())
                                    show_region_guides=guides
                                    selected_region=Some(selected_region.into())
                                />
                            </div>
                        }
                        .into_any()
                    }}
                </aside>
            </div>
        </div>
    }
}
