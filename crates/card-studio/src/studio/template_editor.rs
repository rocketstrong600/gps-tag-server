use std::collections::BTreeMap;

use super::controls::{sample_vars, ColorField, EditorToolbar, FlipButton, ManifestDraft};
use leptos::prelude::*;

use crate::{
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
        hide_regions: Vec::new(),
        rarity: None,
        can_backfire: true,
        copies: 1,
        used_by: None,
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

    let first_tpl = pack
        .manifest
        .templates
        .keys()
        .next()
        .cloned()
        .unwrap_or_default();
    let first_region = pack
        .manifest
        .templates
        .get(&first_tpl)
        .and_then(|t| t.regions.keys().next().cloned());

    let draft = ManifestDraft::new(&pack, dirty, on_saved);
    let save_pending = draft.action.pending();
    let manifest_sig = draft.value;
    let selected_tpl = RwSignal::new(first_tpl);
    let selected_region = RwSignal::new(first_region);
    let show_back = RwSignal::new(false);
    let show_guides = RwSignal::new(true);
    let ignore_card_overrides = RwSignal::new(true);

    let new_tpl_key = RwSignal::new(String::new());
    let new_reg_key = RwSignal::new(String::new());
    let key_err = RwSignal::new(Option::<String>::None);
    let region_exists = Memo::new(move |_| {
        let tk = selected_tpl.get();
        let rk = selected_region.get()?;
        Some(manifest_sig.with(|m| m.templates.get(&tk).is_some_and(|t| t.regions.contains_key(&rk))))
    });
    let font_keys_memo =
        Memo::new(move |_| manifest_sig.with(|m| m.fonts.keys().cloned().collect::<Vec<_>>()));
    let img_assets_new = image_assets.clone();
    let img_assets_front = image_assets.clone();
    let img_assets_back = image_assets;

    view! {
        <fieldset class="min-w-0 space-y-5" disabled=save_pending>
            <EditorToolbar label="Save templates" dirty=dirty pending=save_pending
                result=draft.action.value() save=draft.save preview=true />
            {move || key_err.get().map(|e| view! { <div class="alert-error text-xs">{e}</div> })}
            // Template selection and creation
            <section class="card space-y-4">
                <div class="flex flex-wrap items-end justify-between gap-3">
                    <div class="flex flex-wrap items-end gap-3">
                        <label class="field-label">
                            "Template"
                            <select form="studio-save"
                                class="input sm:w-56 font-mono"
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

                        <form class="flex flex-wrap items-end gap-2"
                            on:submit=move |ev| {
                                ev.prevent_default();
                                key_err.set(None);
                                let key = new_tpl_key
                                    .get_untracked()
                                    .trim()
                                    .to_ascii_lowercase()
                                    .replace(' ', "_");
                                if key.is_empty() {
                                    key_err.set(Some("Enter a template key.".into()));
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
                            <label class="field-label">
                                "New template key"
                                <input required
                                    type="text"
                                    placeholder="e.g. challenge_gold"
                                    class="input sm:w-44 font-mono"
                                    prop:value=move || new_tpl_key.get()
                                    on:input=move |ev| new_tpl_key.set(event_target_value(&ev))
                                />
                            </label>
                            <button
                                type="submit"
                                class="btn-secondary py-2 text-xs"
                            >
                                "Add template"
                            </button>
                        </form>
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
                            "Remove template"
                        </button>
                    </div>
                </div>
            </section>

            // Split workspace: Editor controls (left) + sticky live CardView (right)
            <div class="grid grid-cols-1 gap-6 lg:grid-cols-12 items-start">
                <div class="space-y-5 lg:col-span-7">
                    // Artwork & aspect ratio
                    <section class="card space-y-4">
                        <p class="field-label">"Artwork and frame"</p>
                        <div class="form-grid xl:grid-cols-3">
                            <label class="field-label">
                                "Front artwork"
                                <select form="studio-save"
                                    class="input font-mono"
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
                                "Back artwork"
                                <select form="studio-save"
                                    class="input font-mono"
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
                                "Aspect ratio"
                                <input form="studio-save"
                                    type="text"
                                    placeholder="5:7"
                                    class="input font-mono"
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
                            <p class="field-label">"Text regions"</p>
                            <div class="flex flex-wrap items-end gap-2">
                                <label class="field-label">
                                    "Card field"
                                    <select class="input" prop:value=new_reg_key on:change=move |ev| new_reg_key.set(event_target_value(&ev))>
                                        <option value="">"Choose a field"</option>
                                        {["category", "title", "body", "badge", "channel", "rarity"].into_iter().map(|key| {
                                            view! { <option value=key>{key}</option> }
                                        }).collect_view()}
                                    </select>
                                </label>
                                <button
                                    type="button"
                                    disabled=move || new_reg_key.get().is_empty() || selected_tpl.get().is_empty()
                                    class="btn-secondary"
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
                                    "Add region"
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
                                        let rk_pressed = rk.clone();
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
                                                aria-pressed=move || (selected_region.get().as_ref() == Some(&rk_pressed)).to_string()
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
                            // Re-render only when the selected region appears/disappears or the
                            // font list changes, never on field edits: a rebuild rewrites every
                            // input's value and moves the caret to the end mid-typing.
                            region_exists.with(|_| ());
                            let Some(reg) = manifest_sig.with_untracked(|m| {
                                m.templates.get(&tk).and_then(|t| t.regions.get(&rk)).cloned()
                            }) else {
                                return ().into_any();
                            };

                            let font_keys: Vec<String> = font_keys_memo.get();
                            let tk_color = tk.clone();
                            let rk_color = rk.clone();
                            let live_color = Signal::derive(move || {
                                manifest_sig.with(|m| {
                                    m.templates
                                        .get(&tk_color)
                                        .and_then(|t| t.regions.get(&rk_color))
                                        .map(|r| r.color.clone())
                                        .unwrap_or_default()
                                })
                            });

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

                            // Bounds labels read live: the panel itself only rebuilds when the region changes.
                            let (tk_live, rk_live) = (tk.clone(), rk.clone());
                            let live = move |pick: fn(&TextRegionDef) -> f32| {
                                let (tk, rk) = (tk_live.clone(), rk_live.clone());
                                move || {
                                    manifest_sig.with(|m| {
                                        m.templates.get(&tk).and_then(|t| t.regions.get(&rk)).map(pick).unwrap_or_default()
                                    })
                                }
                            };
                            let (live_x, live_y, live_w, live_h) =
                                (live(|r| r.x), live(|r| r.y), live(|r| r.w), live(|r| r.h));
                            let rk_del = rk.clone();
                            view! {
                                <div class="card-subtle space-y-4">
                                    <div class="flex flex-wrap items-center justify-between gap-2">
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
                                            "Remove region"
                                        </button>
                                    </div>

                                    // Bounds: X, Y, W, H (%)
                                    <div class="grid grid-cols-2 gap-3 xl:grid-cols-4">
                                        <label class="field-label">
                                            {move || format!("Left ({:.1}%)", live_x())}
                                            <input form="studio-save"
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
                                            {move || format!("Top ({:.1}%)", live_y())}
                                            <input form="studio-save"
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
                                            {move || format!("Width ({:.1}%)", live_w())}
                                            <input form="studio-save"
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
                                            {move || format!("Height ({:.1}%)", live_h())}
                                            <input form="studio-save"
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
                                    <div class="form-grid">
                                        <label class="field-label">
                                            "Font"
                                            <select form="studio-save"
                                                class="input font-mono"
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
                                            "Size (% of card height)"
                                            <input form="studio-save"
                                                type="number"
                                                required step="any" min="0.01"
                                                class="input font-mono"
                                                prop:value=reg.size_cqh.to_string()
                                                on:input=move |ev| {
                                                    if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                                        update_reg(Box::new(move |r| r.size_cqh = v));
                                                    }
                                                }
                                            />
                                        </label>

                                        <label class="field-label">
                                            "Minimum size (%)"
                                            <input form="studio-save"
                                                type="number"
                                                required step="any" min="0.01"
                                                class="input font-mono"
                                                prop:value=reg.min_size_cqh.to_string()
                                                on:input=move |ev| {
                                                    if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                                        update_reg(Box::new(move |r| r.min_size_cqh = v));
                                                    }
                                                }
                                            />
                                        </label>

                                        <label class="field-label">
                                            "Weight"
                                            <input form="studio-save"
                                                type="number"
                                                required step="1" min="1" max="1000"
                                                class="input font-mono"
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
                                    <div class="form-grid">
                                        <label class="field-label">
                                            "Align"
                                            <select form="studio-save"
                                                class="input"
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
                                            <select form="studio-save"
                                                class="input"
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
                                            <select form="studio-save"
                                                class="input"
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
                                            <select form="studio-save"
                                                class="input"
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

                                    <div class="form-grid">
                                        <ColorField
                                            label="Text color"
                                            color=live_color
                                            change=Callback::new(move |color| update_reg(Box::new(move |r| r.color = color)))
                                        />
                                        <label class="field-label">
                                            "Line height"
                                            <input form="studio-save"
                                                type="number"
                                                required step="any" min="0.01"
                                                class="input font-mono"
                                                prop:value=reg.line_height.to_string()
                                                on:input=move |ev| {
                                                    if let Ok(v) = event_target_value(&ev).parse::<f32>() {
                                                        update_reg(Box::new(move |r| r.line_height = v));
                                                    }
                                                }
                                            />
                                        </label>

                                        <label class="field-label">
                                            "Text shadow (optional)"
                                            <input form="studio-save"
                                                type="text"
                                                placeholder="0 1px 3px rgba(0,0,0,0.8)"
                                                class="input font-mono"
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
                <aside id="studio-preview" class="studio-preview lg:col-span-5">
                    <div class="flex flex-wrap items-center justify-between gap-2">
                        <h3 class="section-title">"Preview"</h3>
                        <FlipButton back=show_back />
                    </div>
                    <div class="flex flex-wrap gap-3 text-sm">
                        <label class="flex items-center gap-2">
                            <input type="checkbox" prop:checked=show_guides on:change=move |ev| show_guides.set(event_target_checked(&ev)) />
                            "Region guides"
                        </label>
                        <label class="flex items-center gap-2">
                            <input type="checkbox" prop:checked=move || !ignore_card_overrides.get()
                                on:change=move |ev| ignore_card_overrides.set(!event_target_checked(&ev)) />
                            "Use card artwork"
                        </label>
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
                        let sample_vars = sample_vars(&sample);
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
                    <a href="#studio-save" class="btn-ghost lg:hidden">"Back to editor"</a>
                </aside>
            </div>
        </fieldset>
    }
}
