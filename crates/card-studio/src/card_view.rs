//! Reusable proportional `CardView` component and pack-local `@font-face` loader.
//!
//! Renders any `CardDef` + `CardTemplateDef` identically at any width (hand tray,
//! inspect modal, spectator feed, or Card Studio) using CSS `aspect-ratio`,
//! `container-type: size`, `%` text regions, and `cqh` font-size scaling.

use std::collections::BTreeMap;

use leptos::prelude::*;

use crate::card_drawing::{CardDrawing, DrawnOn, Tone};
use crate::schema::{
    is_builtin_font, is_valid_css_color, is_valid_css_font_style, is_valid_css_font_weight,
    is_valid_pack_id, parse_aspect_ratio, CardTemplateDef, CurseChannelDef, PackFontDef, TextAlign,
    TextOverflowMode, TextRegionDef, TextTransform, TextVAlign, DETAILS_LIST_REGION, DETAILS_READING_REGION,
};

/// Build the HTTP URL for a pack-relative asset path (e.g. `"assets/front_challenge.svg"`).
/// When `asset_base_url` is provided (e.g. for a snapshotted game), prefixes that base instead
/// of `/api/packs/{pack_id}/assets`.
pub fn resolve_asset_url(pack_id: &str, asset_rel: &str, asset_base_url: Option<&str>) -> String {
    let sub = asset_rel
        .trim()
        .trim_start_matches("./")
        .strip_prefix("assets/")
        .unwrap_or(asset_rel.trim());
    match asset_base_url {
        Some(base) if !base.trim().is_empty() => {
            format!("{}/{}", base.trim_end_matches('/'), sub)
        }
        _ => format!("/api/packs/{pack_id}/assets/{sub}"),
    }
}

/// Replace `{{var_name}}` placeholders with values from `vars` (leaving unknown tokens intact).
pub fn interpolate_vars(text: &str, vars: &BTreeMap<String, String>) -> String {
    if vars.is_empty() || !text.contains("{{") {
        return text.to_string();
    }
    let mut out = text.to_string();
    for (k, v) in vars {
        let token = format!("{{{{{k}}}}}");
        if out.contains(&token) {
            out = out.replace(&token, v);
        }
    }
    out
}

/// Sanitize a CSS identifier segment (used for scoped `@font-face` family names).
fn safe_css_ident(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect()
}

/// Sanitize a simple CSS value (letter-spacing, shadow) against injection tokens.
fn safe_css_val(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains(';')
        || trimmed.contains('}')
        || trimmed.contains('{')
        || trimmed.contains('<')
        || trimmed.contains('>')
        || trimmed.to_ascii_lowercase().contains("url(")
        || trimmed.to_ascii_lowercase().contains("expression(")
    {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

/// Strict whitelist wrapper for CSS colors used in inline styles.
pub fn safe_css_color(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if is_valid_css_color(trimmed) {
        trimmed.to_string()
    } else {
        fallback.to_string()
    }
}

fn safe_css_weight(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if is_valid_css_font_weight(trimmed) {
        trimmed.to_string()
    } else {
        fallback.to_string()
    }
}

fn safe_css_font_style(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if is_valid_css_font_style(trimmed) {
        trimmed.to_string()
    } else {
        fallback.to_string()
    }
}

/// Resolve a region's `font` hint into a CSS `font-family` value.
pub fn resolve_font_family(
    pack_id: &str,
    font_key: &str,
    fonts: &BTreeMap<String, PackFontDef>,
) -> String {
    match font_key {
        "sans" => "ui-sans-serif, system-ui, -apple-system, sans-serif".to_string(),
        "serif" => "ui-serif, Georgia, Cambria, serif".to_string(),
        "mono" => "ui-monospace, SFMono-Regular, Menlo, Monaco, monospace".to_string(),
        other if fonts.contains_key(other) => {
            let pid = safe_css_ident(pack_id);
            let fkey = safe_css_ident(other);
            format!("\"pack-{pid}-{fkey}\", ui-sans-serif, system-ui, sans-serif")
        }
        _ => "ui-sans-serif, system-ui, -apple-system, sans-serif".to_string(),
    }
}

/// `--{region}-font` and `--{region}-color` custom properties for UI drawn over a
/// card's print, such as the checkpoint list that stands in for the body, so it
/// keeps the pack's typography and stays legible on light and dark cards.
pub fn region_font_vars(
    pack_id: &str,
    template: &CardTemplateDef,
    fonts: &BTreeMap<String, PackFontDef>,
) -> String {
    template
        .regions
        .iter()
        .map(|(key, reg)| {
            let key = safe_css_ident(key);
            format!(
                "--{key}-font: {}; --{key}-color: {};",
                resolve_font_family(pack_id, &reg.font, fonts),
                safe_css_val(&reg.color, "#f8fafc")
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn font_format_hint(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".woff2") {
        "woff2"
    } else if lower.ends_with(".woff") {
        "woff"
    } else if lower.ends_with(".otf") {
        "opentype"
    } else {
        "truetype"
    }
}

/// Generate scoped `@font-face` rules for all custom fonts declared in a pack's `[fonts]`.
pub fn build_pack_fonts_css(
    pack_id: &str,
    fonts: &BTreeMap<String, PackFontDef>,
    asset_base_url: Option<&str>,
) -> String {
    if fonts.is_empty() || !is_valid_pack_id(pack_id) {
        return String::new();
    }
    let pid = safe_css_ident(pack_id);
    let mut css = String::new();
    for (key, def) in fonts {
        if is_builtin_font(key) {
            continue;
        }
        let fkey = safe_css_ident(key);
        if fkey.is_empty() {
            continue;
        }
        let url = resolve_asset_url(pack_id, &def.file, asset_base_url);
        if url.contains('"')
            || url.contains('\'')
            || url.contains(')')
            || url.contains('\n')
            || url.contains('<')
            || url.contains('>')
        {
            continue;
        }
        let fmt = font_format_hint(&def.file);
        let weight = safe_css_weight(&def.weight, "400");
        let style = safe_css_font_style(&def.style, "normal");
        css.push_str(&format!(
            "@font-face {{ font-family: \"pack-{pid}-{fkey}\"; src: url(\"{url}\") format(\"{fmt}\"); font-weight: {weight}; font-style: {style}; font-display: swap; }}\n"
        ));
    }
    css
}

/// Heuristic font-size shrink calculation for `overflow = "shrink"` regions.
/// Runs identically on SSR and WASM without DOM layout thrashing: estimates how many
/// characters comfortably fit inside `(w%, h%)` at `size_cqh` and smoothly scales
/// down toward `min_size_cqh` when text is longer.
pub fn effective_font_size_cqh(region: &TextRegionDef, text: &str, aspect_w_over_h: f32) -> f32 {
    if region.overflow != TextOverflowMode::Shrink || text.is_empty() {
        return region.size_cqh;
    }
    let region_w_in_h = (region.w / 100.0) * aspect_w_over_h * 100.0; // in cqh units
    let region_h_in_h = region.h; // already in cqh units
    let line_h = region.line_height.max(1.0);
    // In em: a monospaced font's letters are all this wide, other fonts' average less.
    let letter_w = if region.font.contains("mono") { 0.6 } else { 0.56 };

    let mut size = region.size_cqh;
    let floor = region.min_size_cqh.min(size).max(1.0);
    // Step down smoothly if estimated wrapped lines exceed region height
    for _ in 0..16 {
        let columns = (region_w_in_h / (size * letter_w)) as usize;
        let needed_h = wrapped_line_count(text, columns) as f32 * size * line_h;
        if needed_h <= region_h_in_h * 0.96 || size <= floor {
            break;
        }
        size = (size * 0.92).max(floor);
    }
    size
}

/// How many lines `text` takes with room for `columns` letters on each, keeping
/// words whole where they fit.
fn wrapped_line_count(text: &str, columns: usize) -> usize {
    let columns = columns.max(1);
    let lines = text.lines().map(|line| {
        let (mut lines, mut used) = (1, 0);
        for word in line.split_whitespace().map(|w| w.chars().count()) {
            if used > 0 && used + 1 + word <= columns {
                used += 1 + word;
                continue;
            }
            if used > 0 {
                lines += 1;
            }
            // A word longer than a line breaks.
            lines += word.saturating_sub(1) / columns;
            used = (word.max(1) - 1) % columns + 1;
        }
        lines
    });
    lines.sum::<usize>().max(1)
}

/// Injects scoped `@font-face` rules for a pack's custom bundled fonts.
#[component]
pub fn PackFontsStyle(
    pack_id: String,
    fonts: BTreeMap<String, PackFontDef>,
    #[prop(optional)] asset_base_url: Option<String>,
) -> impl IntoView {
    let css = build_pack_fonts_css(&pack_id, &fonts, asset_base_url.as_deref());
    (!css.is_empty()).then(move || view! { <style>{css}</style> })
}

fn region_text_for_card(
    region_key: &str,
    card: &crate::card_table::PlayerCard,
    channel: Option<&CurseChannelDef>,
    vars: &BTreeMap<String, String>,
) -> String {
    let raw = match region_key {
        "category" => card.category.clone(),
        "title" => card.title.clone(),
        "body" => card.body.clone(),
        "badge" => card.badge.clone().unwrap_or_default(),
        "channel" => channel.map(|c| c.name.clone()).unwrap_or_default(),
        "rarity" => card.rarity.map(|r| format!("R{r}")).unwrap_or_default(),
        _ => String::new(),
    };
    interpolate_vars(&raw, vars)
}

fn build_region_style(
    pack_id: &str,
    reg: &TextRegionDef,
    text: &str,
    aspect_w_over_h: f32,
    fonts: &BTreeMap<String, PackFontDef>,
) -> String {
    let font_family = resolve_font_family(pack_id, &reg.font, fonts);
    let font_size = effective_font_size_cqh(reg, text, aspect_w_over_h);
    let align_css = match reg.align {
        TextAlign::Left => "left",
        TextAlign::Center => "center",
        TextAlign::Right => "right",
    };
    let justify_css = match reg.valign {
        TextVAlign::Top => "flex-start",
        TextVAlign::Middle => "center",
        TextVAlign::Bottom => "flex-end",
    };
    let transform_css = match reg.transform {
        TextTransform::None => "none",
        TextTransform::Uppercase => "uppercase",
        TextTransform::Lowercase => "lowercase",
        TextTransform::Capitalize => "capitalize",
    };
    let overflow_css = match reg.overflow {
        TextOverflowMode::Shrink => "overflow: hidden;",
        TextOverflowMode::Scroll => "overflow-y: auto; overflow-x: hidden;",
        TextOverflowMode::Ellipsis => {
            "overflow: hidden; text-overflow: ellipsis; white-space: nowrap;"
        }
    };
    let color = safe_css_val(&reg.color, "#f8fafc");
    let letter_spacing = safe_css_val(&reg.letter_spacing, "normal");
    let font_style = if reg.italic { "italic" } else { "normal" };
    let shadow_css = reg
        .shadow
        .as_deref()
        .map(|s| format!("text-shadow: {};", safe_css_val(s, "none")))
        .unwrap_or_default();

    format!(
        "position: absolute; left: {:.2}%; top: {:.2}%; width: {:.2}%; height: {:.2}%; \
         display: flex; flex-direction: column; justify-content: {justify_css}; \
         font-family: {font_family}; font-size: {font_size:.2}cqh; font-weight: {}; \
         font-style: {font_style}; text-align: {align_css}; text-transform: {transform_css}; \
         line-height: {:.2}; letter-spacing: {letter_spacing}; color: {color}; \
         {shadow_css} {overflow_css} word-break: break-word; box-sizing: border-box;",
        reg.x, reg.y, reg.w, reg.h, reg.weight, reg.line_height
    )
}

/// The channel name carries the meaning. Unknown pack icon keys keep the colour dot.
#[component]
fn ChannelIcon(icon: Option<String>, color: String) -> impl IntoView {
    let path = match icon.as_deref() {
        Some("box") => "M12 2 3 7v10l9 5 9-5V7ZM3 7l9 5 9-5M12 12v10",
        Some("camera") => "M3 6h4l2-3h6l2 3h4v14H3ZM16 13a4 4 0 1 1-8 0 4 4 0 1 1 8 0",
        Some("bolt") => "M14 2 4 14h7l-1 8 10-12h-7Z",
        _ => {
            return view! {
                <span class="rounded-full shrink-0"
                    style=format!("width: 1.4cqh; height: 1.4cqh; background-color: {color};")
                ></span>
            }
            .into_any()
        }
    };
    view! {
        <svg aria-hidden="true" class="shrink-0" viewBox="0 0 24 24"
            style="width: 2.6cqh; height: 2.6cqh;" fill="none"
            stroke=color stroke-width="2.25" stroke-linejoin="round">
            <path d=path />
        </svg>
    }
    .into_any()
}

/// What the checkpoint list adds to its region's style. The region's
/// alignment places the list as a block, and the list always scrolls; `safe`
/// keeps the top of a long list reachable when it's centred or at the bottom.
fn list_region_style(reg: &TextRegionDef) -> String {
    let across = match reg.align {
        TextAlign::Left => "flex-start",
        TextAlign::Center => "center",
        TextAlign::Right => "flex-end",
    };
    let down = match reg.valign {
        TextVAlign::Top => "flex-start",
        TextVAlign::Middle => "center",
        TextVAlign::Bottom => "flex-end",
    };
    format!(
        " align-items: {across}; justify-content: safe {down}; overflow-x: hidden; \
         overflow-y: auto; overscroll-behavior: contain;"
    )
}

/// One text region of a card face, outlined and labelled as a Studio guide.
#[component]
fn RegionBox(
    region: String,
    style: String,
    guides: bool,
    selected: Option<Signal<Option<String>>>,
    /// Baked into the art: drawn only as a guide.
    #[prop(optional)]
    hidden: bool,
    #[prop(optional)] class: &'static str,
    children: Children,
) -> impl IntoView {
    let label = if hidden { format!("{region} (hidden)") } else { region.clone() };
    let key = region.clone();
    let guide = move || {
        if !guides {
            ""
        } else if selected.and_then(|s| s.get()).as_deref() == Some(key.as_str()) {
            "ring-2 ring-cyan-400 bg-cyan-400/15 rounded"
        } else {
            "outline outline-1 outline-dashed outline-cyan-400/60 rounded"
        }
    };
    view! {
        <div style=style data-region=region class=move || format!("{class} {}", guide())>
            {guides.then(|| view! {
                <span class="pointer-events-none absolute top-0 left-0 rounded-br bg-cyan-950/90 px-1 font-mono text-cyan-300"
                    style="font-size: 1.7cqh; line-height: 1.2;">
                    {label}
                </span>
            })}
            {children()}
        </div>
    }
}

/// A [`CardDrawing`] over the front: the card's art behind, its title, and the
/// drawing in ink that suits the art under it.
#[component]
fn DrawingLayer(
    drawing: CardDrawing,
    /// The art behind the drawing.
    image: String,
    /// The art is the card's front rather than a face drawn to be written on,
    /// so the drawing goes on a sheet over it, under the card's title.
    title: Option<String>,
    /// The details face's own print, such as its title.
    print: AnyView,
    /// The drawing's place, in percent of the card.
    region: [f64; 4],
    region_style: String,
    ink: String,
    /// The card's title font, for the answer in large type.
    title_font: String,
    aspect_w_over_h: f32,
) -> impl IntoView {
    let CardDrawing { shown, content } = drawing;
    let first = Tone::suiting(&ink);
    let tone = RwSignal::new(first.unwrap_or_default());
    let art = NodeRef::<leptos::html::Img>::new();
    #[cfg(feature = "hydrate")]
    let judge = move || {
        if let Some(img) = art.get_untracked().filter(|img| img.complete()) {
            let sampled = crate::card_drawing::sample_tone(&img, region, f64::from(aspect_w_over_h));
            if let Some(sampled) = sampled.filter(|s| *s != tone.get_untracked()) {
                tone.set(sampled);
            }
        }
    };
    #[cfg(not(feature = "hydrate"))]
    let judge = move || {
        let _ = (region, aspect_w_over_h);
    };
    // It may already have loaded, as a card's front has.
    Effect::new(move |_| {
        art.track();
        judge();
    });
    // The pack's own ink, where it was chosen for a background like this.
    let style = move || {
        let ink = if first == Some(tone.get()) { format!("--ink: {ink};") } else { String::new() };
        format!("--title-font: {title_font}; {ink}")
    };
    let opened = Memo::new(move |was: Option<&bool>| shown.get() || was.copied().unwrap_or(false));
    let sheet = title.is_some();
    view! {
        <div class="card-details card-reading" class:shown=shown class:on-sheet=sheet
            data-tone=move || tone.get().key() style=style inert=move || !shown.get()
            aria-hidden=move || (!shown.get()).to_string()>
            <img src=image alt="" node_ref=art on:load=move |_| judge()
                class="absolute inset-0 h-full w-full object-cover pointer-events-none select-none" />
            {print}
            <div class="reading" style=region_style>
                {title.map(|t| view! { <p class="reading-title">{t}</p> })}
                <leptos::context::Provider value=DrawnOn { tone: tone.into(), shown }>
                    {move || opened.get().then(|| content.run())}
                </leptos::context::Provider>
            </div>
        </div>
    }
}

/// A card with no art of its own: a drawing under `title` on a plain dark card.
#[component]
pub fn BlankCard(title: String, content: ViewFn) -> impl IntoView {
    let on = DrawnOn {
        tone: Signal::stored(Tone::Dark),
        shown: Signal::stored(true),
    };
    view! {
        <div class="game-card-stage" style="aspect-ratio: 5 / 7;">
            <div class="game-card-face bg-slate-900">
                <div class="card-details card-reading on-sheet shown" data-tone=Tone::Dark.key()>
                    <div class="reading" style="position: absolute; inset: 8%; font-size: 3cqh;">
                        <p class="reading-title">{title}</p>
                        <leptos::context::Provider value=on>{content.run()}</leptos::context::Provider>
                    </div>
                </div>
            </div>
        </div>
    }
}

/// Reusable proportional game card renderer (front + back 3D flip).
#[component]
pub fn CardView(
    pack_id: String,
    #[prop(into)] card: crate::card_table::PlayerCard,
    template: CardTemplateDef,
    #[prop(optional)] fonts: BTreeMap<String, PackFontDef>,
    #[prop(default = None)] channel: Option<CurseChannelDef>,
    #[prop(optional)] resolved_vars: BTreeMap<String, String>,
    #[prop(default = None)] asset_base_url: Option<String>,
    /// Optional controlled flip state (`true` = show card back).
    #[prop(default = None)]
    show_back: Option<Signal<bool>>,
    /// When `true`, clicking/tapping the card toggles front/back locally.
    #[prop(optional)]
    interactive_flip: bool,
    /// Card Studio overlay: show dashed `%` region bounding boxes & labels.
    #[prop(optional)]
    show_region_guides: bool,
    /// Card Studio overlay: highlight one region key.
    #[prop(default = None)]
    selected_region: Option<Signal<Option<String>>>,
    /// Show the template's details face over the front, if it has one.
    #[prop(default = None)]
    show_details: Option<Signal<bool>>,
    /// What fills the details face's checkpoint region.
    #[prop(default = None)]
    details_content: Option<ViewFn>,
    /// What the card tells its team, drawn over its art.
    #[prop(default = None)]
    drawing: Option<CardDrawing>,
) -> impl IntoView {
    let local_flipped = RwSignal::new(false);
    let is_flipped = move || {
        show_back
            .map(|sig| sig.get())
            .unwrap_or_else(|| local_flipped.get())
    };

    let (aspect_w, aspect_h) = parse_aspect_ratio(&template.aspect_ratio).unwrap_or((5.0, 7.0));
    let aspect_w_over_h = aspect_w / aspect_h;
    let stage_style = format!("aspect-ratio: {aspect_w} / {aspect_h};");

    let front_asset = card.front_image.as_deref().unwrap_or(&template.front_image);
    let back_asset = card.back_image.as_deref().unwrap_or(&template.back_image);
    let front_url = resolve_asset_url(&pack_id, front_asset, asset_base_url.as_deref());
    let back_url = resolve_asset_url(&pack_id, back_asset, asset_base_url.as_deref());

    let is_hidden = |key: &str| card.hide_regions.iter().any(|k| k == key);
    let has_explicit_channel_region = template.regions.contains_key("channel");
    let floating_channel = if has_explicit_channel_region || is_hidden("channel") {
        None
    } else {
        channel.clone()
    };

    // Regions in `hide_regions` are baked into the art: not drawn (except as a
    // Studio guide), but their text is kept for screen readers.
    let mut baked_text: Vec<String> = Vec::new();
    let rendered_regions: Vec<(String, String, String, bool)> = template
        .regions
        .iter()
        .filter_map(|(key, reg)| {
            let text = region_text_for_card(key, &card, channel.as_ref(), &resolved_vars);
            let hidden = is_hidden(key);
            if hidden && !text.trim().is_empty() {
                baked_text.push(text.clone());
            }
            if hidden && !show_region_guides {
                return None;
            }
            let style = build_region_style(&pack_id, reg, &text, aspect_w_over_h, &fonts);
            Some((key.clone(), style, text, hidden))
        })
        .collect();
    let baked_text = (!baked_text.is_empty()).then(|| baked_text.join(". "));

    // The details face crossfades in over the front: its own art and regions,
    // with the checkpoint list in its list region.
    let details_layer = template.details.as_ref().map(|details| {
        let url = resolve_asset_url(&pack_id, &details.image, asset_base_url.as_deref());
        let shown = move || show_details.is_some_and(|s| s.get());
        let regions = details
            .regions
            .iter()
            .map(|(key, reg)| {
                if key == DETAILS_READING_REGION && !show_region_guides {
                    ().into_any()
                } else if key == DETAILS_LIST_REGION {
                    let mut style = build_region_style(&pack_id, reg, "", aspect_w_over_h, &fonts);
                    style.push_str(&list_region_style(reg));
                    let content = details_content.as_ref().map(ViewFn::run);
                    view! {
                        <RegionBox region=key.clone() style=style guides=show_region_guides
                            selected=selected_region class="details-list">
                            {content}
                        </RegionBox>
                    }
                    .into_any()
                } else {
                    let text = region_text_for_card(key, &card, channel.as_ref(), &resolved_vars);
                    let style = build_region_style(&pack_id, reg, &text, aspect_w_over_h, &fonts);
                    view! {
                        <RegionBox region=key.clone() style=style guides=show_region_guides
                            selected=selected_region>
                            <span class="w-full">{text}</span>
                        </RegionBox>
                    }
                    .into_any()
                }
            })
            .collect_view();
        view! {
            <div class="card-details" class:shown=shown inert=move || !shown()
                aria-hidden=move || (!shown()).to_string()>
                <img src=url alt="" class="absolute inset-0 h-full w-full object-cover pointer-events-none select-none" />
                {regions}
            </div>
        }
    });

    let drawing_layer = drawing.map(|drawing| {
        let region = template.reading_region();
        let ink = safe_css_color(&region.color, "");
        let region = TextRegionDef { color: "var(--ink)".into(), ..region };
        let details = template.details.as_ref();
        let image = details.map_or(front_asset, |d| d.image.as_str());
        let title_font = details
            .and_then(|d| d.regions.get("title"))
            .or_else(|| template.regions.get("title"))
            .map_or("inherit".into(), |t| resolve_font_family(&pack_id, &t.font, &fonts));
        // The details face's own print; without one the sheet has the title.
        let print = details
            .into_iter()
            .flat_map(|d| &d.regions)
            .filter(|(key, _)| !matches!(key.as_str(), DETAILS_LIST_REGION | DETAILS_READING_REGION))
            .map(|(key, reg)| {
                let text = region_text_for_card(key, &card, channel.as_ref(), &resolved_vars);
                let style = build_region_style(&pack_id, reg, &text, aspect_w_over_h, &fonts);
                view! { <div style=style data-region=key.clone()><span class="w-full">{text}</span></div> }
            })
            .collect_view()
            .into_any();
        view! {
            <DrawingLayer drawing=drawing print=print
                image=resolve_asset_url(&pack_id, image, asset_base_url.as_deref())
                title=details.is_none().then(|| card.title.clone())
                region=[region.x, region.y, region.w, region.h].map(f64::from)
                region_style=build_region_style(&pack_id, &region, "", aspect_w_over_h, &fonts)
                ink=ink title_font=title_font
                aspect_w_over_h=aspect_w_over_h />
        }
    });

    let can_flip = interactive_flip && show_back.is_none();
    let flip_label = format!("Flip {}", card.title);

    view! {
        <div class="game-card-stage select-none" style=stage_style>
            {can_flip.then(|| view! {
                <button
                    type="button"
                    class="absolute inset-0 z-10 cursor-pointer rounded-xl focus-visible:ring-2 focus-visible:ring-cyan-400"
                    aria-label=flip_label
                    aria-pressed=move || local_flipped.get().to_string()
                    title="Flip card"
                    on:click=move |_| local_flipped.update(|f| *f = !*f)
                ></button>
            })}
            <div class=move || {
                if is_flipped() {
                    "game-card-flip is-flipped"
                } else {
                    "game-card-flip"
                }
            }>
                // Front face
                <div class="game-card-face bg-slate-950" aria-hidden=move || is_flipped().to_string()>
                    <img
                        src=front_url
                        alt=card.title.clone()
                        class="absolute inset-0 h-full w-full object-cover pointer-events-none select-none"
                    />

                    {rendered_regions
                        .into_iter()
                        .map(|(region, style, text, hidden)| view! {
                            <RegionBox region=region style=style guides=show_region_guides
                                selected=selected_region hidden=hidden>
                                <span class="w-full">{(!hidden).then_some(text)}</span>
                            </RegionBox>
                        })
                        .collect_view()}

                    {baked_text.map(|t| view! { <span class="sr-only">{t}</span> })}
                    {details_layer}
                    {drawing_layer}

                    // Friendly Curse Channel chip (shown bottom-left when template has no custom `channel` region)
                    {floating_channel.map(|ch| {
                        let color = safe_css_color(&ch.color, "#ef4444");
                        let chip_style = format!(
                            "left: 9%; bottom: 7.5%; gap: 1.2cqh; padding: 0.7cqh 1.8cqh; font-size: 2.1cqh; line-height: 1.1; border-color: {color}66;"
                        );
                        view! {
                            <div
                                class="channel-chip pointer-events-none absolute inline-flex max-w-[47%] items-center rounded-full border border-slate-700/80 bg-slate-950/85 font-semibold text-slate-100 backdrop-blur-sm"
                                style=chip_style
                            >
                                <ChannelIcon icon=ch.icon color=color />
                                <span class="truncate">{ch.name}</span>
                            </div>
                        }
                    })}
                </div>

                // Back face
                <div class="game-card-face game-card-back bg-slate-950" aria-hidden=move || (!is_flipped()).to_string()>
                    <img
                        src=back_url
                        alt="Card back"
                        class="absolute inset-0 h-full w-full object-cover pointer-events-none select-none"
                    />
                </div>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "ssr")]
    #[test]
    fn channel_icons_use_builtin_shapes_and_fall_back_to_the_colour_dot() {
        let render = |icon: Option<&str>| {
            view! { <ChannelIcon icon=icon.map(str::to_owned) color="#ef4444".to_owned() /> }
                .to_html()
        };
        for key in ["box", "camera", "bolt"] {
            let html = render(Some(key));
            assert!(html.contains("<svg") && html.contains("stroke=\"#ef4444\""));
        }
        for key in [None, Some("custom")] {
            assert!(render(key).contains("background-color: #ef4444"));
        }
    }

    #[test]
    fn interpolates_vars_and_resolves_asset_urls() {
        let mut vars = BTreeMap::new();
        vars.insert("item".to_string(), "red postbox".to_string());
        vars.insert("current_time".to_string(), "14:35".to_string());

        let out = interpolate_vars(
            "Find a {{item}} near a clock showing {{current_time}} ({{unknown}}).",
            &vars,
        );
        assert_eq!(
            out,
            "Find a red postbox near a clock showing 14:35 ({{unknown}})."
        );

        assert_eq!(
            resolve_asset_url("starter-pack", "assets/front_curse.svg", None),
            "/api/packs/starter-pack/assets/front_curse.svg"
        );
        assert_eq!(
            resolve_asset_url(
                "starter-pack",
                "assets/fonts/Cinzel.woff2",
                Some("/api/games/7/pack-assets")
            ),
            "/api/games/7/pack-assets/fonts/Cinzel.woff2"
        );
    }

    #[test]
    fn builds_safe_font_face_css_and_shrinks_long_text() {
        let mut fonts = BTreeMap::new();
        fonts.insert(
            "display".to_string(),
            PackFontDef {
                file: "assets/fonts/Cinzel-Bold.woff2".to_string(),
                weight: "700".to_string(),
                style: "normal".to_string(),
            },
        );
        let css = build_pack_fonts_css("melbourne-base", &fonts, None);
        assert!(css.contains("font-family: \"pack-melbourne-base-display\""));
        assert!(css.contains("/api/packs/melbourne-base/assets/fonts/Cinzel-Bold.woff2"));
        assert!(css.contains("format(\"woff2\")"));

        let reg = TextRegionDef {
            x: 10.0,
            y: 30.0,
            w: 80.0,
            h: 20.0,
            font: "sans".to_string(),
            size_cqh: 4.5,
            min_size_cqh: 2.0,
            weight: 400,
            italic: false,
            align: TextAlign::Left,
            valign: TextVAlign::Top,
            transform: TextTransform::None,
            line_height: 1.35,
            letter_spacing: "normal".to_string(),
            color: "#f8fafc".to_string(),
            shadow: None,
            overflow: TextOverflowMode::Shrink,
        };
        let short_sz = effective_font_size_cqh(&reg, "Short text", 5.0 / 7.0);
        let long_sz = effective_font_size_cqh(
            &reg,
            "This is a much longer challenge description with lots of detailed instructions so it must shrink smoothly inside the body region without overflowing.",
            5.0 / 7.0,
        );
        assert_eq!(short_sz, 4.5);
        assert!(long_sz < short_sz);
        assert!(long_sz >= 2.0);
    }

    #[test]
    fn lines_are_counted_with_words_kept_whole() {
        assert_eq!(wrapped_line_count("one two three", 7), 2);
        assert_eq!(wrapped_line_count("one two three", 6), 3);
        assert_eq!(wrapped_line_count("one\n\ntwo", 20), 3);
        assert_eq!(wrapped_line_count("unbreakable", 4), 3);
        assert_eq!(wrapped_line_count("", 4), 1);
    }

    #[cfg(feature = "ssr")]
    #[test]
    fn every_cairns_card_fits_its_text() {
        let pack: crate::schema::PackManifest = toml::from_str(include_str!("../../../packs/cairns-city/pack.toml")).unwrap();
        let cards: toml::Value = toml::from_str(include_str!("../../../packs/cairns-city/cards.toml")).unwrap();
        for card in cards["cards"].as_array().unwrap() {
            let (title, body) = (&card["title"], card["body"].as_str().unwrap());
            let region = &pack.templates[card["template"].as_str().unwrap()].regions["body"];
            let size = effective_font_size_cqh(region, body, 5.0 / 7.0);
            let letter_w = if region.font.contains("mono") { 0.6 } else { 0.56 };
            let columns = (region.w * 5.0 / 7.0 / (size * letter_w)) as usize;
            let fills = wrapped_line_count(body, columns) as f32 * size * region.line_height;
            assert!(fills <= region.h, "{title}: {fills} of {}", region.h);
        }
    }
}
