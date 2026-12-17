use std::collections::BTreeMap;

use leptos::prelude::*;

use crate::{
    api::StudioSavePackCards,
    card_view::{CardView, PackFontsStyle},
    schema::{
        CameraFacing, CaptureMode, CardActionSpec, CardDef, CardEconomy, CardEffectSpec, CardKind,
        CardVarSpec, CheckpointDef, CheckpointMode, EvidenceShareMode, GpsRuleSpec, LoadedPack,
        PlayInputSpec, PlayInputType, ReviewerMode, TargetKind, TargetingSpec, VerifyCheckSpec,
        VerifyChoiceOption, VerifyChoiceSpec, VerifySpec,
    },
};

/// Generate the lowest unused `<prefix>-<n>` ID that doesn't collide with `existing` (B9).
fn next_unique_id<'a>(prefix: &str, existing: impl Iterator<Item = &'a str>) -> String {
    let set: std::collections::HashSet<&'a str> = existing.collect();
    let mut n = 1usize;
    loop {
        let candidate = format!("{prefix}-{n}");
        if !set.contains(candidate.as_str()) {
            return candidate;
        }
        n += 1;
    }
}

fn default_verify() -> VerifySpec {
    VerifySpec {
        capture: CaptureMode::Photo,
        camera_facing: CameraFacing::Any,
        audio: None,
        min_secs: None,
        max_secs: None,
        require_gps: false,
        gps_rule: None,
        reviewer: ReviewerMode::AiWithGmFallback,
        ai_rubric: Some("Approve if the live photo clearly completes the challenge.".to_string()),
        checks: Vec::new(),
        min_checks_pass: None,
        choice: None,
        anti_spoof: true,
        approve_threshold: None,
        reject_threshold: None,
        allow_appeal: true,
        share_evidence_with: EvidenceShareMode::None,
        gm_notes: None,
    }
}

fn new_blank_card(id: String, default_tpl: String) -> CardDef {
    CardDef {
        id,
        kind: CardKind::Challenge,
        category: "Tourist".to_string(),
        channel: None,
        template: default_tpl,
        front_image: None,
        back_image: None,
        title: "New Challenge".to_string(),
        body: "Describe what the team must do to complete this card.".to_string(),
        badge: Some("$50".to_string()),
        rarity: 25,
        can_backfire: true,
        copies: 1,
        tags: Vec::new(),
        checkpoint_mode: CheckpointMode::AnyOrder,
        economy: Some(CardEconomy {
            reward_cash: 50,
            reward_time_secs: 0,
            cost_cash: None,
        }),
        vars: BTreeMap::new(),
        verify: Some(default_verify()),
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

fn is_image_asset(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".webp")
        || lower.ends_with(".svg")
}

fn capture_to_str(c: CaptureMode) -> &'static str {
    match c {
        CaptureMode::Photo => "photo",
        CaptureMode::Video => "video",
        CaptureMode::Audio => "audio",
        CaptureMode::Gps => "gps",
        CaptureMode::Text => "text",
        CaptureMode::None => "none",
    }
}

fn capture_from_str(s: &str) -> CaptureMode {
    match s {
        "video" => CaptureMode::Video,
        "audio" => CaptureMode::Audio,
        "gps" => CaptureMode::Gps,
        "text" => CaptureMode::Text,
        "none" => CaptureMode::None,
        _ => CaptureMode::Photo,
    }
}

fn reviewer_to_str(r: ReviewerMode) -> &'static str {
    match r {
        ReviewerMode::AiWithGmFallback => "ai_with_gm_fallback",
        ReviewerMode::GmOnly => "gm_only",
        ReviewerMode::AutoGps => "auto_gps",
        ReviewerMode::Honor => "honor",
    }
}

fn reviewer_from_str(s: &str) -> ReviewerMode {
    match s {
        "gm_only" => ReviewerMode::GmOnly,
        "auto_gps" => ReviewerMode::AutoGps,
        "honor" => ReviewerMode::Honor,
        _ => ReviewerMode::AiWithGmFallback,
    }
}

#[component]
pub fn PackCardEditor(
    pack: LoadedPack,
    on_saved: Callback<LoadedPack>,
    dirty: RwSignal<bool>,
    selected_card_id: RwSignal<Option<String>>,
) -> impl IntoView {
    let pack_id = pack.manifest.pack.id.clone();
    let manifest = StoredValue::new(pack.manifest.clone());
    let image_assets = StoredValue::new(
        pack.assets
            .iter()
            .filter(|a| is_image_asset(a))
            .cloned()
            .collect::<Vec<_>>(),
    );

    // Preserve previously selected card across saves/reloads (R2).
    let initial_idx = selected_card_id
        .get_untracked()
        .and_then(|wanted| pack.cards.iter().position(|c| c.id == wanted))
        .or_else(|| (!pack.cards.is_empty()).then_some(0usize));
    let initial_tags = initial_idx
        .and_then(|i| pack.cards.get(i))
        .map(|c| c.tags.join(", "))
        .unwrap_or_default();

    let initial_cards = StoredValue::new(pack.cards.clone());
    let pack_rev = RwSignal::new(pack.revision.clone());
    let cards_sig = RwSignal::new(pack.cards.clone());
    let selected_idx = RwSignal::new(initial_idx);
    let tags_draft = RwSignal::new(initial_tags);
    let draft_gen = RwSignal::new(0u64);
    let submitted_gen = RwSignal::new(0u64);
    let search_q = RwSignal::new(String::new());
    let show_back = RwSignal::new(false);
    let saved_banner = RwSignal::new(Option::<(bool, String)>::None);
    let adv_json_err = RwSignal::new(Option::<String>::None);
    let adv_json_rev = RwSignal::new(0u64);
    let show_advanced = RwSignal::new(false);

    let save_cards = ServerAction::<StudioSavePackCards>::new();
    let save_pending = save_cards.pending();

    // Sync parent `selected_card_id` + raw `tags_draft` whenever the active card selection changes (B2, R2).
    Effect::new(move |_| {
        let idx = selected_idx.get();
        let list = cards_sig.get_untracked();
        if let Some(c) = idx.and_then(|i| list.get(i)) {
            selected_card_id.set(Some(c.id.clone()));
            tags_draft.set(c.tags.join(", "));
        } else {
            selected_card_id.set(None);
            tags_draft.set(String::new());
        }
    });

    Effect::new(move |_| {
        dirty.set(cards_sig.get() != initial_cards.get_value() || adv_json_err.get().is_some());
    });

    Effect::new(move |_| {
        if let Some(Ok(updated)) = save_cards.value().get() {
            initial_cards.set_value(updated.cards.clone());
            pack_rev.set(updated.revision.clone());
            // Only overwrite the active draft if the user hasn't typed more edits while saving (R2).
            let no_newer_edits = draft_gen.get_untracked() == submitted_gen.get_untracked();
            if no_newer_edits {
                cards_sig.set(updated.cards.clone());
                dirty.set(false);
            }
            let err_n = updated.validation.errors.len();
            if err_n == 0 {
                saved_banner.set(Some((true, "Saved cards.toml cleanly.".to_string())));
            } else {
                saved_banner.set(Some((
                    false,
                    format!(
                        "Saved cards.toml with {err_n} validation error(s) — fix them in the banner above before starting a game."
                    ),
                )));
            }
            if no_newer_edits {
                on_saved.run(updated);
            }
        }
    });

    let update_selected = move |f: Box<dyn FnOnce(&mut CardDef)>| {
        let Some(idx) = selected_idx.get_untracked() else {
            return;
        };
        draft_gen.update(|g| *g += 1);
        cards_sig.update(|list| {
            if let Some(c) = list.get_mut(idx) {
                f(c);
                selected_card_id.set(Some(c.id.clone()));
            }
        });
    };

    let pid_save = pack_id.clone();
    let pid_preview = pack_id;

    view! {
        <div class="space-y-5">
            {move || match save_cards.value().get() {
                Some(Err(e)) => view! { <div class="alert-error">{format!("{e}")}</div> }.into_any(),
                _ => ().into_any(),
            }}
            {move || saved_banner.get().map(|(ok, m)| {
                let cls = if ok { "alert-success" } else { "alert-warning" };
                view! { <div class=cls>{m}</div> }
            })}

            <div class="flex flex-wrap items-center justify-between gap-2 card py-4">
                <div class="flex flex-wrap items-center gap-2">
                    <button
                        type="button"
                        class="btn-secondary py-1.5 text-xs"
                        on:click=move |_| {
                            if adv_json_err.get_untracked().is_some() {
                                return;
                            }
                            let default_tpl = manifest
                                .with_value(|m| m.templates.keys().next().cloned())
                                .unwrap_or_else(|| "challenge_default".to_string());
                            let mut next_idx = 0;
                            draft_gen.update(|g| *g += 1);
                            cards_sig.update(|list| {
                                let new_id = next_unique_id("new-card", list.iter().map(|c| c.id.as_str()));
                                next_idx = list.len();
                                list.push(new_blank_card(new_id, default_tpl));
                            });
                            selected_idx.set(Some(next_idx));
                        }
                    >
                        "+ New Card"
                    </button>
                    <button
                        type="button"
                        class="btn-ghost py-1.5 text-xs"
                        on:click=move |_| {
                            let Some(idx) = selected_idx.get_untracked() else {
                                return;
                            };
                            let mut next_idx = idx;
                            cards_sig.update(|list| {
                                if let Some(mut cloned) = list.get(idx).cloned() {
                                    let base_id = format!("{}-copy", cloned.id);
                                    let mut candidate = base_id.clone();
                                    let mut n = 2usize;
                                    while list.iter().any(|c| c.id == candidate) {
                                        candidate = format!("{base_id}-{n}");
                                        n += 1;
                                    }
                                    cloned.id = candidate;
                                    cloned.title = format!("{} (Copy)", cloned.title);
                                    next_idx = list.len();
                                    list.push(cloned);
                                }
                            });
                            selected_idx.set(Some(next_idx));
                        }
                    >
                        "Duplicate Selected"
                    </button>
                    <button
                        type="button"
                        class="btn-danger-ghost py-1.5 text-xs"
                        on:click=move |_| {
                            let Some(idx) = selected_idx.get_untracked() else {
                                return;
                            };
                            cards_sig.update(|list| {
                                if idx < list.len() {
                                    list.remove(idx);
                                }
                            });
                            let len = cards_sig.get_untracked().len();
                            selected_idx.set(if len == 0 { None } else { Some(idx.min(len - 1)) });
                        }
                    >
                        "Delete Selected"
                    </button>
                </div>

                <button
                    type="button"
                    disabled=move || save_pending.get() || adv_json_err.get().is_some()
                    title=move || {
                        if adv_json_err.get().is_some() {
                            "Fix the Advanced JSON syntax error before saving"
                        } else {
                            ""
                        }
                    }
                    class="btn-primary w-auto"
                    on:click=move |_| {
                        if adv_json_err.get_untracked().is_some() {
                            return;
                        }
                        saved_banner.set(None);
                        submitted_gen.set(draft_gen.get_untracked());
                        save_cards.dispatch(StudioSavePackCards {
                            pack_id: pid_save.clone(),
                            cards: cards_sig.get_untracked(),
                            expected_rev: Some(pack_rev.get_untracked()),
                        });
                    }
                >
                    {move || {
                        if save_pending.get() {
                            "Saving..."
                        } else if adv_json_err.get().is_some() {
                            "Fix JSON Error to Save"
                        } else {
                            "Save All Cards (cards.toml)"
                        }
                    }}
                </button>
            </div>

            <div class="grid grid-cols-1 gap-6 lg:grid-cols-12 items-start">
                // Left: Card list sidebar
                <aside class="card space-y-3 lg:col-span-3">
                    <input
                        type="text"
                        placeholder="Search cards..."
                        class="input mt-0 py-1.5 text-xs"
                        prop:value=move || search_q.get()
                        on:input=move |ev| search_q.set(event_target_value(&ev))
                    />
                    <div class="scroll-list max-h-[650px]">
                        {move || {
                            let q = search_q.get().trim().to_ascii_lowercase();
                            let list = cards_sig.get();
                            if list.is_empty() {
                                return view! { <p class="empty-state text-xs">"No cards yet."</p> }.into_any();
                            }
                            list.into_iter()
                                .enumerate()
                                .filter(|(_, c)| {
                                    q.is_empty()
                                        || c.title.to_ascii_lowercase().contains(&q)
                                        || c.id.to_ascii_lowercase().contains(&q)
                                        || c.category.to_ascii_lowercase().contains(&q)
                                })
                                .map(|(idx, c)| {
                                    let kind_badge = match c.kind {
                                        CardKind::Challenge => ("C", "badge-cyan"),
                                        CardKind::Curse => ("X", "badge-rose"),
                                        CardKind::Powerup => ("P", "badge-amber"),
                                    };
                                    view! {
                                        <div
                                            class=move || {
                                                if selected_idx.get() == Some(idx) {
                                                    "list-item-selected cursor-pointer py-2 px-3"
                                                } else {
                                                    "list-item-interactive cursor-pointer py-2 px-3"
                                                }
                                            }
                                            on:click=move |_| {
                                                // Don't silently discard a broken Advanced JSON draft on card switch (B3).
                                                if adv_json_err.get_untracked().is_some() {
                                                    adv_json_err.set(Some(
                                                        "Fix or click 'Revert JSON' in the Advanced JSON drawer before switching cards."
                                                            .to_string(),
                                                    ));
                                                    return;
                                                }
                                                selected_idx.set(Some(idx));
                                            }
                                        >
                                            <div class="min-w-0">
                                                <div class="flex items-center gap-1.5">
                                                    <span class=kind_badge.1>{kind_badge.0}</span>
                                                    <span class="truncate text-xs font-semibold text-slate-100">
                                                        {c.title}
                                                    </span>
                                                </div>
                                                <p class="truncate meta-text">{format!("{} · R{}", c.id, c.rarity)}</p>
                                            </div>
                                        </div>
                                    }
                                })
                                .collect_view()
                                .into_any()
                        }}
                    </div>
                </aside>

                // Center: Card form editor
                <div class="space-y-5 lg:col-span-6">
                    {move || {
                        let Some(idx) = selected_idx.get() else {
                            return view! {
                                <section class="card">
                                    <p class="empty-state">"Select a card on the left or click '+ New Card'."</p>
                                </section>
                            }
                            .into_any();
                        };
                        let Some(card) = cards_sig.get().get(idx).cloned() else {
                            return ().into_any();
                        };

                        let template_keys: Vec<String> =
                            manifest.with_value(|m| m.templates.keys().cloned().collect());
                        let channels_list: Vec<(String, String)> = manifest.with_value(|m| {
                            m.effective_channels()
                                .into_iter()
                                .map(|(k, c)| (k, c.name))
                                .collect()
                        });
                        let imgs = image_assets.get_value();

                        let econ = card.economy.clone().unwrap_or_default();
                        let verify_mode = if !card.checkpoints.is_empty() {
                            "checkpoints"
                        } else if card.verify.is_some() {
                            "single"
                        } else {
                            "none"
                        };

                        let card_for_adv = card.clone();

                        view! {
                            <div class="space-y-5">
                                // 1. Identity, Artwork & Copy
                                <section class="card space-y-4">
                                    <p class="field-label">"Card Basics & Artwork"</p>
                                    <div class="grid grid-cols-1 gap-3 sm:grid-cols-3">
                                        <label class="field-label">
                                            "Card ID"
                                            <input
                                                type="text"
                                                class="input py-1.5 text-xs font-mono"
                                                prop:value=card.id.clone()
                                                on:input=move |ev| {
                                                    let v = event_target_value(&ev);
                                                    update_selected(Box::new(move |c| c.id = v));
                                                }
                                            />
                                        </label>

                                        <label class="field-label">
                                            "Kind"
                                            <select
                                                class="input py-1.5 text-xs"
                                                prop:value=match card.kind {
                                                    CardKind::Challenge => "challenge",
                                                    CardKind::Curse => "curse",
                                                    CardKind::Powerup => "powerup",
                                                }
                                                on:change=move |ev| {
                                                    let k = match event_target_value(&ev).as_str() {
                                                        "curse" => CardKind::Curse,
                                                        "powerup" => CardKind::Powerup,
                                                        _ => CardKind::Challenge,
                                                    };
                                                    update_selected(Box::new(move |c| c.kind = k));
                                                }
                                            >
                                                <option value="challenge">"Challenge"</option>
                                                <option value="curse">"Curse"</option>
                                                <option value="powerup">"Power-Up"</option>
                                            </select>
                                        </label>

                                        <label class="field-label">
                                            "Category"
                                            <input
                                                type="text"
                                                class="input py-1.5 text-xs"
                                                prop:value=card.category.clone()
                                                on:input=move |ev| {
                                                    let v = event_target_value(&ev);
                                                    update_selected(Box::new(move |c| c.category = v));
                                                }
                                            />
                                        </label>
                                    </div>

                                    <div class="grid grid-cols-1 gap-3 sm:grid-cols-3">
                                        <label class="field-label">
                                            "Template"
                                            <select
                                                class="input py-1.5 text-xs font-mono"
                                                prop:value=card.template.clone()
                                                on:change=move |ev| {
                                                    let v = event_target_value(&ev);
                                                    update_selected(Box::new(move |c| c.template = v));
                                                }
                                            >
                                                {template_keys
                                                    .into_iter()
                                                    .map(|tk| {
                                                        let tk_lbl = tk.clone();
                                                        view! { <option value=tk>{tk_lbl}</option> }
                                                    })
                                                    .collect_view()}
                                            </select>
                                        </label>

                                        <label class="field-label">
                                            "Curse Channel"
                                            <select
                                                class="input py-1.5 text-xs"
                                                prop:value=card.channel.clone().unwrap_or_default()
                                                on:change=move |ev| {
                                                    let v = event_target_value(&ev);
                                                    let opt = (!v.is_empty()).then_some(v);
                                                    update_selected(Box::new(move |c| c.channel = opt));
                                                }
                                            >
                                                <option value="">"None"</option>
                                                {channels_list
                                                    .into_iter()
                                                    .map(|(ck, cname)| {
                                                        view! { <option value=ck.clone()>{format!("{cname} ({ck})")}</option> }
                                                    })
                                                    .collect_view()}
                                            </select>
                                        </label>

                                        <label class="field-label">
                                            "Badge Text"
                                            <input
                                                type="text"
                                                placeholder="$50 / R75 / Curse!"
                                                class="input py-1.5 text-xs font-mono"
                                                prop:value=card.badge.clone().unwrap_or_default()
                                                on:input=move |ev| {
                                                    let v = event_target_value(&ev);
                                                    let opt = (!v.trim().is_empty()).then_some(v);
                                                    update_selected(Box::new(move |c| c.badge = opt));
                                                }
                                            />
                                        </label>
                                    </div>

                                    <label class="field-label">
                                        "Title"
                                        <input
                                            type="text"
                                            class="input py-1.5 text-sm font-semibold"
                                            prop:value=card.title.clone()
                                            on:input=move |ev| {
                                                let v = event_target_value(&ev);
                                                update_selected(Box::new(move |c| c.title = v));
                                            }
                                        />
                                    </label>

                                    <label class="field-label">
                                        "Card Body (supports {{var}} & {{current_time}})"
                                        <textarea
                                            class="textarea min-h-20 text-xs"
                                            prop:value=card.body.clone()
                                            on:input=move |ev| {
                                                let v = event_target_value(&ev);
                                                update_selected(Box::new(move |c| c.body = v));
                                            }
                                        ></textarea>
                                    </label>

                                    <div class="grid grid-cols-1 gap-3 sm:grid-cols-3 items-center">
                                        <label class="field-label">
                                            {format!("Rarity ({} / 100)", card.rarity)}
                                            <input
                                                type="range"
                                                min="1"
                                                max="100"
                                                class="mt-2 w-full"
                                                prop:value=card.rarity.to_string()
                                                on:input=move |ev| {
                                                    if let Ok(v) = event_target_value(&ev).parse::<u8>() {
                                                        update_selected(Box::new(move |c| c.rarity = v));
                                                    }
                                                }
                                            />
                                        </label>

                                        <label class="field-label">
                                            "Deck Copies"
                                            <input
                                                type="number"
                                                min="1"
                                                max="50"
                                                class="input py-1.5 text-xs font-mono"
                                                prop:value=card.copies.to_string()
                                                on:input=move |ev| {
                                                    if let Ok(v) = event_target_value(&ev).parse::<u16>() {
                                                        update_selected(Box::new(move |c| c.copies = v.max(1)));
                                                    }
                                                }
                                            />
                                        </label>

                                        <label class="inline-flex items-center gap-2 pt-4 text-xs text-slate-300 cursor-pointer">
                                            <input
                                                type="checkbox"
                                                prop:checked=card.can_backfire
                                                on:change=move |ev| {
                                                    let b = event_target_checked(&ev);
                                                    update_selected(Box::new(move |c| c.can_backfire = b));
                                                }
                                            />
                                            "Can Backfire (Curse Shop)"
                                        </label>
                                    </div>

                                    // Optional per-card image overrides + tags
                                    <div class="grid grid-cols-1 gap-3 sm:grid-cols-3">
                                        <label class="field-label">
                                            "Front Override (optional)"
                                            <select
                                                class="input py-1.5 text-xs font-mono"
                                                prop:value=card.front_image.clone().unwrap_or_default()
                                                on:change=move |ev| {
                                                    let v = event_target_value(&ev);
                                                    let opt = (!v.is_empty()).then_some(v);
                                                    update_selected(Box::new(move |c| c.front_image = opt));
                                                }
                                            >
                                                <option value="">"Use template default"</option>
                                                {imgs
                                                    .iter()
                                                    .map(|a| view! { <option value=a.clone()>{a.clone()}</option> })
                                                    .collect_view()}
                                            </select>
                                        </label>

                                        <label class="field-label">
                                            "Back Override (optional)"
                                            <select
                                                class="input py-1.5 text-xs font-mono"
                                                prop:value=card.back_image.clone().unwrap_or_default()
                                                on:change=move |ev| {
                                                    let v = event_target_value(&ev);
                                                    let opt = (!v.is_empty()).then_some(v);
                                                    update_selected(Box::new(move |c| c.back_image = opt));
                                                }
                                            >
                                                <option value="">"Use template default"</option>
                                                {imgs
                                                    .iter()
                                                    .map(|a| view! { <option value=a.clone()>{a.clone()}</option> })
                                                    .collect_view()}
                                            </select>
                                        </label>

                                        <label class="field-label">
                                            "Tags (comma-separated)"
                                            <input
                                                type="text"
                                                placeholder="outdoor, travel, timed"
                                                class="input py-1.5 text-xs font-mono"
                                                prop:value=move || tags_draft.get()
                                                on:input=move |ev| {
                                                    // Keep raw text while typing so commas are never stripped mid-word (B2).
                                                    tags_draft.set(event_target_value(&ev));
                                                }
                                                on:change=move |_| {
                                                    let tags: Vec<String> = tags_draft
                                                        .get_untracked()
                                                        .split(',')
                                                        .map(|s| s.trim().to_string())
                                                        .filter(|s| !s.is_empty())
                                                        .collect();
                                                    tags_draft.set(tags.join(", "));
                                                    update_selected(Box::new(move |c| c.tags = tags));
                                                }
                                            />
                                        </label>
                                    </div>
                                </section>

                                // 2. Economy shorthand
                                <section class="card space-y-3">
                                    <p class="field-label">"Economy Shorthand ([cards.economy])"</p>
                                    <div class="grid grid-cols-1 gap-3 sm:grid-cols-3">
                                        <label class="field-label">
                                            "Reward Cash ($)"
                                            <input
                                                type="number"
                                                class="input py-1.5 text-xs font-mono"
                                                prop:value=econ.reward_cash.to_string()
                                                on:input=move |ev| {
                                                    let raw = event_target_value(&ev);
                                                    // Clearing the field sets 0 instead of silently keeping the old value (B1).
                                                    let parsed = if raw.trim().is_empty() {
                                                        Some(0)
                                                    } else {
                                                        raw.trim().parse::<i64>().ok()
                                                    };
                                                    if let Some(v) = parsed {
                                                        update_selected(Box::new(move |c| {
                                                            let e = c.economy.get_or_insert_with(Default::default);
                                                            e.reward_cash = v;
                                                        }));
                                                    }
                                                }
                                            />
                                        </label>
                                        <label class="field-label">
                                            "Reward Time (sec)"
                                            <input
                                                type="number"
                                                class="input py-1.5 text-xs font-mono"
                                                prop:value=econ.reward_time_secs.to_string()
                                                on:input=move |ev| {
                                                    let raw = event_target_value(&ev);
                                                    let parsed = if raw.trim().is_empty() {
                                                        Some(0)
                                                    } else {
                                                        raw.trim().parse::<i64>().ok()
                                                    };
                                                    if let Some(v) = parsed {
                                                        update_selected(Box::new(move |c| {
                                                            let e = c.economy.get_or_insert_with(Default::default);
                                                            e.reward_time_secs = v;
                                                        }));
                                                    }
                                                }
                                            />
                                        </label>
                                        <label class="field-label">
                                            "Fixed Cost Cash ($)"
                                            <input
                                                type="number"
                                                placeholder="Optional"
                                                class="input py-1.5 text-xs font-mono"
                                                prop:value=econ.cost_cash.map(|v| v.to_string()).unwrap_or_default()
                                                on:input=move |ev| {
                                                    let raw = event_target_value(&ev);
                                                    let opt = raw.trim().parse::<i64>().ok();
                                                    update_selected(Box::new(move |c| {
                                                        let e = c.economy.get_or_insert_with(Default::default);
                                                        e.cost_cash = opt;
                                                    }));
                                                }
                                            />
                                        </label>
                                    </div>
                                </section>

                                // 3. Verification Builder (None / Single-Step / Multi-Checkpoint)
                                <section class="card space-y-4">
                                    <div class="flex flex-wrap items-center justify-between gap-2">
                                        <p class="field-label">"Verification Pipeline"</p>
                                        <div class="flex items-center gap-1.5">
                                            {[("none", "None"), ("single", "Single Verify"), ("checkpoints", "Checkpoints")]
                                                .into_iter()
                                                .map(|(m, lbl)| {
                                                    let active = verify_mode == m;
                                                    view! {
                                                        <button
                                                            type="button"
                                                            class=if active { "badge-cyan cursor-pointer" } else { "badge-muted cursor-pointer" }
                                                            on:click=move |_| {
                                                                update_selected(Box::new(move |c| match m {
                                                                    "none" => {
                                                                        c.verify = None;
                                                                        c.checkpoints.clear();
                                                                    }
                                                                    "single" => {
                                                                        // Preserve Step 1's verify config instead of wiping it (B4).
                                                                        let preserved = c.verify.take().or_else(|| {
                                                                            c.checkpoints.first().map(|cp| cp.verify.clone())
                                                                        });
                                                                        c.checkpoints.clear();
                                                                        c.verify = Some(preserved.unwrap_or_else(default_verify));
                                                                    }
                                                                    "checkpoints" => {
                                                                        // Carry existing single verify into Step 1 instead of wiping it (B4).
                                                                        let preserved = c.verify.take();
                                                                        if c.checkpoints.is_empty() {
                                                                            c.checkpoints.push(CheckpointDef {
                                                                                id: "step-1".to_string(),
                                                                                label: "Checkpoint 1".to_string(),
                                                                                reward_cash: None,
                                                                                verify: preserved.unwrap_or_else(default_verify),
                                                                            });
                                                                        }
                                                                    }
                                                                    _ => {}
                                                                }));
                                                            }
                                                        >
                                                            {lbl}
                                                        </button>
                                                    }
                                                })
                                                .collect_view()}
                                        </div>
                                    </div>

                                    {match verify_mode {
                                        "single" => {
                                            let v = card.verify.clone().unwrap_or_else(default_verify);
                                            view! {
                                                <SingleVerifyEditor
                                                    verify=v
                                                    update_selected=Callback::new(move |f: Box<dyn FnOnce(&mut VerifySpec)>| {
                                                        update_selected(Box::new(move |c| {
                                                            let ver = c.verify.get_or_insert_with(default_verify);
                                                            f(ver);
                                                        }));
                                                    })
                                                />
                                            }
                                            .into_any()
                                        }
                                        "checkpoints" => {
                                            let cps = card.checkpoints.clone();
                                            let mode = card.checkpoint_mode;
                                            view! {
                                                <div class="space-y-3">
                                                    <div class="flex flex-wrap items-center justify-between gap-2">
                                                        <label class="field-label flex items-center gap-2">
                                                            <span>"Order:"</span>
                                                            <select
                                                                class="input mt-0 w-auto py-1 text-xs"
                                                                prop:value=match mode {
                                                                    CheckpointMode::AnyOrder => "any_order",
                                                                    CheckpointMode::Sequential => "sequential",
                                                                }
                                                                on:change=move |ev| {
                                                                    let cm = if event_target_value(&ev) == "sequential" {
                                                                        CheckpointMode::Sequential
                                                                    } else {
                                                                        CheckpointMode::AnyOrder
                                                                    };
                                                                    update_selected(Box::new(move |c| c.checkpoint_mode = cm));
                                                                }
                                                            >
                                                                <option value="any_order">"Any order"</option>
                                                                <option value="sequential">"Sequential"</option>
                                                            </select>
                                                        </label>
                                                        <button
                                                            type="button"
                                                            class="btn-secondary py-1 text-xs"
                                                            on:click=move |_| {
                                                                update_selected(Box::new(|c| {
                                                                    let new_id = next_unique_id(
                                                                        "step",
                                                                        c.checkpoints.iter().map(|cp| cp.id.as_str()),
                                                                    );
                                                                    let num = c.checkpoints.len() + 1;
                                                                    c.checkpoints.push(CheckpointDef {
                                                                        id: new_id,
                                                                        label: format!("Checkpoint {num}"),
                                                                        reward_cash: None,
                                                                        verify: default_verify(),
                                                                    });
                                                                }));
                                                            }
                                                        >
                                                            "+ Add Checkpoint"
                                                        </button>
                                                    </div>

                                                    {cps
                                                        .into_iter()
                                                        .enumerate()
                                                        .map(|(ci, cp)| {
                                                            view! {
                                                                <div class="card-subtle space-y-2.5">
                                                                    <div class="flex items-center justify-between gap-2">
                                                                        <span class="badge-muted font-mono">{format!("#{}", ci + 1)}</span>
                                                                        <button
                                                                            type="button"
                                                                            class="btn-danger-ghost py-0.5 text-xs"
                                                                            on:click=move |_| {
                                                                                update_selected(Box::new(move |c| {
                                                                                    if ci < c.checkpoints.len() {
                                                                                        c.checkpoints.remove(ci);
                                                                                    }
                                                                                }));
                                                                            }
                                                                        >
                                                                            "Remove"
                                                                        </button>
                                                                    </div>
                                                                    <div class="grid grid-cols-1 gap-2 sm:grid-cols-3">
                                                                        <input
                                                                            type="text"
                                                                            placeholder="checkpoint-id"
                                                                            class="input mt-0 py-1.5 text-xs font-mono"
                                                                            prop:value=cp.id
                                                                            on:input=move |ev| {
                                                                                let val = event_target_value(&ev);
                                                                                update_selected(Box::new(move |c| {
                                                                                    if let Some(ch) = c.checkpoints.get_mut(ci) {
                                                                                        ch.id = val;
                                                                                    }
                                                                                }));
                                                                            }
                                                                        />
                                                                        <input
                                                                            type="text"
                                                                            placeholder="Label"
                                                                            class="input mt-0 py-1.5 text-xs"
                                                                            prop:value=cp.label
                                                                            on:input=move |ev| {
                                                                                let val = event_target_value(&ev);
                                                                                update_selected(Box::new(move |c| {
                                                                                    if let Some(ch) = c.checkpoints.get_mut(ci) {
                                                                                        ch.label = val;
                                                                                    }
                                                                                }));
                                                                            }
                                                                        />
                                                                        <input
                                                                            type="number"
                                                                            placeholder="Step reward $ (opt)"
                                                                            class="input mt-0 py-1.5 text-xs font-mono"
                                                                            prop:value=cp.reward_cash.map(|v| v.to_string()).unwrap_or_default()
                                                                            on:input=move |ev| {
                                                                                let raw = event_target_value(&ev);
                                                                                let opt = raw.trim().parse::<i64>().ok();
                                                                                update_selected(Box::new(move |c| {
                                                                                    if let Some(ch) = c.checkpoints.get_mut(ci) {
                                                                                        ch.reward_cash = opt;
                                                                                    }
                                                                                }));
                                                                            }
                                                                        />
                                                                    </div>
                                                                    <div class="grid grid-cols-2 gap-2">
                                                                        <select
                                                                            class="input mt-0 py-1.5 text-xs"
                                                                            prop:value=capture_to_str(cp.verify.capture)
                                                                            on:change=move |ev| {
                                                                                let cap = capture_from_str(&event_target_value(&ev));
                                                                                update_selected(Box::new(move |c| {
                                                                                    if let Some(ch) = c.checkpoints.get_mut(ci) {
                                                                                        ch.verify.capture = cap;
                                                                                    }
                                                                                }));
                                                                            }
                                                                        >
                                                                            <option value="photo">"Photo"</option>
                                                                            <option value="video">"Video"</option>
                                                                            <option value="audio">"Audio"</option>
                                                                            <option value="gps">"GPS"</option>
                                                                            <option value="text">"Text"</option>
                                                                            <option value="none">"None"</option>
                                                                        </select>
                                                                        <select
                                                                            class="input mt-0 py-1.5 text-xs"
                                                                            prop:value=reviewer_to_str(cp.verify.reviewer)
                                                                            on:change=move |ev| {
                                                                                let rev = reviewer_from_str(&event_target_value(&ev));
                                                                                update_selected(Box::new(move |c| {
                                                                                    if let Some(ch) = c.checkpoints.get_mut(ci) {
                                                                                        ch.verify.reviewer = rev;
                                                                                    }
                                                                                }));
                                                                            }
                                                                        >
                                                                            <option value="ai_with_gm_fallback">"AI + GM Fallback"</option>
                                                                            <option value="gm_only">"GM Only"</option>
                                                                            <option value="auto_gps">"Auto GPS"</option>
                                                                            <option value="honor">"Honor"</option>
                                                                        </select>
                                                                    </div>
                                                                    {matches!(cp.verify.capture, CaptureMode::Video | CaptureMode::Audio).then(|| {
                                                                        let audio_on = cp.verify.audio.unwrap_or(false);
                                                                        let min_s = cp.verify.min_secs.map(|v| v.to_string()).unwrap_or_default();
                                                                        let max_s = cp.verify.max_secs.map(|v| v.to_string()).unwrap_or_default();
                                                                        view! {
                                                                            <div class="grid grid-cols-3 gap-2 items-center">
                                                                                <label class="inline-flex items-center gap-1.5 text-xs text-slate-300 cursor-pointer">
                                                                                    <input
                                                                                        type="checkbox"
                                                                                        prop:checked=audio_on
                                                                                        on:change=move |ev| {
                                                                                            let b = event_target_checked(&ev);
                                                                                            update_selected(Box::new(move |c| {
                                                                                                if let Some(ch) = c.checkpoints.get_mut(ci) {
                                                                                                    ch.verify.audio = Some(b);
                                                                                                }
                                                                                            }));
                                                                                        }
                                                                                    />
                                                                                    "Audio"
                                                                                </label>
                                                                                <input
                                                                                    type="number"
                                                                                    min="1"
                                                                                    placeholder="Min sec"
                                                                                    class="input mt-0 py-1 text-xs font-mono"
                                                                                    prop:value=min_s
                                                                                    on:input=move |ev| {
                                                                                        let opt = event_target_value(&ev).trim().parse::<u16>().ok();
                                                                                        update_selected(Box::new(move |c| {
                                                                                            if let Some(ch) = c.checkpoints.get_mut(ci) {
                                                                                                ch.verify.min_secs = opt;
                                                                                            }
                                                                                        }));
                                                                                    }
                                                                                />
                                                                                <input
                                                                                    type="number"
                                                                                    min="1"
                                                                                    placeholder="Max sec"
                                                                                    class="input mt-0 py-1 text-xs font-mono"
                                                                                    prop:value=max_s
                                                                                    on:input=move |ev| {
                                                                                        let opt = event_target_value(&ev).trim().parse::<u16>().ok();
                                                                                        update_selected(Box::new(move |c| {
                                                                                            if let Some(ch) = c.checkpoints.get_mut(ci) {
                                                                                                ch.verify.max_secs = opt;
                                                                                            }
                                                                                        }));
                                                                                    }
                                                                                />
                                                                            </div>
                                                                        }
                                                                    })}
                                                                    <textarea
                                                                        placeholder="AI rubric (supports {{var}} & {{current_time}})"
                                                                        class="textarea mt-0 min-h-14 py-1.5 text-xs"
                                                                        prop:value=cp.verify.ai_rubric.unwrap_or_default()
                                                                        on:input=move |ev| {
                                                                            let val = event_target_value(&ev);
                                                                            let opt = (!val.trim().is_empty()).then_some(val);
                                                                            update_selected(Box::new(move |c| {
                                                                                if let Some(ch) = c.checkpoints.get_mut(ci) {
                                                                                    ch.verify.ai_rubric = opt;
                                                                                }
                                                                            }));
                                                                        }
                                                                    ></textarea>
                                                                    <input
                                                                        type="text"
                                                                        placeholder="Private GM notes for this step (optional)"
                                                                        class="input mt-0 py-1 text-xs"
                                                                        prop:value=cp.verify.gm_notes.unwrap_or_default()
                                                                        on:input=move |ev| {
                                                                            let val = event_target_value(&ev);
                                                                            let opt = (!val.trim().is_empty()).then_some(val);
                                                                            update_selected(Box::new(move |c| {
                                                                                if let Some(ch) = c.checkpoints.get_mut(ci) {
                                                                                    ch.verify.gm_notes = opt;
                                                                                }
                                                                            }));
                                                                        }
                                                                    />
                                                                </div>
                                                            }
                                                        })
                                                        .collect_view()}
                                                </div>
                                            }
                                            .into_any()
                                        }
                                        _ => view! {
                                            <p class="meta-text">"No verification step (typical for instant curses & power-ups)."</p>
                                        }
                                        .into_any(),
                                    }}
                                </section>

                                // 4. Quick Presets & Full JSON Drawer for Effects / Actions / Vars / Play Inputs
                                <section class="card space-y-3">
                                    <div class="flex flex-wrap items-center justify-between gap-2">
                                        <p class="field-label">"Effects, Actions, Vars & Play Inputs"</p>
                                        <button
                                            type="button"
                                            class="btn-ghost py-1 text-xs"
                                            on:click=move |_| show_advanced.update(|v| *v = !*v)
                                        >
                                            {move || if show_advanced.get() { "Hide Raw JSON" } else { "Edit Full Card JSON" }}
                                        </button>
                                    </div>

                                    <div class="flex flex-wrap gap-1.5">
                                        <button
                                            type="button"
                                            class="badge-emerald cursor-pointer"
                                            on:click=move |_| {
                                                update_selected(Box::new(|c| {
                                                    c.on_complete.push(CardActionSpec::GrantCurseCard {
                                                        risk_free: true,
                                                        rarity_min: Some(20),
                                                        rarity_max: Some(80),
                                                    });
                                                }));
                                            }
                                        >
                                            "+ Risk-Free Curse Reward"
                                        </button>
                                        <button
                                            type="button"
                                            class="badge-rose cursor-pointer"
                                            on:click=move |_| {
                                                let has_curse_tpl = manifest
                                                    .with_value(|m| m.templates.contains_key("curse_default"));
                                                update_selected(Box::new(move |c| {
                                                    // Complete, role-appropriate Fragile Box curse recipe (B5).
                                                    c.kind = CardKind::Curse;
                                                    if has_curse_tpl {
                                                        c.template = "curse_default".to_string();
                                                    }
                                                    c.channel = Some("box_movement".to_string());
                                                    c.can_backfire = false;
                                                    c.economy = None;
                                                    c.verify = None;
                                                    c.checkpoints.clear();
                                                    c.targeting = Some(TargetingSpec {
                                                        target: TargetKind::Hunted,
                                                        duration_secs: Some(300),
                                                    });
                                                    if !c.effects.iter().any(|e| matches!(e, CardEffectSpec::BoxFragile { .. })) {
                                                        c.effects.push(CardEffectSpec::BoxFragile {
                                                            warmup_secs: 15,
                                                            duration_secs: 300,
                                                            max_accel_mg: 1200,
                                                            max_gyro_dps: 0,
                                                        });
                                                    }
                                                    if c.on_violation.is_empty() {
                                                        c.on_violation.push(CardActionSpec::AddTimeSecs {
                                                            target: Some(TargetKind::Hunted),
                                                            delta: -120,
                                                            reason: Some("Fragile Box shock violation".to_string()),
                                                        });
                                                    }
                                                }));
                                            }
                                        >
                                            "Recipe: Fragile Box Curse"
                                        </button>
                                        <button
                                            type="button"
                                            class="badge-amber cursor-pointer"
                                            on:click=move |_| {
                                                update_selected(Box::new(|c| {
                                                    c.on_play.push(CardActionSpec::PlaceCall {
                                                        target: TargetKind::Hunted,
                                                        clip: "alert_tone.wav".to_string(),
                                                        fallback_sms: Some("CURSE ALERT!".to_string()),
                                                    });
                                                }));
                                            }
                                        >
                                            "+ VoLTE Alert Call"
                                        </button>
                                        <button
                                            type="button"
                                            class="badge-cyan cursor-pointer"
                                            on:click=move |_| {
                                                update_selected(Box::new(|c| {
                                                    c.vars.entry("item".to_string()).or_insert_with(|| CardVarSpec {
                                                        pick: Some(vec!["red postbox".into(), "yellow umbrella".into()]),
                                                        pattern: None,
                                                    });
                                                }));
                                            }
                                        >
                                            "+ {{item}} Var Pool"
                                        </button>
                                        <button
                                            type="button"
                                            class="badge-violet cursor-pointer"
                                            on:click=move |_| {
                                                update_selected(Box::new(|c| {
                                                    c.play_inputs.push(PlayInputSpec {
                                                        key: "bearing_deg".to_string(),
                                                        label: "Direction".to_string(),
                                                        input_type: PlayInputType::Direction,
                                                        min: Some(0.0),
                                                        max: Some(359.0),
                                                    });
                                                }));
                                            }
                                        >
                                            "+ Direction Input"
                                        </button>
                                    </div>

                                    <p class="meta-text">
                                        {format!(
                                            "{} vars · {} play inputs · {} effects · {} on_play · {} on_complete · {} on_violation · {} on_expire",
                                            card.vars.len(),
                                            card.play_inputs.len(),
                                            card.effects.len(),
                                            card.on_play.len(),
                                            card.on_complete.len(),
                                            card.on_violation.len(),
                                            card.on_expire.len(),
                                        )}
                                    </p>

                                    <Show when=move || show_advanced.get()>
                                        {
                                            let pretty = serde_json::to_string_pretty(&card_for_adv)
                                                .unwrap_or_default();
                                            view! {
                                                <div class="space-y-2">
                                                    {move || adv_json_err.get().map(|e| view! {
                                                        <div class="alert-error flex flex-wrap items-center justify-between gap-2 text-xs">
                                                            <span>{e}</span>
                                                            <button
                                                                type="button"
                                                                class="btn-ghost py-0.5 text-xs shrink-0"
                                                                on:click=move |_| {
                                                                    adv_json_err.set(None);
                                                                    adv_json_rev.update(|n| *n += 1);
                                                                }
                                                            >
                                                                "Revert JSON"
                                                            </button>
                                                        </div>
                                                    })}
                                                    {move || {
                                                        let _rev = adv_json_rev.get();
                                                        let val = pretty.clone();
                                                        view! {
                                                            <textarea
                                                                class="textarea min-h-56 font-mono text-[11px]"
                                                                prop:value=val
                                                                on:change=move |ev| {
                                                                    let raw = event_target_value(&ev);
                                                                    match serde_json::from_str::<CardDef>(&raw) {
                                                                        Ok(parsed) => {
                                                                            adv_json_err.set(None);
                                                                            update_selected(Box::new(move |c| *c = parsed));
                                                                        }
                                                                        Err(e) => adv_json_err.set(Some(format!("Invalid JSON: {e}"))),
                                                                    }
                                                                }
                                                            ></textarea>
                                                        }
                                                    }}
                                                </div>
                                            }
                                        }
                                    </Show>
                                </section>
                            </div>
                        }
                        .into_any()
                    }}
                </div>

                // Right: Sticky live CardView preview
                <aside class="card space-y-4 lg:col-span-3 lg:sticky lg:top-6">
                    <div class="flex items-center justify-between gap-2">
                        <p class="field-label">"Live Card Preview"</p>
                        <button
                            type="button"
                            class="btn-ghost py-1 text-xs"
                            on:click=move |_| show_back.update(|b| *b = !*b)
                        >
                            {move || if show_back.get() { "Front" } else { "Back" }}
                        </button>
                    </div>

                    {move || {
                        let Some(idx) = selected_idx.get() else {
                            return view! { <p class="empty-state text-xs">"No card selected."</p> }.into_any();
                        };
                        let Some(card) = cards_sig.get().get(idx).cloned() else {
                            return ().into_any();
                        };
                        let m = manifest.get_value();
                        let Some(tpl) = m.templates.get(&card.template).cloned() else {
                            return view! {
                                <div class="alert-error text-xs">
                                    {format!("Template '{}' not found in pack.toml", card.template)}
                                </div>
                            }
                            .into_any();
                        };
                        let channels = m.effective_channels();
                        let ch = card.channel.as_ref().and_then(|ck| channels.get(ck)).cloned();
                        let mut vars = BTreeMap::new();
                        vars.insert("current_time".to_string(), "14:35".to_string());
                        for (vk, vspec) in &card.vars {
                            if let Some(first) = vspec.pick.as_ref().and_then(|v| v.first()) {
                                vars.insert(vk.clone(), first.clone());
                            }
                        }

                        view! {
                            <div class="mx-auto max-w-[260px]">
                                <PackFontsStyle pack_id=pid_preview.clone() fonts=m.fonts.clone() />
                                <CardView
                                    pack_id=pid_preview.clone()
                                    card=card
                                    template=tpl
                                    fonts=m.fonts
                                    channel=ch
                                    resolved_vars=vars
                                    show_back=Some(show_back.into())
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

#[component]
fn SingleVerifyEditor(
    verify: VerifySpec,
    update_selected: Callback<Box<dyn FnOnce(&mut VerifySpec)>>,
) -> impl IntoView {
    let checks = verify.checks.clone();
    let choice = verify.choice.clone();

    view! {
        <div class="space-y-4">
            <div class="grid grid-cols-1 gap-3 sm:grid-cols-3">
                <label class="field-label">
                    "Capture"
                    <select
                        class="input py-1.5 text-xs"
                        prop:value=capture_to_str(verify.capture)
                        on:change=move |ev| {
                            let c = capture_from_str(&event_target_value(&ev));
                            update_selected.run(Box::new(move |v| v.capture = c));
                        }
                    >
                        <option value="photo">"Live Photo"</option>
                        <option value="video">"Live Video"</option>
                        <option value="audio">"Live Audio"</option>
                        <option value="gps">"Browser GPS"</option>
                        <option value="text">"Text"</option>
                        <option value="none">"None (Honor/GM)"</option>
                    </select>
                </label>

                <label class="field-label">
                    "Reviewer"
                    <select
                        class="input py-1.5 text-xs"
                        prop:value=reviewer_to_str(verify.reviewer)
                        on:change=move |ev| {
                            let r = reviewer_from_str(&event_target_value(&ev));
                            update_selected.run(Box::new(move |v| {
                                v.reviewer = r;
                                if r == ReviewerMode::AutoGps && v.gps_rule.is_none() {
                                    v.require_gps = true;
                                    v.gps_rule = Some(GpsRuleSpec::Relative {
                                        kind: "near_box".to_string(),
                                        radius_m: 100.0,
                                    });
                                }
                            }));
                        }
                    >
                        <option value="ai_with_gm_fallback">"AI Decision + GM Fallback"</option>
                        <option value="gm_only">"GM Only (Skip AI)"</option>
                        <option value="auto_gps">"Auto GPS"</option>
                        <option value="honor">"Honor (Auto-Approve)"</option>
                    </select>
                </label>

                <label class="field-label">
                    "Share Evidence With"
                    <select
                        class="input py-1.5 text-xs"
                        prop:value=match verify.share_evidence_with {
                            EvidenceShareMode::None => "none",
                            EvidenceShareMode::Caster => "caster",
                            EvidenceShareMode::AllHunters => "all_hunters",
                        }
                        on:change=move |ev| {
                            let s = match event_target_value(&ev).as_str() {
                                "caster" => EvidenceShareMode::Caster,
                                "all_hunters" => EvidenceShareMode::AllHunters,
                                _ => EvidenceShareMode::None,
                            };
                            update_selected.run(Box::new(move |v| v.share_evidence_with = s));
                        }
                    >
                        <option value="none">"Team & GM only"</option>
                        <option value="caster">"Forward to Caster (Scrying)"</option>
                        <option value="all_hunters">"All Hunters"</option>
                    </select>
                </label>
            </div>

            <div class="flex flex-wrap gap-4 text-xs text-slate-300">
                <label class="inline-flex items-center gap-1.5 cursor-pointer">
                    <input
                        type="checkbox"
                        prop:checked=verify.anti_spoof
                        on:change=move |ev| {
                            let b = event_target_checked(&ev);
                            update_selected.run(Box::new(move |v| v.anti_spoof = b));
                        }
                    />
                    "Anti-Spoof Check"
                </label>
                <label class="inline-flex items-center gap-1.5 cursor-pointer">
                    <input
                        type="checkbox"
                        prop:checked=verify.allow_appeal
                        on:change=move |ev| {
                            let b = event_target_checked(&ev);
                            update_selected.run(Box::new(move |v| v.allow_appeal = b));
                        }
                    />
                    "Allow Appeal to GM"
                </label>
                <label class="inline-flex items-center gap-1.5 cursor-pointer">
                    <input
                        type="checkbox"
                        prop:checked=verify.require_gps
                        on:change=move |ev| {
                            let b = event_target_checked(&ev);
                            update_selected.run(Box::new(move |v| v.require_gps = b));
                        }
                    />
                    "Attach Live GPS"
                </label>
            </div>

            // Media duration / audio controls when Capture is Video or Audio (B7)
            {matches!(verify.capture, CaptureMode::Video | CaptureMode::Audio).then(|| {
                let audio_on = verify.audio.unwrap_or(false);
                let min_s = verify.min_secs.map(|v| v.to_string()).unwrap_or_default();
                let max_s = verify.max_secs.map(|v| v.to_string()).unwrap_or_default();
                view! {
                    <div class="grid grid-cols-1 gap-3 sm:grid-cols-3 items-center card-subtle p-3">
                        <label class="inline-flex items-center gap-1.5 text-xs text-slate-300 cursor-pointer">
                            <input
                                type="checkbox"
                                prop:checked=audio_on
                                on:change=move |ev| {
                                    let b = event_target_checked(&ev);
                                    update_selected.run(Box::new(move |v| v.audio = Some(b)));
                                }
                            />
                            "Require Audio Track"
                        </label>
                        <label class="field-label">
                            "Min Duration (sec)"
                            <input
                                type="number"
                                min="1"
                                placeholder="e.g. 3"
                                class="input py-1 text-xs font-mono"
                                prop:value=min_s
                                on:input=move |ev| {
                                    let opt = event_target_value(&ev).trim().parse::<u16>().ok();
                                    update_selected.run(Box::new(move |v| v.min_secs = opt));
                                }
                            />
                        </label>
                        <label class="field-label">
                            "Max Duration (sec)"
                            <input
                                type="number"
                                min="1"
                                placeholder="e.g. 15"
                                class="input py-1 text-xs font-mono"
                                prop:value=max_s
                                on:input=move |ev| {
                                    let opt = event_target_value(&ev).trim().parse::<u16>().ok();
                                    update_selected.run(Box::new(move |v| v.max_secs = opt));
                                }
                            />
                        </label>
                    </div>
                }
            })}

            // Auto GPS / Geofence Rule Editor (B7)
            {(verify.reviewer == ReviewerMode::AutoGps || verify.gps_rule.is_some()).then(|| {
                let rule = verify.gps_rule.clone().unwrap_or(GpsRuleSpec::Relative {
                    kind: "near_box".to_string(),
                    radius_m: 100.0,
                });
                let is_point = matches!(rule, GpsRuleSpec::Point { .. });
                view! {
                    <div class="card-subtle p-3 space-y-2.5">
                        <div class="flex flex-wrap items-center justify-between gap-2">
                            <p class="field-label">"GPS Geofence Rule ([verify.gps_rule])"</p>
                            <div class="flex items-center gap-1.5">
                                <button
                                    type="button"
                                    class=if is_point { "badge-cyan cursor-pointer" } else { "badge-muted cursor-pointer" }
                                    on:click=move |_| {
                                        update_selected.run(Box::new(|v| {
                                            v.gps_rule = Some(GpsRuleSpec::Point {
                                                lat: -33.8688,
                                                lon: 151.2093,
                                                radius_m: 50.0,
                                            });
                                        }));
                                    }
                                >
                                    "Fixed Point"
                                </button>
                                <button
                                    type="button"
                                    class=if !is_point { "badge-cyan cursor-pointer" } else { "badge-muted cursor-pointer" }
                                    on:click=move |_| {
                                        update_selected.run(Box::new(|v| {
                                            v.gps_rule = Some(GpsRuleSpec::Relative {
                                                kind: "near_box".to_string(),
                                                radius_m: 100.0,
                                            });
                                        }));
                                    }
                                >
                                    "Relative to Box"
                                </button>
                            </div>
                        </div>
                        {match rule {
                            GpsRuleSpec::Point { lat, lon, radius_m } => view! {
                                <div class="grid grid-cols-1 gap-2 sm:grid-cols-3">
                                    <label class="field-label">
                                        "Latitude"
                                        <input
                                            type="number"
                                            step="0.0001"
                                            class="input py-1 text-xs font-mono"
                                            prop:value=lat.to_string()
                                            on:input=move |ev| {
                                                if let Ok(val) = event_target_value(&ev).trim().parse::<f64>() {
                                                    update_selected.run(Box::new(move |v| {
                                                        if let Some(GpsRuleSpec::Point { lat, .. }) = v.gps_rule.as_mut() {
                                                            *lat = val;
                                                        }
                                                    }));
                                                }
                                            }
                                        />
                                    </label>
                                    <label class="field-label">
                                        "Longitude"
                                        <input
                                            type="number"
                                            step="0.0001"
                                            class="input py-1 text-xs font-mono"
                                            prop:value=lon.to_string()
                                            on:input=move |ev| {
                                                if let Ok(val) = event_target_value(&ev).trim().parse::<f64>() {
                                                    update_selected.run(Box::new(move |v| {
                                                        if let Some(GpsRuleSpec::Point { lon, .. }) = v.gps_rule.as_mut() {
                                                            *lon = val;
                                                        }
                                                    }));
                                                }
                                            }
                                        />
                                    </label>
                                    <label class="field-label">
                                        "Radius (m)"
                                        <input
                                            type="number"
                                            min="1"
                                            step="5"
                                            class="input py-1 text-xs font-mono"
                                            prop:value=radius_m.to_string()
                                            on:input=move |ev| {
                                                if let Ok(val) = event_target_value(&ev).trim().parse::<f64>() {
                                                    update_selected.run(Box::new(move |v| {
                                                        if let Some(GpsRuleSpec::Point { radius_m, .. }) = v.gps_rule.as_mut() {
                                                            *radius_m = val;
                                                        }
                                                    }));
                                                }
                                            }
                                        />
                                    </label>
                                </div>
                            }
                            .into_any(),
                            GpsRuleSpec::Relative { kind, radius_m } => view! {
                                <div class="grid grid-cols-1 gap-2 sm:grid-cols-2">
                                    <label class="field-label">
                                        "Relative Rule Kind"
                                        <input
                                            type="text"
                                            placeholder="near_box"
                                            class="input py-1 text-xs font-mono"
                                            prop:value=kind
                                            on:input=move |ev| {
                                                let val = event_target_value(&ev);
                                                update_selected.run(Box::new(move |v| {
                                                    if let Some(GpsRuleSpec::Relative { kind, .. }) = v.gps_rule.as_mut() {
                                                        *kind = val;
                                                    }
                                                }));
                                            }
                                        />
                                    </label>
                                    <label class="field-label">
                                        "Radius (m)"
                                        <input
                                            type="number"
                                            min="1"
                                            step="5"
                                            class="input py-1 text-xs font-mono"
                                            prop:value=radius_m.to_string()
                                            on:input=move |ev| {
                                                if let Ok(val) = event_target_value(&ev).trim().parse::<f64>() {
                                                    update_selected.run(Box::new(move |v| {
                                                        if let Some(GpsRuleSpec::Relative { radius_m, .. }) = v.gps_rule.as_mut() {
                                                            *radius_m = val;
                                                        }
                                                    }));
                                                }
                                            }
                                        />
                                    </label>
                                </div>
                            }
                            .into_any(),
                        }}
                    </div>
                }
            })}

            <label class="field-label">
                "AI Rubric / Context Preamble"
                <textarea
                    placeholder="Standalone rubric, or shared context for the discrete checks below..."
                    class="textarea min-h-16 text-xs"
                    prop:value=verify.ai_rubric.unwrap_or_default()
                    on:input=move |ev| {
                        let s = event_target_value(&ev);
                        let opt = (!s.trim().is_empty()).then_some(s);
                        update_selected.run(Box::new(move |v| v.ai_rubric = opt));
                    }
                ></textarea>
            </label>

            <label class="field-label">
                "Private GM Notes (hidden from players)"
                <input
                    type="text"
                    placeholder="Guidance for Gamemasters reviewing escalations or gm_only submissions"
                    class="input py-1.5 text-xs"
                    prop:value=verify.gm_notes.unwrap_or_default()
                    on:input=move |ev| {
                        let s = event_target_value(&ev);
                        let opt = (!s.trim().is_empty()).then_some(s);
                        update_selected.run(Box::new(move |v| v.gm_notes = opt));
                    }
                />
            </label>

            // Atomic Yes/No AI Checks ([[cards.verify.checks]])
            <div class="divider pt-3 space-y-2.5">
                <div class="flex items-center justify-between gap-2">
                    <p class="field-label">"Discrete AI Questions ([[verify.checks]])"</p>
                    <button
                        type="button"
                        class="btn-ghost py-1 text-xs"
                        on:click=move |_| {
                            update_selected.run(Box::new(|v| {
                                let new_id = next_unique_id(
                                    "check",
                                    v.checks.iter().map(|c| c.id.as_str()),
                                );
                                v.checks.push(VerifyCheckSpec {
                                    id: new_id,
                                    question: "Is the requirement clearly visible in the photo?".to_string(),
                                    required: true,
                                    approve_threshold: None,
                                    reject_threshold: None,
                                });
                            }));
                        }
                    >
                        "+ Add Question"
                    </button>
                </div>

                {checks
                    .into_iter()
                    .enumerate()
                    .map(|(qi, chk)| {
                        view! {
                            <div class="card-subtle p-3 space-y-2">
                                <div class="flex items-center justify-between gap-2">
                                    <input
                                        type="text"
                                        class="input mt-0 w-40 py-1 text-xs font-mono"
                                        prop:value=chk.id
                                        on:input=move |ev| {
                                            let val = event_target_value(&ev);
                                            update_selected.run(Box::new(move |v| {
                                                if let Some(c) = v.checks.get_mut(qi) {
                                                    c.id = val;
                                                }
                                            }));
                                        }
                                    />
                                    <div class="flex items-center gap-3 text-xs">
                                        <label class="inline-flex items-center gap-1 text-slate-300 cursor-pointer">
                                            <input
                                                type="checkbox"
                                                prop:checked=chk.required
                                                on:change=move |ev| {
                                                    let b = event_target_checked(&ev);
                                                    update_selected.run(Box::new(move |v| {
                                                        if let Some(c) = v.checks.get_mut(qi) {
                                                            c.required = b;
                                                        }
                                                    }));
                                                }
                                            />
                                            "Required"
                                        </label>
                                        <button
                                            type="button"
                                            class="btn-danger-ghost py-0.5 text-xs"
                                            on:click=move |_| {
                                                update_selected.run(Box::new(move |v| {
                                                    if qi < v.checks.len() {
                                                        v.checks.remove(qi);
                                                    }
                                                }));
                                            }
                                        >
                                            "Remove"
                                        </button>
                                    </div>
                                </div>
                                <input
                                    type="text"
                                    class="input mt-0 py-1.5 text-xs"
                                    prop:value=chk.question
                                    on:input=move |ev| {
                                        let val = event_target_value(&ev);
                                        update_selected.run(Box::new(move |v| {
                                            if let Some(c) = v.checks.get_mut(qi) {
                                                c.question = val;
                                            }
                                        }));
                                    }
                                />
                            </div>
                        }
                    })
                    .collect_view()}
            </div>

            // Decision Choice Classifier ([cards.verify.choice])
            <div class="divider pt-3 space-y-2.5">
                <div class="flex items-center justify-between gap-2">
                    <p class="field-label">"Decision Choice Prompt ([verify.choice])"</p>
                    {if choice.is_some() {
                        view! {
                            <div class="flex items-center gap-1.5">
                                <button
                                    type="button"
                                    class="btn-ghost py-1 text-xs"
                                    on:click=move |_| {
                                        update_selected.run(Box::new(|v| {
                                            if let Some(ch) = v.choice.as_mut() {
                                                let new_id = next_unique_id(
                                                    "opt",
                                                    ch.options.iter().map(|o| o.id.as_str()),
                                                );
                                                let num = ch.options.len() + 1;
                                                ch.options.push(VerifyChoiceOption {
                                                    id: new_id,
                                                    label: format!("Option {num}"),
                                                    criteria: "Describe when to select this branch.".to_string(),
                                                    reject: false,
                                                    on_choose: Vec::new(),
                                                });
                                            }
                                        }));
                                    }
                                >
                                    "+ Option"
                                </button>
                                <button
                                    type="button"
                                    class="btn-danger-ghost py-1 text-xs"
                                    on:click=move |_| {
                                        update_selected.run(Box::new(|v| v.choice = None));
                                    }
                                >
                                    "Disable Choice"
                                </button>
                            </div>
                        }
                        .into_any()
                    } else {
                        view! {
                            <button
                                type="button"
                                class="btn-ghost py-1 text-xs"
                                on:click=move |_| {
                                    update_selected.run(Box::new(|v| {
                                        v.choice = Some(VerifyChoiceSpec {
                                            prompt: "Which reward tier best matches the submission?".to_string(),
                                            confidence_threshold: Some(0.80),
                                            options: vec![
                                                VerifyChoiceOption {
                                                    id: "gold".to_string(),
                                                    label: "Gold ($90)".to_string(),
                                                    criteria: "Exceeds all challenge criteria.".to_string(),
                                                    reject: false,
                                                    on_choose: vec![CardActionSpec::AddCash {
                                                        target: None,
                                                        delta: 90,
                                                        reason: Some("Gold tier reward".to_string()),
                                                    }],
                                                },
                                                VerifyChoiceOption {
                                                    id: "reject".to_string(),
                                                    label: "Reject".to_string(),
                                                    criteria: "Does not meet challenge criteria.".to_string(),
                                                    reject: true,
                                                    on_choose: Vec::new(),
                                                },
                                            ],
                                        });
                                    }));
                                }
                            >
                                "+ Enable Choice Rewards"
                            </button>
                        }
                        .into_any()
                    }}
                </div>

                {choice.map(|ch| {
                    view! {
                        <div class="space-y-2.5">
                            <input
                                type="text"
                                placeholder="Classification prompt..."
                                class="input mt-0 py-1.5 text-xs"
                                prop:value=ch.prompt
                                on:input=move |ev| {
                                    let val = event_target_value(&ev);
                                    update_selected.run(Box::new(move |v| {
                                        if let Some(c) = v.choice.as_mut() {
                                            c.prompt = val;
                                        }
                                    }));
                                }
                            />

                            {ch.options
                                .into_iter()
                                .enumerate()
                                .map(|(oi, opt)| {
                                    view! {
                                        <div class="card-subtle p-3 space-y-2">
                                            <div class="grid grid-cols-1 gap-2 sm:grid-cols-12 items-center">
                                                <input
                                                    type="text"
                                                    placeholder="id"
                                                    class="input mt-0 py-1 text-xs font-mono sm:col-span-3"
                                                    prop:value=opt.id
                                                    on:input=move |ev| {
                                                        let val = event_target_value(&ev);
                                                        update_selected.run(Box::new(move |v| {
                                                            if let Some(o) = v.choice.as_mut().and_then(|c| c.options.get_mut(oi)) {
                                                                o.id = val;
                                                            }
                                                        }));
                                                    }
                                                />
                                                <input
                                                    type="text"
                                                    placeholder="Label (e.g. Gold $90)"
                                                    class="input mt-0 py-1 text-xs sm:col-span-5"
                                                    prop:value=opt.label
                                                    on:input=move |ev| {
                                                        let val = event_target_value(&ev);
                                                        update_selected.run(Box::new(move |v| {
                                                            if let Some(o) = v.choice.as_mut().and_then(|c| c.options.get_mut(oi)) {
                                                                o.label = val;
                                                            }
                                                        }));
                                                    }
                                                />
                                                <label class="inline-flex items-center gap-1 text-xs text-rose-300 cursor-pointer sm:col-span-2">
                                                    <input
                                                        type="checkbox"
                                                        prop:checked=opt.reject
                                                        on:change=move |ev| {
                                                            let b = event_target_checked(&ev);
                                                            update_selected.run(Box::new(move |v| {
                                                                if let Some(o) = v.choice.as_mut().and_then(|c| c.options.get_mut(oi)) {
                                                                    o.reject = b;
                                                                }
                                                            }));
                                                        }
                                                    />
                                                    "Reject"
                                                </label>
                                                <button
                                                    type="button"
                                                    class="btn-danger-ghost py-0.5 text-xs sm:col-span-2"
                                                    on:click=move |_| {
                                                        update_selected.run(Box::new(move |v| {
                                                            if let Some(c) = v.choice.as_mut() {
                                                                if oi < c.options.len() {
                                                                    c.options.remove(oi);
                                                                }
                                                            }
                                                        }));
                                                    }
                                                >
                                                    "Del"
                                                </button>
                                            </div>
                                            <input
                                                type="text"
                                                placeholder="Criteria for the Decision Model..."
                                                class="input mt-0 py-1.5 text-xs"
                                                prop:value=opt.criteria
                                                on:input=move |ev| {
                                                    let val = event_target_value(&ev);
                                                    update_selected.run(Box::new(move |v| {
                                                        if let Some(o) = v.choice.as_mut().and_then(|c| c.options.get_mut(oi)) {
                                                            o.criteria = val;
                                                        }
                                                    }));
                                                }
                                            />
                                            {(!opt.reject).then(|| {
                                                let cur_cash: i64 = opt.on_choose.iter().find_map(|a| match a {
                                                    CardActionSpec::AddCash { delta, .. } => Some(*delta),
                                                    _ => None,
                                                }).unwrap_or(0);
                                                let cur_time: i64 = opt.on_choose.iter().find_map(|a| match a {
                                                    CardActionSpec::AddTimeSecs { delta, .. } => Some(*delta),
                                                    _ => None,
                                                }).unwrap_or(0);
                                                view! {
                                                    <div class="grid grid-cols-2 gap-2 pt-1">
                                                        <label class="field-label">
                                                            "Branch Cash ($)"
                                                            <input
                                                                type="number"
                                                                class="input py-1 text-xs font-mono"
                                                                prop:value=cur_cash.to_string()
                                                                on:input=move |ev| {
                                                                    let raw = event_target_value(&ev);
                                                                    let parsed = if raw.trim().is_empty() {
                                                                        Some(0)
                                                                    } else {
                                                                        raw.trim().parse::<i64>().ok()
                                                                    };
                                                                    if let Some(val) = parsed {
                                                                        update_selected.run(Box::new(move |v| {
                                                                            if let Some(o) = v.choice.as_mut().and_then(|c| c.options.get_mut(oi)) {
                                                                                o.on_choose.retain(|a| !matches!(a, CardActionSpec::AddCash { .. }));
                                                                                if val != 0 {
                                                                                    o.on_choose.push(CardActionSpec::AddCash {
                                                                                        target: None,
                                                                                        delta: val,
                                                                                        reason: Some(format!("{} reward", o.label)),
                                                                                    });
                                                                                }
                                                                            }
                                                                        }));
                                                                    }
                                                                }
                                                            />
                                                        </label>
                                                        <label class="field-label">
                                                            "Branch Time (sec)"
                                                            <input
                                                                type="number"
                                                                class="input py-1 text-xs font-mono"
                                                                prop:value=cur_time.to_string()
                                                                on:input=move |ev| {
                                                                    let raw = event_target_value(&ev);
                                                                    let parsed = if raw.trim().is_empty() {
                                                                        Some(0)
                                                                    } else {
                                                                        raw.trim().parse::<i64>().ok()
                                                                    };
                                                                    if let Some(val) = parsed {
                                                                        update_selected.run(Box::new(move |v| {
                                                                            if let Some(o) = v.choice.as_mut().and_then(|c| c.options.get_mut(oi)) {
                                                                                o.on_choose.retain(|a| !matches!(a, CardActionSpec::AddTimeSecs { .. }));
                                                                                if val != 0 {
                                                                                    o.on_choose.push(CardActionSpec::AddTimeSecs {
                                                                                        target: None,
                                                                                        delta: val,
                                                                                        reason: Some(format!("{} reward", o.label)),
                                                                                    });
                                                                                }
                                                                            }
                                                                        }));
                                                                    }
                                                                }
                                                            />
                                                        </label>
                                                    </div>
                                                }
                                            })}
                                        </div>
                                    }
                                })
                                .collect_view()}
                        </div>
                    }
                })}
            </div>
        </div>
    }
}
