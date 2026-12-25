use std::collections::BTreeMap;

use super::controls::{sample_vars, EditorToolbar, FlipButton};
use super::registry_editor::{blank_items, ListBinding, RegistryList};
use leptos::prelude::*;

use crate::{
    api::StudioSavePackCards,
    card_view::{CardView, PackFontsStyle},
    decision::{DEFAULT_CHOICE_MIN_CONFIDENCE, DEFAULT_FAIL_CONFIDENCE, DEFAULT_PASS_CONFIDENCE},
    registry,
    schema::{
        ActionHook, CaptureMode, CardActionSpec, CardDef, CardEconomy, CardEffectSpec, CardKind,
        CardUsageSpec, CardVarSpec, CheckpointDef, CheckpointMode, EvidenceShareMode,
        GpsRuleSpec, LoadedPack, PlayInputSpec, PlayInputType, Recipient, RelativeGpsKind,
        ReviewerMode, TargetKind, TargetingSpec, UsedBy, VerifyCheckSpec, VerifyChoiceOption,
        VerifyChoiceSpec, VerifySpec,
    },
};

/// Deadline given to a curse or power-up when a change first makes it ask its target
/// for proof, so the form never shows the required field empty.
const DEFAULT_DEADLINE_SECS: u32 = 180;

/// Call after changing `c`; `asked_before` is `c.asks_target_for_proof()` from before.
fn default_deadline(c: &mut CardDef, asked_before: bool) {
    if !asked_before && c.asks_target_for_proof() && c.deadline_secs().is_none() {
        c.targeting
            .get_or_insert_with(TargetingSpec::default)
            .deadline_secs = Some(DEFAULT_DEADLINE_SECS);
    }
}

fn recipient_label(r: Recipient) -> &'static str {
    match r {
        Recipient::SelfTeam => "your team",
        Recipient::Target => "the target team",
        Recipient::Hunted => "whoever holds The Box",
        Recipient::AllHunters => "every Hunter team",
    }
}

/// Generate the lowest unused `<prefix>-<n>` ID that doesn't collide with `existing`.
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
        checks: vec![new_check("check-1".to_string())],
        ..VerifySpec::default()
    }
}

fn new_check(id: String) -> VerifyCheckSpec {
    VerifyCheckSpec {
        id,
        question: "Is the requirement clearly visible in the photo?".to_string(),
        yes_means: None,
        no_means: None,
        required: true,
        pass_confidence: None,
        fail_confidence: None,
    }
}

/// Confidence limits are edited as whole percentages.
fn to_percent(v: f32) -> String {
    format!("{:.0}", v * 100.0)
}

fn from_percent(raw: &str) -> Option<f32> {
    raw.trim().parse::<f32>().ok().map(|p| p / 100.0)
}

/// Optional confidence limit in percent; left blank it inherits `inherited`.
#[component]
fn ConfidenceInput(
    label: &'static str,
    value: Option<f32>,
    inherited: f32,
    #[prop(default = 51)] min: u8,
    on_change: Callback<Option<f32>>,
) -> impl IntoView {
    view! {
        <label class="field-label">
            {label}
            <input form="studio-save"
                type="number"
                min=min max="100" step="1"
                inputmode="numeric"
                class="input font-mono"
                placeholder=format!("{}%", to_percent(inherited))
                prop:value=value.map(to_percent).unwrap_or_default()
                on:input=move |ev| on_change.run(from_percent(&event_target_value(&ev)))
            />
        </label>
    }
}

/// Optional single-line text field that stores `None` when left blank.
/// The card with every free-text field blanked: what the form's layout depends on.
///
/// The form re-renders only when this changes, so typing into a text box never
/// rebuilds the form. A rebuild rewrites each input's `value`, which moves the
/// caret to the end (in dev builds Leptos also resets it to `undefined` first).
/// `Some` vs `None` is kept so sections that appear once text exists still update.
fn form_shape(card: &CardDef) -> CardDef {
    fn blank_opt(s: &mut Option<String>) {
        if let Some(s) = s {
            s.clear();
        }
    }
    fn blank_verify(v: &mut VerifySpec) {
        blank_opt(&mut v.context);
        blank_opt(&mut v.label_prompt);
        blank_opt(&mut v.gm_notes);
        for chk in &mut v.checks {
            chk.id.clear();
            chk.question.clear();
            blank_opt(&mut chk.yes_means);
            blank_opt(&mut chk.no_means);
        }
        if let Some(ch) = &mut v.choice {
            ch.prompt.clear();
            for opt in &mut ch.options {
                opt.id.clear();
                opt.label.clear();
                opt.criteria.clear();
            }
        }
    }

    let mut c = card.clone();
    c.id.clear();
    c.category.clear();
    c.title.clear();
    c.body.clear();
    blank_opt(&mut c.badge);
    blank_opt(&mut c.play_verb);
    c.tags.clear();
    // Keep only the Default / Hidden / Timed bucket so typing seconds never
    // rebuilds the form and moves the caret.
    c.map_indicator_secs = c.map_indicator_secs.map(|s| if s == 0 { 0 } else { 1 });
    if let Some(v) = &mut c.verify {
        blank_verify(v);
    }
    for cp in &mut c.checkpoints {
        cp.id.clear();
        cp.label.clear();
        blank_verify(&mut cp.verify);
    }
    // Dragging the rarity slider must not rebuild the form: a rebuild rewrites the
    // slider's value and the browser drops the drag.
    if let Some(r) = &mut c.rarity {
        *r = 0;
    }
    // These lists redraw themselves (see `registry_editor`); only their types matter here.
    blank_items(registry::EFFECTS, &mut c.effects);
    blank_items(registry::PLAY_INPUTS, &mut c.play_inputs);
    for list in [
        &mut c.on_play,
        &mut c.on_complete,
        &mut c.on_violation,
        &mut c.on_expire,
    ] {
        blank_items(registry::ACTIONS, list);
    }
    c
}

fn optional_text(raw: String) -> Option<String> {
    (!raw.trim().is_empty()).then_some(raw)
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
        title: "New challenge".to_string(),
        body: "Describe what the team must do to complete this card.".to_string(),
        badge: None,
        hide_regions: Vec::new(),
        rarity: None,
        can_backfire: true,
        copies: 1,
        standing: false,
        play_verb: None,
        map_indicator_secs: None,
        used_by: None,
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

/// Change a card's type and fill in, or clear, the fields that only that type uses.
fn set_card_kind(c: &mut CardDef, kind: CardKind) {
    if c.kind == kind {
        return;
    }
    c.kind = kind;
    match kind {
        CardKind::Challenge => {
            c.rarity = None;
            c.can_backfire = true;
            c.used_by = None;
            c.channel = None;
            c.targeting = None;
            c.standing = false;
            c.play_verb = None;
            c.map_indicator_secs = None;
        }
        CardKind::Curse => {
            c.rarity.get_or_insert(25);
            c.used_by = None;
            let t = c.targeting.get_or_insert_with(TargetingSpec::default);
            if matches!(t.target, TargetKind::None | TargetKind::AllHunters) {
                t.target = TargetKind::Hunted;
            }
        }
        CardKind::Powerup => {
            c.rarity = None;
            c.can_backfire = true;
            c.copies = 1;
            c.channel = None;
            c.standing = false;
            c.used_by.get_or_insert(UsedBy::Hunter);
        }
    }
}

/// Make a curse a standing card, or put it back in the deck. A standing card
/// drops the Curse Shop fields it doesn't use, and is aimed at the Hunted
/// with a proof to play it by. Checkpoints stay until the author picks a
/// single step, so nothing is lost. Back in the deck, the proof is the
/// target's to send, against a deadline.
fn set_standing(c: &mut CardDef, standing: bool) {
    c.standing = standing;
    if standing {
        c.rarity = None;
        c.copies = 1;
        c.can_backfire = true;
        c.economy = None;
        if c.checkpoints.is_empty() {
            c.verify.get_or_insert_with(default_verify);
        }
        let t = c.targeting.get_or_insert_with(TargetingSpec::default);
        t.target = TargetKind::Hunted;
        t.deadline_secs = None;
    } else {
        c.rarity.get_or_insert(25);
        if let Some(v) = &mut c.verify {
            v.lands_within_secs = None;
        }
        // Becoming standing cleared the deadline, so put one back if needed.
        default_deadline(c, false);
    }
}

fn target_to_str(t: TargetKind) -> &'static str {
    match t {
        TargetKind::None => "none",
        TargetKind::Hunted => "hunted",
        TargetKind::Hunter => "hunter",
        TargetKind::AnyTeam => "any_team",
        TargetKind::AllHunters => "all_hunters",
    }
}

fn target_from_str(s: &str) -> TargetKind {
    match s {
        "hunted" => TargetKind::Hunted,
        "hunter" => TargetKind::Hunter,
        "any_team" => TargetKind::AnyTeam,
        "all_hunters" => TargetKind::AllHunters,
        _ => TargetKind::None,
    }
}

/// Set who a card is played on. "Nobody" drops `[cards.targeting]` unless a deadline
/// is still set, so the validator can point at the leftover deadline.
fn set_target(c: &mut CardDef, target: TargetKind) {
    if target == TargetKind::None && c.deadline_secs().is_none() {
        c.targeting = None;
    } else {
        c.targeting.get_or_insert_with(TargetingSpec::default).target = target;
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

    // Preserve previously selected card across saves/reloads.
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
    let search_q = RwSignal::new(String::new());
    let show_back = RwSignal::new(false);
    let json_draft = RwSignal::new(None::<String>);
    let adv_json_err = RwSignal::new(Option::<String>::None);
    let editing_json = Signal::derive(move || json_draft.with(Option::is_some));
    let show_advanced = RwSignal::new(false);
    // The form re-renders on layout changes only (see `form_shape`); bump this to
    // force a re-render when text changes from outside the inputs, e.g. JSON apply.
    let form_refresh = RwSignal::new(0u32);
    let selected_shape = Memo::new(move |_| {
        let idx = selected_idx.get()?;
        cards_sig.with(|list| list.get(idx).map(form_shape))
    });

    let save_cards = ServerAction::<StudioSavePackCards>::new();
    let save_pending = save_cards.pending();

    // Sync parent `selected_card_id` + raw `tags_draft` whenever the active card selection changes.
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
        dirty.set(
            editing_json.get()
                || cards_sig.with(|cards| initial_cards.with_value(|saved| cards != saved)),
        );
    });

    Effect::new(move |_| {
        if let Some(Ok(updated)) = save_cards.value().get() {
            initial_cards.set_value(updated.cards.clone());
            pack_rev.set(updated.revision.clone());
            cards_sig.set(updated.cards.clone());
            dirty.set(false);
            on_saved.run(updated);
        }
    });

    let update_selected = move |f: Box<dyn FnOnce(&mut CardDef)>| {
        let Some(idx) = selected_idx.get_untracked() else {
            return;
        };
        cards_sig.update(|list| {
            if let Some(c) = list.get_mut(idx) {
                f(c);
                selected_card_id.set(Some(c.id.clone()));
            }
        });
    };

    let pid_save = pack_id.clone();
    let pid_preview = pack_id;

    let save = Callback::new(move |()| {
        save_cards.dispatch(StudioSavePackCards {
            pack_id: pid_save.clone(),
            cards: cards_sig.get_untracked(),
            expected_rev: Some(pack_rev.get_untracked()),
        });
    });

    view! {
        <fieldset disabled=save_pending class="min-w-0 space-y-5">
            <EditorToolbar label="Save cards" dirty=dirty pending=save_pending result=save_cards.value()
                blocked=editing_json save=save preview=true />
            <Show when=move || editing_json.get()>
                <p class="alert-warning">"Apply or revert the JSON draft before editing or saving cards."</p>
            </Show>
            <fieldset disabled=editing_json class="flex flex-wrap items-center gap-2">
                <button
                    type="button"
                    class="btn-secondary py-1.5 text-xs"
                    on:click=move |_| {
                        let default_tpl = manifest
                            .with_value(|m| m.templates.keys().next().cloned())
                            .unwrap_or_else(|| "challenge_default".to_string());
                        let mut next_idx = 0;
                        cards_sig.update(|list| {
                            let new_id = next_unique_id("new-card", list.iter().map(|c| c.id.as_str()));
                            next_idx = list.len();
                            list.push(new_blank_card(new_id, default_tpl));
                        });
                        selected_idx.set(Some(next_idx));
                    }
                >
                    "+ New card"
                </button>
                <button
                    type="button"
                    disabled=move || selected_idx.get().is_none()
                    class="btn-ghost"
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
                    "Duplicate"
                </button>
                <button
                    type="button"
                    disabled=move || selected_idx.get().is_none()
                    class="btn-danger-ghost"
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
                    "Remove card"
                </button>
            </fieldset>

            <div class="grid grid-cols-1 gap-6 lg:grid-cols-12 items-start">
                // Left: Card list sidebar
                <label class="field-label lg:hidden">
                    "Selected card"
                    <select class="input" disabled=editing_json
                        on:change=move |ev| selected_idx.set(event_target_value(&ev).parse().ok())>
                        {move || cards_sig.with(|cards| cards.iter().enumerate().map(|(i,c)| {
                            let title = if c.title.is_empty() { &c.id } else { &c.title };
                            view! { <option value=i.to_string() selected=move || selected_idx.get() == Some(i)>{title.clone()}</option> }
                        }).collect_view())}
                    </select>
                </label>
                <aside class="card hidden space-y-3 lg:block lg:col-span-3 lg:sticky lg:top-24">
                    <label class="field-label">
                        "Search cards"
                        <input
                            type="text"
                            placeholder="Title, ID or category"
                            class="input"
                            prop:value=move || search_q.get()
                            on:input=move |ev| search_q.set(event_target_value(&ev))
                        />
                    </label>
                    <div class="scroll-list max-h-[60vh]">
                        {move || {
                            let q = search_q.get().trim().to_ascii_lowercase();
                            let list = cards_sig.get();
                            if list.is_empty() {
                                return view! { <p class="empty-state text-xs">"No cards yet."</p> }.into_any();
                            }
                            let filtered = list.into_iter()
                                .enumerate()
                                .filter(|(_, c)| {
                                    q.is_empty()
                                        || c.title.to_ascii_lowercase().contains(&q)
                                        || c.id.to_ascii_lowercase().contains(&q)
                                        || c.category.to_ascii_lowercase().contains(&q)
                                })
                                .collect::<Vec<_>>();
                            if filtered.is_empty() {
                                return view! { <p class="empty-state">"No matching cards."</p> }.into_any();
                            }
                            filtered
                                .into_iter()
                                .map(|(idx, c)| {
                                    let kind_badge = match c.kind {
                                        CardKind::Challenge => ("Challenge", "badge-cyan"),
                                        CardKind::Curse => ("Curse", "badge-rose"),
                                        CardKind::Powerup => ("Power-up", "badge-amber"),
                                    };
                                    view! {
                                        <button type="button" disabled=editing_json
                                            aria-pressed=move || (selected_idx.get() == Some(idx)).to_string()
                                            class=move || {
                                                if selected_idx.get() == Some(idx) {
                                                    "panel-row-selected cursor-pointer w-full text-left py-2 px-3"
                                                } else {
                                                    "panel-row-interactive cursor-pointer w-full text-left py-2 px-3"
                                                }
                                            }
                                            on:click=move |_| {
                                                selected_idx.set(Some(idx));
                                            }
                                        >
                                            <span class="min-w-0">
                                                <span class="flex flex-wrap items-center gap-1.5">
                                                    <span class=kind_badge.1>{kind_badge.0}</span>
                                                    <span class="truncate text-xs font-semibold text-slate-100">
                                                        {c.title}
                                                    </span>
                                                </span>
                                                <span class="block truncate meta-text">{match c.rarity { Some(r) => format!("{} · R{r}", c.id), None => c.id.clone() }}</span>
                                            </span>
                                        </button>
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
                                    <p class="empty-state">"Choose a card or create a new one."</p>
                                </section>
                            }
                            .into_any();
                        };
                        // Read (not just track) the memo: a lazy memo that is never read never subscribes to its sources.
                        selected_shape.with(|_| ());
                        form_refresh.track();
                        let Some(card) = cards_sig.with_untracked(|list| list.get(idx).cloned()) else {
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
                        let tags: Vec<String> = card.vars.keys().cloned().collect();
                        let verify_mode = if !card.checkpoints.is_empty() {
                            "checkpoints"
                        } else if card.verify.is_some() {
                            "single"
                        } else {
                            "none"
                        };

                        view! {
                            <div class="space-y-5">
                                <fieldset class="min-w-0 space-y-5" disabled=editing_json>
                                    // 1. Identity, Artwork & Copy
                                    <section class="card space-y-4">
                                        <p class="field-label">"Card details"</p>
                                        <div class="grid grid-cols-1 gap-3 sm:grid-cols-3">
                                            <label class="field-label">
                                                "Card ID"
                                                <input form="studio-save"
                                                    type="text"
                                                    class="input font-mono"
                                                    prop:value=card.id.clone()
                                                    on:input=move |ev| {
                                                        let v = event_target_value(&ev);
                                                        update_selected(Box::new(move |c| c.id = v));
                                                    }
                                                />
                                            </label>

                                            <label class="field-label">
                                                "Kind"
                                                <select form="studio-save"
                                                    class="input"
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
                                                        update_selected(Box::new(move |c| set_card_kind(c, k)));
                                                    }
                                                >
                                                    <option value="challenge">"Challenge"</option>
                                                    <option value="curse">"Curse"</option>
                                                    <option value="powerup">"Power-Up"</option>
                                                </select>
                                            </label>

                                            <label class="field-label">
                                                "Category"
                                                <input form="studio-save"
                                                    type="text"
                                                    class="input"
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
                                                <select form="studio-save"
                                                    class="input font-mono"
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

                                            {(card.kind == CardKind::Curse || card.channel.is_some()).then(|| view! {
                                                <label class="field-label">
                                                    "Curse channel"
                                                    <select form="studio-save"
                                                        class="input"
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
                                            })}

                                            <label class="field-label">
                                                "Badge text (optional)"
                                                <input form="studio-save"
                                                    type="text"
                                                    title="Leave empty to show the reward, the price or the rarity"
                                                    placeholder=move || {
                                                        cards_sig.with(|cs| {
                                                            selected_idx
                                                                .get()
                                                                .and_then(|i| cs.get(i))
                                                                .and_then(CardDef::derived_badge)
                                                                .unwrap_or_default()
                                                        })
                                                    }
                                                    class="input font-mono"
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
                                            <input form="studio-save"
                                                type="text"
                                                class="input font-semibold"
                                                prop:value=card.title.clone()
                                                on:input=move |ev| {
                                                    let v = event_target_value(&ev);
                                                    update_selected(Box::new(move |c| c.title = v));
                                                }
                                            />
                                        </label>

                                        <label class="field-label">
                                            "Card text"
                                            <textarea form="studio-save"
                                                class="textarea min-h-20"
                                                prop:value=card.body.clone()
                                                on:input=move |ev| {
                                                    let v = event_target_value(&ev);
                                                    update_selected(Box::new(move |c| c.body = v));
                                                }
                                            ></textarea>
                                        </label>

                                        // Fields that only apply to some card types.
                                        <div class="grid grid-cols-1 gap-3 sm:grid-cols-3 items-center">
                                            {(card.kind == CardKind::Curse).then(|| view! {
                                                <label class="field-label">
                                                    "Where it lives"
                                                    <select form="studio-save"
                                                        class="input"
                                                        title="A card in every hand is held by every team all game, and played by sending its proof"
                                                        prop:value=if card.standing { "standing" } else { "deck" }
                                                        on:change=move |ev| {
                                                            let standing = event_target_value(&ev) == "standing";
                                                            update_selected(Box::new(move |c| set_standing(c, standing)));
                                                        }
                                                    >
                                                        <option value="deck">"In the deck"</option>
                                                        <option value="standing">"In every hand"</option>
                                                    </select>
                                                </label>
                                            })}

                                            {(card.kind == CardKind::Curse && !card.standing).then(|| {
                                                // Live reads: rarity is left out of `form_shape`.
                                                let rarity = move || {
                                                    cards_sig.with(|l| l.get(idx).and_then(|c| c.rarity)).unwrap_or(25)
                                                };
                                                view! {
                                                    <label class="field-label">
                                                        {move || format!("Rarity ({} / 100)", rarity())}
                                                        <input form="studio-save"
                                                            type="range"
                                                            min="1"
                                                            max="100"
                                                            class="mt-2 w-full"
                                                            prop:value=move || rarity().to_string()
                                                            on:input=move |ev| {
                                                                if let Ok(v) = event_target_value(&ev).parse::<u8>() {
                                                                    update_selected(Box::new(move |c| c.rarity = Some(v)));
                                                                }
                                                            }
                                                        />
                                                    </label>
                                                }
                                            })}

                                            {(card.kind != CardKind::Powerup && !card.standing).then(|| view! {
                                                <label class="field-label">
                                                    "Stock"
                                                    <input form="studio-save"
                                                        type="number"
                                                        min="1"
                                                        max="65535" required
                                                        title="Copies of this card in the whole game"
                                                        class="input font-mono"
                                                        prop:value=card.copies.to_string()
                                                        on:input=move |ev| {
                                                            if let Ok(v) = event_target_value(&ev).parse::<u16>() {
                                                                update_selected(Box::new(move |c| c.copies = v.max(1)));
                                                            }
                                                        }
                                                    />
                                                </label>
                                            })}

                                            {(card.kind == CardKind::Curse && !card.standing).then(|| view! {
                                                <label class="inline-flex items-center gap-2 pt-4 text-xs text-slate-300 cursor-pointer">
                                                    <input form="studio-save"
                                                        type="checkbox"
                                                        prop:checked=card.can_backfire
                                                        on:change=move |ev| {
                                                            let b = event_target_checked(&ev);
                                                            update_selected(Box::new(move |c| c.can_backfire = b));
                                                        }
                                                    />
                                                    "Can backfire on a Curse Shop buyer"
                                                </label>
                                            })}

                                            {(card.kind == CardKind::Powerup).then(|| view! {
                                                <label class="field-label">
                                                    "Used by"
                                                    <select form="studio-save"
                                                        class="input"
                                                        prop:value=match card.used_by {
                                                            Some(UsedBy::Hunter) => "hunter",
                                                            Some(UsedBy::Hunted) => "hunted",
                                                            Some(UsedBy::Any) => "any",
                                                            None => "",
                                                        }
                                                        on:change=move |ev| {
                                                            let u = match event_target_value(&ev).as_str() {
                                                                "hunter" => Some(UsedBy::Hunter),
                                                                "hunted" => Some(UsedBy::Hunted),
                                                                "any" => Some(UsedBy::Any),
                                                                _ => None,
                                                            };
                                                            update_selected(Box::new(move |c| c.used_by = u));
                                                        }
                                                    >
                                                        <option value="">"Choose…"</option>
                                                        <option value="hunter">"Hunters"</option>
                                                        <option value="hunted">"The Hunted"</option>
                                                        <option value="any">"Either side"</option>
                                                    </select>
                                                </label>
                                            })}

                                            {(card.kind != CardKind::Challenge).then(|| view! {
                                                <label class="field-label">
                                                    "Swipe word (optional)"
                                                    <input form="studio-save"
                                                        type="text"
                                                        placeholder="Play"
                                                        title="The word beside the arrows when the card is held up, such as Tag"
                                                        class="input"
                                                        prop:value=card.play_verb.clone().unwrap_or_default()
                                                        on:input=move |ev| {
                                                            let v = optional_text(event_target_value(&ev));
                                                            update_selected(Box::new(move |c| c.play_verb = v));
                                                        }
                                                    />
                                                </label>
                                            })}
                                            {map_indicator_mode(&card).map(|mode| {
                                                let current = card.map_indicator_secs;
                                                let select_val = match current {
                                                    None => "default",
                                                    Some(0) => "hidden",
                                                    Some(_) => "timed",
                                                };
                                                let allow_timed = mode == MapIndicatorMode::TimedIntel || matches!(current, Some(s) if s > 0);
                                                let hint = match mode {
                                                    MapIndicatorMode::TimedIntel => "Default stays for the hold or effect; Hidden omits it from the map.",
                                                    MapIndicatorMode::TargetSpotOnly => "Default shows the spot while active; Hidden omits it from the map.",
                                                };
                                                view! {
                                                    <div class="flex flex-col gap-1">
                                                        <div class="flex items-end gap-2">
                                                            <label class="field-label flex-1">
                                                                "Map indicator"
                                                                <select form="studio-save"
                                                                    class="input"
                                                                    prop:value=select_val
                                                                    on:change=move |ev| {
                                                                        let next = match event_target_value(&ev).as_str() {
                                                                            "hidden" => Some(0),
                                                                            "timed" => Some(300),
                                                                            _ => None,
                                                                        };
                                                                        update_selected(Box::new(move |c| c.map_indicator_secs = next));
                                                                    }
                                                                >
                                                                    <option value="default">"Default"</option>
                                                                    <option value="hidden">"Hidden"</option>
                                                                    {allow_timed.then(|| view! { <option value="timed">"Timed"</option> })}
                                                                </select>
                                                            </label>
                                                            {matches!(current, Some(s) if s > 0).then(|| view! {
                                                                <label class="field-label w-28">
                                                                    "Duration (s)"
                                                                    <input form="studio-save"
                                                                        type="number"
                                                                        required
                                                                        min="1"
                                                                        max="86400"
                                                                        class="input font-mono"
                                                                        prop:value=current.unwrap_or(300).to_string()
                                                                        on:input=move |ev| {
                                                                            if let Ok(s) = event_target_value(&ev).trim().parse::<u32>() {
                                                                                if s > 0 {
                                                                                    update_selected(Box::new(move |c| c.map_indicator_secs = Some(s)));
                                                                                }
                                                                            }
                                                                        }
                                                                    />
                                                                </label>
                                                            })}
                                                        </div>
                                                        <span class="text-[11px] text-slate-400">{hint}</span>
                                                    </div>
                                                }
                                            })}
                                        </div>

                                        // Who the card is played on, and how long they have to answer it.
                                        {(card.kind != CardKind::Challenge).then(|| {
                                            let is_curse = card.kind == CardKind::Curse;
                                            let target = card.target();
                                            let deadline = card.deadline_secs();
                                            let blocks_claim = card.blocks_claim();
                                            let assigns = card.assigns_challenge();
                                            let can_block_claim = (!assigns && card.asks_target_for_proof()) || blocks_claim;
                                            let show_deadline = card.asks_target_for_proof() || deadline.is_some();
                                            let immunity = card.targeting.as_ref().is_some_and(|t| t.not_during_tag_immunity);
                                            let options: &[(TargetKind, &str)] = if card.standing {
                                                // Sending its proof can't choose a team.
                                                &[(TargetKind::Hunted, "The Hunted")]
                                            } else if is_curse {
                                                &[
                                                    (TargetKind::Hunted, "The Hunted"),
                                                    (TargetKind::Hunter, "A Hunter team (player picks)"),
                                                    (TargetKind::AnyTeam, "Any other team (player picks)"),
                                                ]
                                            } else {
                                                &[
                                                    (TargetKind::None, "Nobody (helps the player's team)"),
                                                    (TargetKind::Hunted, "The Hunted"),
                                                    (TargetKind::Hunter, "A Hunter team (player picks)"),
                                                    (TargetKind::AnyTeam, "Any other team (player picks)"),
                                                    (TargetKind::AllHunters, "Every Hunter team"),
                                                ]
                                            };
                                            view! {
                                                <div class="grid grid-cols-1 gap-3 sm:grid-cols-3 items-start">
                                                    <label class="field-label">
                                                        "Played on"
                                                        <select form="studio-save"
                                                            class="input"
                                                            prop:value=target_to_str(target)
                                                            on:change=move |ev| {
                                                                let t = target_from_str(&event_target_value(&ev));
                                                                update_selected(Box::new(move |c| set_target(c, t)));
                                                            }
                                                        >
                                                            {options
                                                                .iter()
                                                                .map(|(t, label)| view! {
                                                                    <option value=target_to_str(*t)>{*label}</option>
                                                                })
                                                                .collect_view()}
                                                        </select>
                                                    </label>

                                                    {show_deadline.then(|| view! {
                                                        <label class="field-label">
                                                            "Deadline (s)"
                                                            <input form="studio-save"
                                                                type="number"
                                                                min="1"
                                                                max="4294967295"
                                                                required=!(blocks_claim && !assigns)
                                                                placeholder=if blocks_claim && !assigns { "No deadline" } else { "" }
                                                                class="input font-mono"
                                                                prop:value=deadline.map(|d| d.to_string()).unwrap_or_default()
                                                                on:input=move |ev| {
                                                                    let d = event_target_value(&ev).parse::<u32>().ok().filter(|d| *d > 0);
                                                                    update_selected(Box::new(move |c| {
                                                                        c.targeting.get_or_insert_with(TargetingSpec::default).deadline_secs = d;
                                                                    }));
                                                                }
                                                            />
                                                            <span class="text-[11px] text-slate-400 font-normal">
                                                                {if blocks_claim && !assigns {
                                                                    "Starts when the target sees the card. Leave blank to rely on the claim lock."
                                                                } else {
                                                                    "Starts when the target sees the card."
                                                                }}
                                                            </span>
                                                        </label>
                                                        {can_block_claim.then(|| view! {
                                                            <label class="inline-flex items-center gap-2 pt-4 text-xs text-slate-300 cursor-pointer"
                                                                title="The target team can't claim The Box until this card is completed or cleared">
                                                                <input form="studio-save"
                                                                    type="checkbox"
                                                                    prop:checked=blocks_claim
                                                                    on:change=move |ev| {
                                                                        let b = event_target_checked(&ev);
                                                                        update_selected(Box::new(move |c| {
                                                                            c.targeting.get_or_insert_with(TargetingSpec::default).blocks_claim = b;
                                                                        }));
                                                                    }
                                                                />
                                                                "Blocks claiming The Box"
                                                            </label>
                                                        })}
                                                    })}

                                                    {(target == TargetKind::Hunted || immunity).then(|| view! {
                                                        <label class="inline-flex items-center gap-2 pt-4 text-xs text-slate-300 cursor-pointer"
                                                            title="Like a tag, it waits until the Hunted's tag immunity runs out">
                                                            <input form="studio-save"
                                                                type="checkbox"
                                                                prop:checked=immunity
                                                                on:change=move |ev| {
                                                                    let b = event_target_checked(&ev);
                                                                    update_selected(Box::new(move |c| {
                                                                        c.targeting.get_or_insert_with(TargetingSpec::default).not_during_tag_immunity = b;
                                                                    }));
                                                                }
                                                            />
                                                            "Not during tag immunity"
                                                        </label>
                                                    })}
                                                </div>
                                            }
                                        })}

                                        // Optional per-card image overrides + tags
                                        <div class="grid grid-cols-1 gap-3 sm:grid-cols-3">
                                            <label class="field-label">
                                                "Front artwork (optional)"
                                                <select form="studio-save"
                                                    class="input font-mono"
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
                                                "Back artwork (optional)"
                                                <select form="studio-save"
                                                    class="input font-mono"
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
                                                <input form="studio-save"
                                                    type="text"
                                                    placeholder="outdoor, travel, timed"
                                                    class="input font-mono"
                                                    prop:value=move || tags_draft.get()
                                                    on:input=move |ev| {
                                                        // Keep commas in the input while saving the parsed tags, even on Enter.
                                                        let raw = event_target_value(&ev);
                                                        let tags: Vec<String> = raw.split(',')
                                                            .map(str::trim)
                                                            .filter(|s| !s.is_empty())
                                                            .map(str::to_owned)
                                                            .collect();
                                                        tags_draft.set(raw);
                                                        update_selected(Box::new(move |c| c.tags = tags));
                                                    }
                                                />
                                            </label>
                                        </div>

                                        // Per-card text regions: switch off any the artwork already shows.
                                        {
                                            let mut region_keys: Vec<String> = manifest.with_value(|m| {
                                                m.templates
                                                    .get(&card.template)
                                                    .map(|t| t.regions.keys().cloned().collect())
                                                    .unwrap_or_default()
                                            });
                                            if card.channel.is_some() && !region_keys.iter().any(|k| k == "channel") {
                                                region_keys.push("channel".to_string());
                                            }
                                            let hidden_now = card.hide_regions.clone();
                                            (!region_keys.is_empty()).then(|| view! {
                                                <div class="space-y-1.5">
                                                    <p class="field-label">"Text drawn on the card"</p>
                                                    <p class="text-xs text-slate-400">
                                                        "Turn off any text the artwork already shows. Hidden text is still used for screen readers, lists and AI checks."
                                                    </p>
                                                    <div class="flex flex-wrap gap-1.5">
                                                        {region_keys
                                                            .into_iter()
                                                            .map(|key| {
                                                                let shown = !hidden_now.contains(&key);
                                                                let label = key.clone();
                                                                view! {
                                                                    <button
                                                                        type="button"
                                                                        aria-pressed=shown.to_string()
                                                                        title=if shown { "Drawn on the card. Click to hide." } else { "Hidden (baked into the art). Click to draw." }
                                                                        class=if shown { "badge-cyan cursor-pointer" } else { "badge-muted cursor-pointer line-through" }
                                                                        on:click=move |_| {
                                                                            let key = key.clone();
                                                                            update_selected(Box::new(move |c| {
                                                                                if let Some(i) = c.hide_regions.iter().position(|k| *k == key) {
                                                                                    c.hide_regions.remove(i);
                                                                                } else {
                                                                                    c.hide_regions.push(key);
                                                                                }
                                                                            }));
                                                                        }
                                                                    >
                                                                        {label}
                                                                    </button>
                                                                }
                                                            })
                                                            .collect_view()}
                                                    </div>
                                                </div>
                                            })
                                        }
                                    </section>

                                    // 2. Economy shorthand
                                    <section class="card space-y-3">
                                        <p class="field-label">"Rewards and cost"</p>
                                        <div class="grid grid-cols-1 gap-3 sm:grid-cols-3">
                                            <label class="field-label">
                                                "Cash reward ($)"
                                                <input form="studio-save"
                                                    type="number"
                                                    class="input font-mono"
                                                    prop:value=econ.reward_cash.to_string()
                                                    on:input=move |ev| {
                                                        let raw = event_target_value(&ev);
                                                        // Clearing the field sets 0 instead of silently keeping the old value.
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
                                                "Time reward (seconds)"
                                                <input form="studio-save"
                                                    type="number"
                                                    class="input font-mono"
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
                                                "Cost ($, optional)"
                                                <input form="studio-save"
                                                    type="number"
                                                    placeholder="Optional"
                                                    class="input font-mono"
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
                                            <p class="field-label">"Verification"</p>
                                            <div class="flex flex-wrap items-center gap-1.5">
                                                {[("none", "None"), ("single", "Single step"), ("checkpoints", "Checkpoints")]
                                                    .into_iter()
                                                    // A card in every hand is played by its one proof.
                                                    .filter(|(m, _)| !card.standing || *m == "single" || *m == verify_mode)
                                                    .map(|(m, lbl)| {
                                                        let active = verify_mode == m;
                                                        view! {
                                                            <button
                                                                type="button"
                                                                aria-pressed=active.to_string()
                                                                class=if active { "badge-cyan cursor-pointer" } else { "badge-muted cursor-pointer" }
                                                                on:click=move |_| {
                                                                    update_selected(Box::new(move |c| {
                                                                    let asked = c.asks_target_for_proof();
                                                                    match m {
                                                                        "none" => {
                                                                            c.verify = None;
                                                                            c.checkpoints.clear();
                                                                        }
                                                                        "single" => {
                                                                            // Preserve Step 1's verify config instead of wiping it.
                                                                            let preserved = c.verify.take().or_else(|| {
                                                                                c.checkpoints.first().map(|cp| cp.verify.clone())
                                                                            });
                                                                            c.checkpoints.clear();
                                                                            c.verify = Some(preserved.unwrap_or_else(default_verify));
                                                                        }
                                                                        "checkpoints" => {
                                                                            // Carry existing single verify into Step 1 instead of wiping it.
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
                                                                    }
                                                                    default_deadline(c, asked);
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
                                                let lands = v.lands_within_secs;
                                                view! {
                                                    {(card.standing || lands.is_some()).then(|| view! {
                                                        <div class="grid grid-cols-1 gap-3 sm:grid-cols-3 items-start">
                                                            <label class="field-label">
                                                                "Must be approved within (seconds, optional)"
                                                                <input form="studio-save"
                                                                    type="number"
                                                                    min="1"
                                                                    max="4294967295"
                                                                    placeholder="Any time"
                                                                    title="Game time from sending the proof to its approval. Later than that, the card doesn't land."
                                                                    class="input font-mono"
                                                                    prop:value=lands.map(|d| d.to_string()).unwrap_or_default()
                                                                    on:input=move |ev| {
                                                                        let d = event_target_value(&ev).parse::<u32>().ok().filter(|d| *d > 0);
                                                                        update_selected(Box::new(move |c| {
                                                                            c.verify.get_or_insert_with(default_verify).lands_within_secs = d;
                                                                        }));
                                                                    }
                                                                />
                                                            </label>
                                                            <p class="text-xs text-slate-400 sm:col-span-2 sm:pt-6">
                                                                "The player's proof plays this card. Approved later than this, or after The Box has changed hands, it doesn't land. Time paused doesn't count."
                                                            </p>
                                                        </div>
                                                    })}
                                                    <VerifyEditor
                                                        verify=v
                                                        tags=tags.clone()
                                                        play_inputs=card.play_inputs.clone()
                                                        allow_chosen_point=card.kind != CardKind::Challenge && !card.standing
                                                        add_play_input=Callback::new(move |t: PlayInputType| {
                                                            let mut key = String::new();
                                                            cards_sig.update(|l| {
                                                                if let Some(c) = l.get_mut(idx) {
                                                                    let spec = registry::new_play_input(t, &c.play_inputs);
                                                                    key = spec.key.clone();
                                                                    c.play_inputs.push(spec);
                                                                }
                                                            });
                                                            key
                                                        })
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
                                                                <select form="studio-save"
                                                                    class="input w-auto"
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
                                                                        <div class="flex flex-wrap items-center justify-between gap-2">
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
                                                                            <label class="field-label">
                                                                                "Checkpoint ID"
                                                                                <input form="studio-save"
                                                                                    type="text"
                                                                                    placeholder="checkpoint-id"
                                                                                    class="input font-mono"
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
                                                                            </label>
                                                                            <label class="field-label">
                                                                                "Checkpoint name"
                                                                                <input form="studio-save"
                                                                                    type="text"
                                                                                    class="input"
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
                                                                            </label>
                                                                            <label class="field-label">
                                                                                "Reward ($, optional)"
                                                                                <input form="studio-save"
                                                                                    type="number"
                                                                                    class="input font-mono"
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
                                                                            </label>
                                                                        </div>
                                                                        <VerifyEditor
                                                                            verify=cp.verify
                                                                            tags=tags.clone()
                                                                            play_inputs=card.play_inputs.clone()
                                                                            allow_chosen_point=card.kind != CardKind::Challenge && !card.standing
                                                                            add_play_input=Callback::new(move |t: PlayInputType| {
                                                                                let mut key = String::new();
                                                                                cards_sig.update(|l| {
                                                                                    if let Some(c) = l.get_mut(idx) {
                                                                                        let spec = registry::new_play_input(t, &c.play_inputs);
                                                                                        key = spec.key.clone();
                                                                                        c.play_inputs.push(spec);
                                                                                    }
                                                                                });
                                                                                key
                                                                            })
                                                                            update_selected=Callback::new(move |f: Box<dyn FnOnce(&mut VerifySpec)>| {
                                                                                update_selected(Box::new(move |c| {
                                                                                    if let Some(ch) = c.checkpoints.get_mut(ci) {
                                                                                        f(&mut ch.verify);
                                                                                    }
                                                                                }));
                                                                            })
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

                                    // 4. Effects, play inputs, usage and actions, drawn from the registry.
                                    {effects_and_actions(cards_sig, idx, &card)}
                                </fieldset>

                                // 5. Recipes and the raw JSON escape hatch
                                <section class="card space-y-3">
                                    <div class="flex flex-wrap items-center justify-between gap-2">
                                        <p class="field-label">"Advanced"</p>
                                        <button
                                            type="button"
                                            class="btn-ghost py-1 text-xs"
                                            disabled=editing_json
                                        on:click=move |_| show_advanced.update(|v| *v = !*v)
                                        >
                                            {move || if show_advanced.get() { "Hide raw JSON" } else { "Edit raw JSON" }}
                                        </button>
                                    </div>

                                    <fieldset class="flex flex-wrap gap-1.5" disabled=editing_json>
                                        <button
                                            type="button"
                                            class="badge-rose cursor-pointer"
                                            on:click=move |_| {
                                                let has_curse_tpl = manifest
                                                    .with_value(|m| m.templates.contains_key("curse_default"));
                                                update_selected(Box::new(move |c| {
                                                    // Complete, role-appropriate Fragile Box curse recipe.
                                                    set_card_kind(c, CardKind::Curse);
                                                    c.rarity = Some(75);
                                                    c.badge = None;
                                                    if has_curse_tpl {
                                                        c.template = "curse_default".to_string();
                                                    }
                                                    c.channel = Some("box_movement".to_string());
                                                    c.economy = None;
                                                    c.verify = None;
                                                    c.checkpoints.clear();
                                                    c.targeting = Some(TargetingSpec {
                                                        target: TargetKind::Hunted,
                                                        deadline_secs: None,
                                                        ..TargetingSpec::default()
                                                    });
                                                    if !c.effects.iter().any(|e| matches!(e, CardEffectSpec::BoxFragile { .. })) {
                                                        c.effects.push(CardEffectSpec::BoxFragile {
                                                            warmup_secs: 15,
                                                            duration_secs: 300,
                                                            max_accel_mg: 1200,
                                                            max_gyro_dps: 0,
                                                            ends_on_violation: false,
                                                        });
                                                    }
                                                    if c.on_violation.is_empty() {
                                                        c.on_violation.push(CardActionSpec::AddTimeSecs {
                                                            to: None,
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
                                    </fieldset>

                                    <p class="text-xs text-slate-400">
                                        {format!(
                                            "Template variables ({{{{name}}}} in card text) are edited in the raw JSON for now. This card has {}.",
                                            match card.vars.len() { 1 => "1 variable".to_string(), n => format!("{n} variables") },
                                        )}
                                    </p>

                                    <Show when=move || show_advanced.get()>
                                        <div class="space-y-2">
                                            <label class="field-label">
                                                "Card JSON"
                                                <textarea class="textarea min-h-56 font-mono"
                                                    prop:value=move || json_draft.get().unwrap_or_else(|| {
                                                        cards_sig.with(|list| {
                                                            list.get(idx)
                                                                .and_then(|c| serde_json::to_string_pretty(c).ok())
                                                                .unwrap_or_default()
                                                        })
                                                    })
                                                    on:input=move |ev| {
                                                        json_draft.set(Some(event_target_value(&ev)));
                                                        adv_json_err.set(None);
                                                    }
                                                ></textarea>
                                            </label>
                                            {move || adv_json_err.get().map(|e| view! { <p class="alert-error" role="alert">{e}</p> })}
                                            <div class="form-actions">
                                                <button type="button" class="btn-ghost" disabled=move || !editing_json.get()
                                                    on:click=move |_| {
                                                        json_draft.set(None);
                                                        adv_json_err.set(None);
                                                    }>
                                                    "Revert JSON"
                                                </button>
                                                <button type="button" class="btn-secondary" disabled=move || !editing_json.get()
                                                    on:click=move |_| {
                                                        let Some(raw) = json_draft.get_untracked() else { return };
                                                        match serde_json::from_str::<CardDef>(&raw) {
                                                            Ok(parsed) => {
                                                                if let Some(problem) = registry::null_param(&parsed) {
                                                                    adv_json_err.set(Some(problem));
                                                                    return;
                                                                }
                                                                tags_draft.set(parsed.tags.join(", "));
                                                                adv_json_err.set(None);
                                                                json_draft.set(None);
                                                                update_selected(Box::new(move |c| {
                                                                    let asked = c.asks_target_for_proof();
                                                                    *c = parsed;
                                                                    default_deadline(c, asked);
                                                                }));
                                                                form_refresh.update(|n| *n = n.wrapping_add(1));
                                                            }
                                                            Err(e) => adv_json_err.set(Some(format!("Invalid JSON: {e}"))),
                                                        }
                                                    }>
                                                    "Apply JSON"
                                                </button>
                                            </div>
                                        </div>
                                    </Show>
                                </section>
                            </div>
                        }
                        .into_any()
                    }}
                </div>

                // Right: Sticky live CardView preview
                <aside id="studio-preview" class="studio-preview lg:col-span-3">
                    <div class="flex flex-wrap items-center justify-between gap-2">
                        <h3 class="section-title">"Preview"</h3>
                        <FlipButton back=show_back />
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
                        let vars = sample_vars(&card);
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
                    <a href="#studio-save" class="btn-ghost lg:hidden">"Back to editor"</a>
                </aside>
            </div>
        </fieldset>
    }
}

/// Effects, play inputs, usage charges and action lists for card `idx`. Which lists
/// show depends on the card's type, target and effects, all part of `form_shape`.
fn effects_and_actions(cards: RwSignal<Vec<CardDef>>, idx: usize, card: &CardDef) -> impl IntoView {
    let kind = card.kind;
    let played = kind != CardKind::Challenge;
    let target = card.target();
    let can_be_broken = card.effects.iter().any(CardEffectSpec::can_be_broken);
    let asks_proof = card.asks_target_for_proof();

    let play_inputs = Memo::new(move |_| {
        cards.with(|l| l.get(idx).map(|c| c.play_inputs.clone()).unwrap_or_default())
    });
    let add_play_input = Callback::new(move |t: PlayInputType| {
        let mut key = String::new();
        cards.update(|l| {
            if let Some(c) = l.get_mut(idx) {
                let spec = registry::new_play_input(t, &c.play_inputs);
                key = spec.key.clone();
                c.play_inputs.push(spec);
            }
        });
        key
    });
    let default_to = |hook: ActionHook| recipient_label(hook.default_recipient(target));

    let effects = ListBinding::new(cards, idx, |c| &c.effects, |c, v| {
        let asked = c.asks_target_for_proof();
        c.effects = v;
        default_deadline(c, asked);
    });
    let inputs = ListBinding::new(cards, idx, |c| &c.play_inputs, |c, v| c.play_inputs = v);

    // (hook, title, help, shown)
    let hooks: [(ActionHook, &'static str, &'static str, bool); 4] = [
        (
            ActionHook::OnPlay,
            "When played",
            "Runs as soon as the card is played.",
            played || !card.on_play.is_empty(),
        ),
        (
            ActionHook::OnComplete,
            if played { "When the proof is approved" } else { "When completed" },
            if played {
                "Runs once the target's proof is approved."
            } else {
                "Rewards on top of the cash and time above."
            },
            !played || asks_proof || !card.on_complete.is_empty(),
        ),
        (
            ActionHook::OnViolation,
            "On each violation",
            "Runs when the target breaks the curse, as reported by The Box or the Gamemaster.",
            can_be_broken || !card.on_violation.is_empty(),
        ),
        (
            ActionHook::OnExpire,
            "If the deadline passes",
            "Runs once for each target team that misses its deadline.",
            (played && (asks_proof || card.deadline_secs().is_some())) || !card.on_expire.is_empty(),
        ),
    ];
    let action_lists = hooks
        .into_iter()
        .filter(|(_, _, _, shown)| *shown)
        .map(|(hook, title, help, _)| {
            let list = match hook {
                ActionHook::OnPlay => ListBinding::new(cards, idx, |c| &c.on_play, |c, v| c.on_play = v),
                ActionHook::OnComplete => {
                    ListBinding::new(cards, idx, |c| &c.on_complete, |c, v| c.on_complete = v)
                }
                ActionHook::OnViolation => {
                    ListBinding::new(cards, idx, |c| &c.on_violation, |c, v| c.on_violation = v)
                }
                _ => ListBinding::new(cards, idx, |c| &c.on_expire, |c, v| c.on_expire = v),
            };
            view! {
                <RegistryList title help add_label="+ Add action" entries=registry::ACTIONS
                    card_kind=kind list play_inputs add_play_input default_to=default_to(hook) />
            }
        })
        .collect_view();

    let usage = (kind == CardKind::Powerup).then(|| {
        let usage = card.usage.clone();
        let set_usage = move |f: Box<dyn FnOnce(&mut Option<CardUsageSpec>)>| {
            cards.update(|l| {
                if let Some(c) = l.get_mut(idx) {
                    f(&mut c.usage);
                }
            })
        };
        let fields = usage.clone().map(|u| {
            let num = move |raw: String| raw.trim().parse::<u32>().ok();
            view! {
                <div class="grid grid-cols-1 gap-3 sm:grid-cols-3">
                    <label class="field-label">
                        "Charges"
                        <input form="studio-save" type="number" min="1" max="65535" required
                            class="input font-mono" prop:value=u.charges.to_string()
                            on:input=move |ev| {
                                if let Ok(n) = event_target_value(&ev).trim().parse::<u16>() {
                                    set_usage(Box::new(move |u| if let Some(u) = u { u.charges = n.max(1) }));
                                }
                            } />
                        <span class="field-hint">"Uses before the card is spent."</span>
                    </label>
                    <label class="field-label">
                        "Wait between uses (s)"
                        <input form="studio-save" type="number" min="0" class="input font-mono"
                            prop:value=u.cooldown_secs.to_string()
                            on:input=move |ev| {
                                let n = num(event_target_value(&ev)).unwrap_or(0);
                                set_usage(Box::new(move |u| if let Some(u) = u { u.cooldown_secs = n }));
                            } />
                    </label>
                    <label class="field-label">
                        "Expires after (s, optional)"
                        <input form="studio-save" type="number" min="1" class="input font-mono"
                            placeholder="Never"
                            prop:value=u.expires_after_secs.map(|s| s.to_string()).unwrap_or_default()
                            on:input=move |ev| {
                                let n = num(event_target_value(&ev)).filter(|n| *n > 0);
                                set_usage(Box::new(move |u| if let Some(u) = u { u.expires_after_secs = n }));
                            } />
                        <span class="field-hint">"Counted from the first use."</span>
                    </label>
                </div>
            }
        });
        view! {
            <div class="space-y-3">
                <label class="inline-flex items-center gap-2 text-sm text-slate-300 cursor-pointer">
                    <input form="studio-save" type="checkbox" prop:checked=usage.is_some()
                        on:change=move |ev| {
                            let on = event_target_checked(&ev);
                            set_usage(Box::new(move |u| {
                                *u = on.then(|| CardUsageSpec {
                                    charges: 3,
                                    cooldown_secs: 60,
                                    expires_after_secs: None,
                                });
                            }));
                        } />
                    "Can be used more than once (charges)"
                </label>
                {fields}
            </div>
        }
    });

    view! {
        <section class="card space-y-6">
            <p class="field-label">{if played { "Effects and actions" } else { "Completion actions" }}</p>
            {played.then(|| view! {
                <RegistryList title="Effects" add_label="+ Add effect" entries=registry::EFFECTS
                    help="What the card does while it is active."
                    card_kind=kind list=effects play_inputs add_play_input />
                <RegistryList title="Play inputs" add_label="+ Add input" entries=registry::PLAY_INPUTS
                    help="What the player chooses when they play the card. Effects can use these values."
                    card_kind=kind list=inputs play_inputs add_play_input />
            })}
            {usage}
            {action_lists}
        </section>
    }
}

/// How tags fill in what the AI reads, naming the card's own.
fn tags_hint(tags: &[String]) -> String {
    let own = match tags {
        [] => "This card has no variables of its own yet (add them in the card JSON under Advanced).".to_string(),
        tags => format!(
            "This card's: {}.",
            tags.iter()
                .map(|t| format!("{{{{{t}}}}}"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    format!(
        "Tags: write {{{{name}}}} in a question, its yes and no descriptions, the context, or the choice question and options, and the AI gets the value the team's draw rolled. {{{{current_time}}}} is when the team sent the evidence, on the game's clock (e.g. 14:35). {own} The label prompt and the card's text can use the card's variables too."
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MapIndicatorMode {
    /// Cards producing timed intel or live bearings (supports Default / Hidden / Timed).
    TimedIntel,
    /// Cards producing active target spots (supports Default / Hidden).
    TargetSpotOnly,
}

/// Whether `card` produces a live map indicator, and which lifetime options
/// apply to it. Keeps `map_indicator_secs` hidden on cards with no map output.
fn map_indicator_mode(card: &CardDef) -> Option<MapIndicatorMode> {
    if card.kind == CardKind::Challenge {
        return None;
    }
    let has_intel_effect = card.effects.iter().any(|e| {
        matches!(
            e,
            CardEffectSpec::Sector {}
                | CardEffectSpec::WithinRadius { .. }
                | CardEffectSpec::Bearing { .. }
                | CardEffectSpec::HotterColder { .. }
        )
    });
    let verifies = card
        .verify
        .iter()
        .chain(card.checkpoints.iter().map(|cp| &cp.verify));
    let has_shared_gps = verifies.clone().any(|v| {
        v.share_evidence_with != EvidenceShareMode::None
            && (v.require_gps || v.capture == CaptureMode::Gps)
    });
    if has_intel_effect || has_shared_gps {
        return Some(MapIndicatorMode::TimedIntel);
    }
    let has_target_spot = verifies.clone().any(|v| {
        matches!(
            v.gps_rule,
            Some(GpsRuleSpec::Point { .. } | GpsRuleSpec::ChosenPoint { .. })
        )
    });
    if has_target_spot {
        return Some(MapIndicatorMode::TargetSpotOnly);
    }
    // Preserve access to the field if a card already has a custom value set.
    card.map_indicator_secs.map(|_| MapIndicatorMode::TimedIntel)
}

#[component]
fn VerifyEditor(
    verify: VerifySpec,
    /// The card's own variables, for the tags hint.
    tags: Vec<String>,
    /// The card's play inputs, used by `ChosenPoint` to pick a `Location` input.
    play_inputs: Vec<PlayInputSpec>,
    /// Challenges never collect `play_inputs`, so `ChosenPoint` only applies to curses/power-ups.
    allow_chosen_point: bool,
    /// Creates and appends a new play input on the selected card, returning its key.
    add_play_input: Callback<PlayInputType, String>,
    update_selected: Callback<Box<dyn FnOnce(&mut VerifySpec)>>,
) -> impl IntoView {
    let checks = verify.checks.clone();
    let choice = verify.choice.clone();
    let uses_ai = verify.reviewer == ReviewerMode::AiWithGmFallback;
    // The GM picks a choice option by hand on gm_only cards.
    let show_choice = uses_ai || verify.reviewer == ReviewerMode::GmOnly;

    view! {
        <div class="space-y-4">
            <div class="grid grid-cols-1 gap-3 sm:grid-cols-3">
                <label class="field-label">
                    "Capture"
                    <select form="studio-save"
                        class="input"
                        prop:value=capture_to_str(verify.capture)
                        on:change=move |ev| {
                            let c = capture_from_str(&event_target_value(&ev));
                            update_selected.run(Box::new(move |v| {
                                v.capture = c;
                                // Only a recording takes a label.
                                if !matches!(c, CaptureMode::Photo | CaptureMode::Video | CaptureMode::Audio) {
                                    v.label_prompt = None;
                                }
                            }));
                        }
                    >
                        <option value="photo">"Live photo"</option>
                        <option value="video">"Live video"</option>
                        <option value="audio">"Live audio"</option>
                        <option value="gps">"Browser GPS"</option>
                        <option value="text">"Text"</option>
                        <option value="none">"Nothing (trust, or the Gamemaster)"</option>
                    </select>
                </label>

                <label class="field-label">
                    "Reviewer"
                    <select form="studio-save"
                        class="input"
                        prop:value=reviewer_to_str(verify.reviewer)
                        on:change=move |ev| {
                            let r = reviewer_from_str(&event_target_value(&ev));
                            update_selected.run(Box::new(move |v| {
                                v.reviewer = r;
                                if r == ReviewerMode::AutoGps && v.gps_rule.is_none() {
                                    v.require_gps = true;
                                    v.gps_rule = Some(GpsRuleSpec::Relative {
                                        kind: RelativeGpsKind::WithinBoxM,
                                        radius_m: 100.0,
                                    });
                                }
                            }));
                        }
                    >
                        <option value="ai_with_gm_fallback">"AI, then the Gamemaster if unsure"</option>
                        <option value="gm_only">"Gamemaster only"</option>
                        <option value="auto_gps">"GPS check"</option>
                        <option value="honor">"Nobody (trust the team)"</option>
                    </select>
                </label>

                <label class="field-label">
                    "Share evidence with"
                    <select form="studio-save"
                        class="input"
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
                        <option value="none">"Team and Gamemaster only"</option>
                        <option value="caster">"Forward to caster (scrying)"</option>
                        <option value="all_hunters">"All Hunters"</option>
                    </select>
                </label>
            </div>

            <div class="flex flex-wrap gap-4 text-xs text-slate-300">
                <label class="inline-flex items-center gap-1.5 cursor-pointer">
                    <input form="studio-save"
                        type="checkbox"
                        prop:checked=verify.allow_appeal
                        on:change=move |ev| {
                            let b = event_target_checked(&ev);
                            update_selected.run(Box::new(move |v| v.allow_appeal = b));
                        }
                    />
                    "Allow an appeal to the Gamemaster"
                </label>
                <label class="inline-flex items-center gap-1.5 cursor-pointer">
                    <input form="studio-save"
                        type="checkbox"
                        prop:checked=verify.require_gps
                        on:change=move |ev| {
                            let b = event_target_checked(&ev);
                            update_selected.run(Box::new(move |v| v.require_gps = b));
                        }
                    />
                    "Attach live GPS"
                </label>
            </div>

            // Media duration / audio controls when Capture is Video or Audio
            {matches!(verify.capture, CaptureMode::Video | CaptureMode::Audio).then(|| {
                let audio_on = verify.audio.unwrap_or(false);
                let min_s = verify.min_secs.map(|v| v.to_string()).unwrap_or_default();
                let max_s = verify.max_secs.map(|v| v.to_string()).unwrap_or_default();
                view! {
                    <div class="grid grid-cols-1 gap-3 sm:grid-cols-3 items-center card-subtle p-3">
                        <label class="inline-flex items-center gap-1.5 text-xs text-slate-300 cursor-pointer">
                            <input form="studio-save"
                                type="checkbox"
                                prop:checked=audio_on
                                on:change=move |ev| {
                                    let b = event_target_checked(&ev);
                                    update_selected.run(Box::new(move |v| v.audio = Some(b)));
                                }
                            />
                            "Require audio track"
                        </label>
                        <label class="field-label">
                            "Minimum (seconds)"
                            <input form="studio-save"
                                type="number"
                                min="1" max="65535"
                                placeholder="e.g. 3"
                                class="input font-mono"
                                prop:value=min_s
                                on:input=move |ev| {
                                    let opt = event_target_value(&ev).trim().parse::<u16>().ok();
                                    update_selected.run(Box::new(move |v| v.min_secs = opt));
                                }
                            />
                        </label>
                        <label class="field-label">
                            "Maximum (seconds)"
                            <input form="studio-save"
                                type="number"
                                min="1" max="65535"
                                placeholder="e.g. 15"
                                class="input font-mono"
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

            // A typed label sent with the recording, e.g. what a drawing shows.
            {matches!(verify.capture, CaptureMode::Photo | CaptureMode::Video | CaptureMode::Audio).then(|| {
                let prompt = verify.label_prompt.clone().unwrap_or_default();
                view! {
                    <label class="field-label">
                        "Ask the team to label it (optional)"
                        <input form="studio-save"
                            type="text"
                            class="input"
                            placeholder="e.g. What did you draw?"
                            prop:value=prompt
                            on:input=move |ev| {
                                let opt = optional_text(event_target_value(&ev));
                                update_selected.run(Box::new(move |v| v.label_prompt = opt));
                            }
                        />
                        <span class="field-hint">
                            "The team types an answer before sending, and the AI checks the recording against it. Ask about it in a question, e.g. Does the drawing show what the team says it does?"
                        </span>
                    </label>
                }
            })}

            // Auto GPS / Geofence Rule Editor
            {(verify.reviewer == ReviewerMode::AutoGps || verify.gps_rule.is_some()).then(|| {
                let rule = verify.gps_rule.clone().unwrap_or(GpsRuleSpec::Relative {
                    kind: RelativeGpsKind::WithinBoxM,
                    radius_m: 100.0,
                });
                let is_point = matches!(rule, GpsRuleSpec::Point { .. });
                let is_relative = matches!(rule, GpsRuleSpec::Relative { .. });
                let is_chosen = matches!(rule, GpsRuleSpec::ChosenPoint { .. });
                view! {
                    <div class="card-subtle p-3 space-y-2.5">
                        <div class="flex flex-wrap items-center justify-between gap-2">
                            <p class="field-label">"GPS boundary"</p>
                            <div class="flex flex-wrap items-center gap-1.5">
                                <button
                                    type="button"
                                    aria-pressed=is_point.to_string()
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
                                    "Fixed point"
                                </button>
                                <button
                                    type="button"
                                    aria-pressed=is_relative.to_string()
                                    class=if is_relative { "badge-cyan cursor-pointer" } else { "badge-muted cursor-pointer" }
                                    on:click=move |_| {
                                        update_selected.run(Box::new(|v| {
                                            v.gps_rule = Some(GpsRuleSpec::Relative {
                                                kind: RelativeGpsKind::WithinBoxM,
                                                radius_m: 100.0,
                                            });
                                        }));
                                    }
                                >
                                    "Relative to Box"
                                </button>
                                {(allow_chosen_point || is_chosen).then(|| {
                                    let existing_loc = play_inputs
                                        .iter()
                                        .find(|p| p.input_type == PlayInputType::Location)
                                        .map(|p| p.key.clone());
                                    view! {
                                        <button
                                            type="button"
                                            aria-pressed=is_chosen.to_string()
                                            class=if is_chosen { "badge-cyan cursor-pointer" } else { "badge-muted cursor-pointer" }
                                            on:click=move |_| {
                                                if !is_chosen {
                                                    let key = existing_loc
                                                        .clone()
                                                        .unwrap_or_else(|| add_play_input.run(PlayInputType::Location));
                                                    update_selected.run(Box::new(move |v| {
                                                        v.gps_rule = Some(GpsRuleSpec::ChosenPoint {
                                                            input: key,
                                                            radius_m: 30.0,
                                                        });
                                                    }));
                                                }
                                            }
                                        >
                                            "Chosen on map"
                                        </button>
                                    }
                                })}
                            </div>
                        </div>
                        {match rule {
                            GpsRuleSpec::Point { lat, lon, radius_m } => view! {
                                <div class="grid grid-cols-1 gap-2 sm:grid-cols-3">
                                    <label class="field-label">
                                        "Latitude"
                                        <input form="studio-save"
                                            type="number"
                                            required step="any" min="-90" max="90"
                                            class="input font-mono"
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
                                        <input form="studio-save"
                                            type="number"
                                            required step="any" min="-180" max="180"
                                            class="input font-mono"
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
                                        <input form="studio-save"
                                            type="number"
                                            required min="0.01" step="any"
                                            class="input font-mono"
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
                            GpsRuleSpec::Relative { radius_m, .. } => view! {
                                <div class="grid grid-cols-1 gap-2 sm:grid-cols-2">
                                    <p class="field-label">
                                        "Measured from"
                                        <span class="block pt-2 text-sm text-slate-300">"The Box's real location"</span>
                                    </p>
                                    <label class="field-label">
                                        "Radius (m)"
                                        <input form="studio-save"
                                            type="number"
                                            required min="0.01" step="any"
                                            class="input font-mono"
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
                            GpsRuleSpec::ChosenPoint { input, radius_m } => {
                                let loc_inputs: Vec<PlayInputSpec> = play_inputs
                                    .iter()
                                    .filter(|p| p.input_type == PlayInputType::Location)
                                    .cloned()
                                    .collect();
                                let single_valid = loc_inputs.len() == 1 && loc_inputs[0].key == input;
                                let missing = (!input.is_empty()
                                    && !loc_inputs.iter().any(|p| p.key == input))
                                    .then(|| input.clone());
                                view! {
                                    <div class="grid grid-cols-1 gap-2 sm:grid-cols-2">
                                        {(!single_valid).then(|| view! {
                                            <label class="field-label">
                                                "Map location input"
                                                <select form="studio-save"
                                                    class="input"
                                                    required
                                                    prop:value=input.clone()
                                                    on:change=move |ev| {
                                                        let key = match event_target_value(&ev).as_str() {
                                                            "__new" => add_play_input.run(PlayInputType::Location),
                                                            key => key.to_string(),
                                                        };
                                                        update_selected.run(Box::new(move |v| {
                                                            if let Some(GpsRuleSpec::ChosenPoint { input, .. }) = v.gps_rule.as_mut() {
                                                                *input = key;
                                                            }
                                                        }));
                                                    }
                                                >
                                                    {missing.map(|k| view! {
                                                        <option value=k.clone()>{format!("{k} (missing input)")}</option>
                                                    })}
                                                    {loc_inputs
                                                        .into_iter()
                                                        .map(|p| {
                                                            let text = if p.label.is_empty() {
                                                                format!("Player picks: {}", p.key)
                                                            } else {
                                                                format!("Player picks: {} ({})", p.label, p.key)
                                                            };
                                                            view! { <option value=p.key>{text}</option> }
                                                        })
                                                        .collect_view()}
                                                    <option value="__new">"+ New map location input"</option>
                                                </select>
                                            </label>
                                        })}
                                        <label class="field-label">
                                            "Radius (m)"
                                            <input form="studio-save"
                                                type="number"
                                                required min="0.01" step="any"
                                                class="input font-mono"
                                                prop:value=radius_m.to_string()
                                                on:input=move |ev| {
                                                    if let Ok(val) = event_target_value(&ev).trim().parse::<f64>() {
                                                        update_selected.run(Box::new(move |v| {
                                                            if let Some(GpsRuleSpec::ChosenPoint { radius_m, .. }) = v.gps_rule.as_mut() {
                                                                *radius_m = val;
                                                            }
                                                        }));
                                                    }
                                                }
                                            />
                                        </label>
                                    </div>
                                }
                                .into_any()
                            }
                        }}
                    </div>
                }
            })}

            <label class="field-label">
                "Notes for the Gamemaster (optional)"
                <input form="studio-save"
                    type="text"
                    placeholder="What to look for when reviewing this"
                    class="input"
                    prop:value=verify.gm_notes.unwrap_or_default()
                    on:input=move |ev| {
                        let s = event_target_value(&ev);
                        let opt = (!s.trim().is_empty()).then_some(s);
                        update_selected.run(Box::new(move |v| v.gm_notes = opt));
                    }
                />
            </label>

            // AI decision ([cards.verify] context, live-capture check, limits, [[cards.verify.checks]])
            {uses_ai.then(|| {
                let card_pass = verify.pass_confidence;
                let card_fail = verify.fail_confidence;
                let inherited_pass = card_pass.unwrap_or(DEFAULT_PASS_CONFIDENCE);
                let inherited_fail = card_fail.unwrap_or(DEFAULT_FAIL_CONFIDENCE);
                let total = checks.len();
                let min_pass = verify.min_checks_pass;
                let context = verify.context.clone().unwrap_or_default();
                let anti_spoof = verify.anti_spoof;
                let live_capture = matches!(verify.capture, CaptureMode::Photo | CaptureMode::Video);
                let checks = checks.clone();
                let update_check = move |qi: usize, f: Box<dyn FnOnce(&mut VerifyCheckSpec)>| {
                    update_selected.run(Box::new(move |v| {
                        if let Some(c) = v.checks.get_mut(qi) {
                            f(c);
                        }
                    }));
                };
                view! {
                    <div class="divider pt-3 space-y-3">
                        <div>
                            <p class="field-label">"AI decision"</p>
                            <p class="field-hint">
                                "The AI sees the evidence with the card's title and text (and the team's label, if the card asks for one), and answers each question on its own, reporting how sure it is. Phrase each question so yes means done, and name what it checks: it never sees the other questions."
                            </p>
                            <p class="field-hint">{tags_hint(&tags)}</p>
                        </div>
                        <label class="field-label">
                            "Context (optional)"
                            <textarea form="studio-save"
                                class="textarea min-h-14"
                                placeholder="Trusted background sent with the evidence, e.g. The players are in Cairns, Queensland."
                                prop:value=context
                                on:input=move |ev| {
                                    let opt = optional_text(event_target_value(&ev));
                                    update_selected.run(Box::new(move |v| v.context = opt));
                                }
                            ></textarea>
                        </label>
                        {live_capture.then(|| view! {
                            <label class="inline-flex items-center gap-1.5 text-xs text-slate-300 cursor-pointer">
                                <input form="studio-save"
                                    type="checkbox"
                                    prop:checked=anti_spoof
                                    on:change=move |ev| {
                                        let b = event_target_checked(&ev);
                                        update_selected.run(Box::new(move |v| v.anti_spoof = b));
                                    }
                                />
                                "Live-capture check: reject screens, printouts and photos of photos"
                            </label>
                        })}
                        <div class="grid grid-cols-1 gap-3 sm:grid-cols-3">
                            <ConfidenceInput
                                label="Pass when sure of yes (%)"
                                value=card_pass
                                inherited=DEFAULT_PASS_CONFIDENCE
                                on_change=Callback::new(move |c| update_selected.run(Box::new(move |v| v.pass_confidence = c)))
                            />
                            <ConfidenceInput
                                label="Fail when sure of no (%)"
                                value=card_fail
                                inherited=DEFAULT_FAIL_CONFIDENCE
                                on_change=Callback::new(move |c| update_selected.run(Box::new(move |v| v.fail_confidence = c)))
                            />
                            <label class="field-label">
                                "Questions needed to pass"
                                <input form="studio-save"
                                    type="number"
                                    min="1" max=total step="1"
                                    inputmode="numeric"
                                    class="input font-mono"
                                    placeholder=format!("All ({total})")
                                    prop:value=min_pass.map(|n| n.to_string()).unwrap_or_default()
                                    on:input=move |ev| {
                                        let opt = event_target_value(&ev).trim().parse::<u16>().ok();
                                        update_selected.run(Box::new(move |v| v.min_checks_pass = opt));
                                    }
                                />
                            </label>
                        </div>

                        <div class="flex flex-wrap items-center justify-between gap-2">
                            <p class="field-label">"Questions"</p>
                            <button
                                type="button"
                                class="btn-ghost py-1 text-xs"
                                on:click=move |_| {
                                    update_selected.run(Box::new(|v| {
                                        let id = next_unique_id("check", v.checks.iter().map(|c| c.id.as_str()));
                                        v.checks.push(new_check(id));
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
                                        <div class="flex flex-wrap items-end justify-between gap-2">
                                            <label class="field-label">
                                                "Question ID"
                                                <input form="studio-save"
                                                    type="text"
                                                    class="input font-mono"
                                                    prop:value=chk.id
                                                    on:input=move |ev| {
                                                        let val = event_target_value(&ev);
                                                        update_check(qi, Box::new(move |c| c.id = val));
                                                    }
                                                />
                                            </label>
                                            <div class="flex items-center gap-3 text-xs">
                                                <label class="inline-flex items-center gap-1 text-slate-300 cursor-pointer">
                                                    <input form="studio-save"
                                                        type="checkbox"
                                                        prop:checked=chk.required
                                                        on:change=move |ev| {
                                                            let b = event_target_checked(&ev);
                                                            update_check(qi, Box::new(move |c| c.required = b));
                                                        }
                                                    />
                                                    "Must pass"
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
                                        <label class="field-label">
                                            "Question"
                                            <input form="studio-save"
                                                type="text"
                                                class="input"
                                                placeholder="Is a real public statue clearly visible in the photo?"
                                                prop:value=chk.question
                                                on:input=move |ev| {
                                                    let val = event_target_value(&ev);
                                                    update_check(qi, Box::new(move |c| c.question = val));
                                                }
                                            />
                                        </label>
                                        <div class="form-grid">
                                            <label class="field-label">
                                                "Yes means (optional)"
                                                <input form="studio-save"
                                                    type="text"
                                                    class="input"
                                                    placeholder="A physical statue in a public place."
                                                    prop:value=chk.yes_means.unwrap_or_default()
                                                    on:input=move |ev| {
                                                        let opt = optional_text(event_target_value(&ev));
                                                        update_check(qi, Box::new(move |c| c.yes_means = opt));
                                                    }
                                                />
                                            </label>
                                            <label class="field-label">
                                                "No means (optional)"
                                                <input form="studio-save"
                                                    type="text"
                                                    class="input"
                                                    placeholder="No statue, or one on a screen or printout."
                                                    prop:value=chk.no_means.unwrap_or_default()
                                                    on:input=move |ev| {
                                                        let opt = optional_text(event_target_value(&ev));
                                                        update_check(qi, Box::new(move |c| c.no_means = opt));
                                                    }
                                                />
                                            </label>
                                            <ConfidenceInput
                                                label="Pass when sure of yes (%)"
                                                value=chk.pass_confidence
                                                inherited=inherited_pass
                                                on_change=Callback::new(move |p| update_check(qi, Box::new(move |c| c.pass_confidence = p)))
                                            />
                                            <ConfidenceInput
                                                label="Fail when sure of no (%)"
                                                value=chk.fail_confidence
                                                inherited=inherited_fail
                                                on_change=Callback::new(move |p| update_check(qi, Box::new(move |c| c.fail_confidence = p)))
                                            />
                                        </div>
                                    </div>
                                }
                            })
                            .collect_view()}
                    </div>
                }
            })}

            // Choice rewards ([cards.verify.choice]): applied after the checks pass
            {show_choice.then(move || view! {
            <div class="divider pt-3 space-y-2.5">
                <div class="flex flex-wrap items-center justify-between gap-2">
                    <p class="field-label">"Choice rewards"</p>
                    {if choice.is_some() {
                        view! {
                            <div class="flex flex-wrap items-center gap-1.5">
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
                                    "Disable choice"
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
                                            min_confidence: None,
                                            options: vec![
                                                VerifyChoiceOption {
                                                    id: "gold".to_string(),
                                                    label: "Gold ($90)".to_string(),
                                                    criteria: "Exceeds all challenge criteria.".to_string(),
                                                    reject: false,
                                                    on_choose: vec![CardActionSpec::AddCash {
                                                        to: None,
                                                        delta: 90,
                                                        reason: Some("Gold tier reward".to_string()),
                                                    }],
                                                },
                                                VerifyChoiceOption {
                                                    id: "other".to_string(),
                                                    label: "Reject".to_string(),
                                                    criteria: "Anything else, or the challenge is not met.".to_string(),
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
                    let min_confidence = ch.min_confidence;
                    view! {
                        <div class="space-y-2.5">
                            <label class="field-label">
                                "Question"
                                <input form="studio-save"
                                    type="text"
                                    class="input"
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
                                <span class="field-hint">
                                    "Asked only once the questions above pass. Add a Reject option as a catch-all, because the AI always picks one."
                                </span>
                            </label>
                            {uses_ai.then(|| view! {
                                <ConfidenceInput
                                    label="Apply automatically when sure (%)"
                                    value=min_confidence
                                    inherited=DEFAULT_CHOICE_MIN_CONFIDENCE
                                    min=1
                                    on_change=Callback::new(move |m| {
                                        update_selected.run(Box::new(move |v| {
                                            if let Some(c) = v.choice.as_mut() {
                                                c.min_confidence = m;
                                            }
                                        }));
                                    })
                                />
                            })}

                            {ch.options
                                .into_iter()
                                .enumerate()
                                .map(|(oi, opt)| {
                                    view! {
                                        <div class="card-subtle p-3 space-y-2">
                                            <div class="form-grid items-end">
                                                <label class="field-label">
                                                    "Option ID"
                                                    <input form="studio-save"
                                                        type="text"
                                                        class="input font-mono"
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
                                                </label>
                                                <label class="field-label">
                                                    "Option name"
                                                    <input form="studio-save"
                                                        type="text"
                                                        placeholder="Label (e.g. Gold $90)"
                                                        class="input"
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
                                                </label>
                                                <label class="inline-flex items-center gap-1 text-xs text-rose-300 cursor-pointer">
                                                    <input form="studio-save"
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
                                                    class="btn-danger-ghost py-0.5 text-xs"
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
                                                    "Remove"
                                                </button>
                                            </div>
                                            <label class="field-label">
                                                "Decision criteria"
                                                <input form="studio-save"
                                                    type="text"
                                                    class="input"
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
                                            </label>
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
                                                    <div class="grid grid-cols-1 sm:grid-cols-2 gap-2 pt-1">
                                                        <label class="field-label">
                                                            "Cash reward ($)"
                                                            <input form="studio-save"
                                                                type="number"
                                                                class="input font-mono"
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
                                                                                        to: None,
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
                                                            "Time reward (seconds)"
                                                            <input form="studio-save"
                                                                type="number"
                                                                class="input font-mono"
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
                                                                                        to: None,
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
            })}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::test_card;
    use serde_json::json;

    #[test]
    fn map_indicator_mode_gates_by_card_capabilities() {
        let challenge = test_card(json!({ "kind": "challenge" }));
        assert_eq!(map_indicator_mode(&challenge), None);

        let plain_curse = test_card(json!({ "kind": "curse" }));
        assert_eq!(map_indicator_mode(&plain_curse), None);

        let echo = test_card(json!({
            "kind": "powerup",
            "effects": [{ "type": "sector" }]
        }));
        assert_eq!(map_indicator_mode(&echo), Some(MapIndicatorMode::TimedIntel));

        let radar = test_card(json!({
            "kind": "powerup",
            "verify": {
                "capture": "gps",
                "reviewer": "auto_gps",
                "share_evidence_with": "caster"
            }
        }));
        assert_eq!(map_indicator_mode(&radar), Some(MapIndicatorMode::TimedIntel));

        let target_spot = test_card(json!({
            "kind": "curse",
            "verify": {
                "capture": "gps",
                "reviewer": "auto_gps",
                "gps_rule": { "input": "spot", "radius_m": 30.0 }
            }
        }));
        assert_eq!(map_indicator_mode(&target_spot), Some(MapIndicatorMode::TargetSpotOnly));

        let legacy_set = test_card(json!({
            "kind": "curse",
            "map_indicator_secs": 120
        }));
        assert_eq!(map_indicator_mode(&legacy_set), Some(MapIndicatorMode::TimedIntel));

        let mut a = echo.clone();
        a.map_indicator_secs = Some(60);
        let mut b = echo;
        b.map_indicator_secs = Some(300);
        assert_eq!(form_shape(&a), form_shape(&b));
    }
}
