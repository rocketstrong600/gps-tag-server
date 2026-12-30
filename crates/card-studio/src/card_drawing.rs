//! What a card tells its team, drawn on the card itself: a compass, a ring
//! around you, a scale from really cold to on fire. [`CardView`](crate::card_view::CardView)
//! puts a drawing over the card's art and says through [`DrawnOn`] whether the
//! art behind it is light or dark, so every drawing keeps its contrast on any
//! pack's cards. The host supplies the drawing, so maps and photos from the
//! game sit in the same place as the shapes here.
//!
//! The shapes take their colours from custom properties the drawing's layer
//! sets by tone (`style/card-reading.css`). The caption speaks for the
//! drawing, except for the temperature scale which names its lit level.
use flow::gps::{turn_deg, FACING_DEG};
use leptos::prelude::*;
use proof::decision::CheckOutcome;

use crate::card_table::Heat;

/// Whether the art behind a drawing is light, which wants dark ink, or dark.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Tone {
    Light,
    #[default]
    Dark,
}

/// Black and white text are equally readable on a background this bright
/// (relative luminance, WCAG 2), so dark ink suits anything brighter.
const EVEN_LUMINANCE: f64 = 0.179;

/// The colour behind a card's art, where the art is transparent (slate-950).
const BEHIND: [f64; 3] = [2., 6., 23.];

fn luminance(rgb: [f64; 3]) -> f64 {
    let linear = rgb.map(|c| {
        let c = c / 255.;
        match c <= 0.04045 {
            true => c / 12.92,
            false => ((c + 0.055) / 1.055).powf(2.4),
        }
    });
    0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2]
}

impl Tone {
    pub fn key(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    fn behind(luminance: f64) -> Self {
        match luminance > EVEN_LUMINANCE {
            true => Self::Light,
            false => Self::Dark,
        }
    }

    /// The background `ink` was chosen for: the first guess, from the colour
    /// the pack prints in, until the art itself has loaded. `None` for a
    /// colour given by name, other than black and white.
    pub fn suiting(ink: &str) -> Option<Self> {
        let ink = ink.trim();
        let rgb = match ink.strip_prefix('#') {
            Some(hex) if hex.is_ascii() && matches!(hex.len(), 3 | 4) => {
                let digit = |i: usize| u8::from_str_radix(&hex[i..=i], 16).ok().map(|v| f64::from(v * 17));
                [digit(0)?, digit(1)?, digit(2)?]
            }
            Some(hex) if hex.is_ascii() && matches!(hex.len(), 6 | 8) => {
                let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok().map(f64::from);
                [byte(0)?, byte(2)?, byte(4)?]
            }
            Some(_) => return None,
            None if ink.eq_ignore_ascii_case("black") => [0.; 3],
            None if ink.eq_ignore_ascii_case("white") => [255.; 3],
            None => return None,
        };
        Some(match Self::behind(luminance(rgb)) {
            Self::Light => Self::Dark,
            Self::Dark => Self::Light,
        })
    }

    /// The tone of the art itself, from the RGBA pixels behind the drawing.
    pub fn of_pixels(rgba: &[u8]) -> Option<Self> {
        let count = rgba.len() / 4;
        let total: f64 = rgba
            .chunks_exact(4)
            .map(|p| {
                let alpha = f64::from(p[3]) / 255.;
                let over = |i: usize| f64::from(p[i]) * alpha + BEHIND[i] * (1. - alpha);
                luminance([over(0), over(1), over(2)])
            })
            .sum();
        (count > 0).then(|| Self::behind(total / count as f64))
    }
}

/// The tone of `img` under `region` (left, top, width and height in percent
/// of the card), or `None` when the browser can't say. The card is redrawn
/// 48 pixels wide, which is plenty to average.
#[cfg(feature = "hydrate")]
pub(crate) fn sample_tone(img: &web_sys::HtmlImageElement, region: [f64; 4], aspect_w_over_h: f64) -> Option<Tone> {
    use wasm_bindgen::JsCast;
    let (w, h) = (48., (48. / aspect_w_over_h).round());
    let canvas: web_sys::HtmlCanvasElement = web_sys::window()?.document()?.create_element("canvas").ok()?.dyn_into().ok()?;
    canvas.set_width(w as u32);
    canvas.set_height(h as u32);
    let ctx: web_sys::CanvasRenderingContext2d = canvas.get_context("2d").ok()??.dyn_into().ok()?;
    // Cover the card as the page does. An SVG with no size of its own fills it.
    let (nw, nh) = (f64::from(img.natural_width()), f64::from(img.natural_height()));
    let scale = if nw > 0. && nh > 0. { (w / nw).max(h / nh) } else { 0. };
    let (dw, dh) = if scale > 0. { (nw * scale, nh * scale) } else { (w, h) };
    ctx.draw_image_with_html_image_element_and_dw_and_dh(img, (w - dw) / 2., (h - dh) / 2., dw, dh)
        .ok()?;
    let [x, y, rw, rh] = region;
    let at = |v: f64, of: f64| (v / 100. * of).round().clamp(0., of - 1.);
    let size = |v: f64, of: f64| (v / 100. * of).round().clamp(1., of);
    let pixels = ctx.get_image_data(at(x, w), at(y, h), size(rw, w), size(rh, h)).ok()?;
    Tone::of_pixels(&pixels.data())
}

/// Something drawn over a card's art, which the card turns to while `shown`.
#[derive(Clone)]
pub struct CardDrawing {
    pub shown: Signal<bool>,
    /// Built the first time it's shown, so a map or a photo loads only then.
    pub content: ViewFn,
}

/// The card a drawing is on, from context inside the drawing.
#[derive(Clone, Copy)]
pub struct DrawnOn {
    pub tone: Signal<Tone>,
    /// The drawing is what the card shows now. One that needs the phone's
    /// compass or location only asks while it is.
    pub shown: Signal<bool>,
}

/// A drawing with its answer in words under it. `art` fills the space the
/// words leave.
#[component]
pub fn Reading(
    #[prop(optional, into)] art: ViewFn,
    /// The answer in a word or two, above the drawing.
    #[prop(optional, into)]
    headline: Signal<String>,
    #[prop(into)] text: Signal<String>,
    /// More under the words, such as a button.
    #[prop(optional, into)]
    extra: ViewFn,
) -> impl IntoView {
    view! {
        <p class="reading-headline" hidden=move || headline.with(String::is_empty)>{headline}</p>
        <div class="reading-art">{art.run()}</div>
        <p class="reading-text" hidden=move || text.with(String::is_empty)>{text}</p>
        {extra.run()}
    }
}

/// A compass dial whose needle points at `bearing`, in degrees from true
/// north. `heading` is the way the phone points: the dial turns under the mark
/// at the top so the needle points at the place itself. Without a heading,
/// north stays at the top.
///
/// Give a heading that isn't wrapped at 360 (see
/// [`follow_heading`](flow::gps::follow_heading)), or the dial spins the long
/// way round as it passes north.
#[component]
pub fn CompassDial(
    #[prop(into)] bearing: Signal<Option<f64>>,
    #[prop(optional, into)] heading: Signal<Option<f64>>,
) -> impl IntoView {
    // The needle takes the short way to a new bearing as well.
    let needle = Memo::new(move |last: Option<&Option<f64>>| {
        let next = bearing.get()?;
        Some(flow::gps::follow_heading(last.copied().flatten(), next, 1.))
    });
    let facing = Memo::new(move |_| match (heading.get(), bearing.get()) {
        (Some(heading), Some(bearing)) => turn_deg(heading, bearing).abs() <= FACING_DEG,
        _ => false,
    });
    let style = move || {
        format!(
            "--heading: {:.1}deg; --bearing: {:.1}deg;",
            heading.get().unwrap_or(0.),
            needle.get().unwrap_or(0.)
        )
    };
    let ticks = (0..24)
        .map(|i| {
            let long = i % 3 == 0;
            view! { <path class:long=long d=if long { "M0-88V-78" } else { "M0-88V-83" } transform=format!("rotate({})", i * 15) /> }
        })
        .collect_view();
    let points = [("N", 0), ("E", 90), ("S", 180), ("W", 270)]
        .into_iter()
        .map(|(point, deg)| {
            view! {
                <g transform=format!("rotate({deg}) translate(0 -65) rotate(-{deg})")>
                    <text class="upright" class:north=deg == 0 dy=".35em">{point}</text>
                </g>
            }
        })
        .collect_view();
    view! {
        <svg class="reading-shape compass" viewBox="-100 -100 200 200" aria-hidden="true" style=style
            data-live=move || heading.with(Option::is_some).then_some("")
            data-facing=move || facing.get().then_some("")>
            <circle class="plate" r="92" />
            <g class="dial">
                <g class="ticks">{ticks}</g>
                <path class="north" d="M0-91 5-80H-5Z" />
                {points}
            </g>
            <path class="ahead" d="M0-84 9-100H-9Z" />
            <Show when=move || needle.with(Option::is_some)>
                <g class="needle"><path d="M0-56 17-14 6-20V34H-6V-20L-17-14Z" /></g>
            </Show>
            <circle class="hub" r="5" />
        </svg>
    }
}

/// Whether something is within `radius_m` of you, as the ring around you: the
/// disc is filled for yes, everything outside it for no, and only the edge
/// when it's too close to call. It never says where in there.
#[component]
pub fn RangeRing(radius_m: f64, outcome: Option<CheckOutcome>) -> impl IntoView {
    let outcome = match outcome {
        Some(CheckOutcome::Pass) => "inside",
        Some(CheckOutcome::Fail) => "outside",
        Some(CheckOutcome::Unsure) => "edge",
        None => "unknown",
    };
    view! {
        <svg class="reading-shape range" viewBox="-100 -100 200 200" aria-hidden="true" data-outcome=outcome>
            <circle class="plate" r="98" />
            <path class="beyond" fill-rule="evenodd"
                d="M0-98A98 98 0 0 1 0 98 98 98 0 0 1 0-98ZM0-62A62 62 0 0 0 0 62 62 62 0 0 0 0-62Z" />
            <circle class="within" r="62" />
            <path class="radius" d="M0 0H62" />
            <circle class="you" r="6" />
            <text class="you-label" y="22">"You"</text>
            <text class="radius-label" x="33" y="-7">{format!("{radius_m:.0} m")}</text>
        </svg>
    }
}

/// Sets a level's colour, and the ink that reads on it, for whatever wears it.
fn heat_class(heat: Heat) -> &'static str {
    match heat {
        Heat::ReallyCold => "heat really-cold",
        Heat::Cold => "heat cold",
        Heat::Lukewarm => "heat lukewarm",
        Heat::Warm => "heat warm",
        Heat::Hot => "heat hot",
        Heat::ReallyHot => "heat really-hot",
        Heat::Burning => "heat burning",
        Heat::OnFire => "heat on-fire",
    }
}

/// The height of one level on a [`HeatGauge`], and of the one that's lit,
/// which is the answer. Together they fill it from -78 to 78.
const LEVEL: f64 = 17.;
const LIT: f64 = 37.;

/// The middle of a level, hottest at the top, with `lit` lit.
fn level_y(heat: Heat, lit: Option<Heat>) -> f64 {
    let up = Heat::ALL.iter().position(|&h| h == heat).unwrap_or_default();
    let taller = LIT - LEVEL;
    let y = 78. - LEVEL * (up as f64 + 0.5);
    match lit {
        Some(lit) if lit < heat => y - taller,
        Some(lit) if lit == heat => y - taller / 2.,
        _ => y,
    }
}

/// How much of the tube is full at the lit level, in percent from the bulb at
/// 68 to its top at -71. The coldest level is all in the bulb.
fn filled(heat: Heat) -> f64 {
    ((68. - level_y(heat, Some(heat))) / 139. * 100.).max(0.)
}

/// Where each reading sits across a [`HeatGauge`], and how big a mark there's
/// room for.
fn reading_marks(heats: &[Heat], total: usize) -> (Vec<(f64, f64)>, f64) {
    const ROOM: f64 = 48.;
    let gap = ROOM / total.max(heats.len()).max(1) as f64;
    let lit = heats.last().copied();
    let points = heats.iter().enumerate().map(|(i, &h)| (44. + gap * (i as f64 + 0.5), level_y(h, lit))).collect();
    (points, (gap * 0.36).min(5.))
}

/// A thermometer up to the last of `heats`, beside every level it can show
/// with that one lit large enough to catch at a glance. The readings before it are marked along the levels, so
/// the team can see which way they've been going.
#[component]
pub fn HeatGauge(
    #[prop(into)] heats: Signal<Vec<Heat>>,
    /// How many readings the card gives in all.
    #[prop(into)]
    total: Signal<usize>,
) -> impl IntoView {
    let now = Memo::new(move |_| heats.with(|h| h.last().copied()));
    let levels = Heat::ALL
        .map(|heat| {
            let height = move || if now.get() == Some(heat) { LIT } else { LEVEL } - 1.5;
            view! {
                <g class=format!("level {}", heat_class(heat)) class:lit=move || now.get() == Some(heat)
                    transform=move || format!("translate(0 {})", level_y(heat, now.get()))>
                    <rect x="-70" y=move || -height() / 2. width="166" height=height rx="4.5" />
                    <text x="-63" dy=".35em">{heat.label()}</text>
                </g>
            }
        })
        .collect_view();
    let tube = "M-85 68V-71";
    let marks = move || {
        let heats = heats.get();
        let (points, r) = reading_marks(&heats, total.get());
        let line = points
            .iter()
            .enumerate()
            .map(|(i, (x, y))| format!("{}{x:.1} {y:.1}", if i == 0 { "M" } else { "L" }))
            .collect::<String>();
        let newest = heats.len().saturating_sub(1);
        let marks = heats
            .iter()
            .zip(points)
            .enumerate()
            .map(|(i, (&heat, (x, y)))| {
                let r = if i == newest { r * 1.25 } else { r };
                let mark = match heat {
                    Heat::OnFire => view! {
                        <g class="flame">
                            <path d="M.3-1.6C.8-.7 1.3-.3 1.3.5 1.3 1.3.7 1.8 0 1.8S-1.3 1.3-1.3.5C-1.3 0-1-.4-.8-.8-.5-.6-.3-.4-.2-.1.2-.5.4-1 .3-1.6Z" />
                            <path class="core" d="M.1-.2C.4.3.7.5.7.9.7 1.4.4 1.6 0 1.6S-.7 1.4-.7.9C-.7.6-.5.4-.3.2-.2.4-.1.5 0 .6.1.4.2.1.1-.2Z" />
                        </g>
                    }
                    .into_any(),
                    _ => view! { <circle r="1" /> }.into_any(),
                };
                view! {
                    <g class=format!("reading-mark {}", heat_class(heat)) class:newest=i == newest
                        transform=format!("translate({x:.1} {y:.1}) scale({r:.2})")>{mark}</g>
                }
            })
            .collect_view();
        view! { <path class="so-far" d=line />{marks} }
    };
    view! {
        <svg class="reading-shape gauge" viewBox="-100 -82 200 164" role="img"
            aria-label=move || now.get().map(Heat::label)>
            <rect class="plate" x="-99" y="-81" width="198" height="162" rx="12" />
            {levels}
            {marks}
            <g class=move || now.get().map(heat_class).unwrap_or_default()>
                <path class="glass" d=tube />
                <circle class="glass-bulb" cx="-85" cy="68" r="9" />
                <path class="mercury" d=tube pathLength="100" style=move || format!("--filled: {:.1}", now.get().map_or(0., filled)) />
                <circle class="bulb" cx="-85" cy="68" r="7" />
            </g>
        </svg>
    }
}

/// A named place on a map pin.
#[component]
pub fn PlaceSign(name: String) -> impl IntoView {
    view! {
        <svg class="reading-shape place" viewBox="0 0 24 24" aria-hidden="true">
            <path class="pin" d="M12 22.5s7.6-7 7.6-13.1a7.6 7.6 0 0 0-15.2 0C4.4 15.5 12 22.5 12 22.5Z" />
            <circle class="hole" cx="12" cy="9.3" r="2.9" />
        </svg>
        <p class="reading-name">{name}</p>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_guess_comes_from_the_pack_s_ink() {
        assert_eq!(Tone::suiting("#000000"), Some(Tone::Light));
        assert_eq!(Tone::suiting("#161923"), Some(Tone::Light));
        assert_eq!(Tone::suiting(" #fff "), Some(Tone::Dark));
        assert_eq!(Tone::suiting("#f8fafcff"), Some(Tone::Dark));
        assert_eq!(Tone::suiting("White"), Some(Tone::Dark));
        for odd in ["rebeccapurple", "#12", "#zzzzzz", ""] {
            assert_eq!(Tone::suiting(odd), None, "{odd}");
        }
    }

    #[test]
    fn the_art_s_own_brightness_decides() {
        let fill = |rgba: [u8; 4], n: usize| rgba.repeat(n);
        assert_eq!(Tone::of_pixels(&fill([255, 255, 255, 255], 4)), Some(Tone::Light));
        // The Cairns yellow and orange read as light, the starter pack's navy as dark.
        assert_eq!(Tone::of_pixels(&fill([255, 228, 85, 255], 4)), Some(Tone::Light));
        assert_eq!(Tone::of_pixels(&fill([229, 155, 0, 255], 4)), Some(Tone::Light));
        assert_eq!(Tone::of_pixels(&fill([23, 19, 42, 255], 4)), Some(Tone::Dark));
        // See-through art shows the dark table behind it.
        assert_eq!(Tone::of_pixels(&fill([255, 255, 255, 0], 4)), Some(Tone::Dark));
        assert_eq!(Tone::of_pixels(&[]), None);
        // Mostly light with a dark corner is still light.
        let mixed = [fill([255, 255, 255, 255], 6), fill([0, 0, 0, 255], 2)].concat();
        assert_eq!(Tone::of_pixels(&mixed), Some(Tone::Light));
    }

    #[test]
    fn readings_sit_on_their_levels_and_stay_on_the_scale() {
        // The lit level is taller, and those above it move up to make room.
        let warm = Heat::ALL.map(|h| level_y(h, Some(Heat::Warm)));
        assert_eq!(warm, [69.5, 52.5, 35.5, 8.5, -18.5, -35.5, -52.5, -69.5]);
        assert_eq!(level_y(Heat::OnFire, Some(Heat::OnFire)), -59.5);
        assert_eq!(level_y(Heat::ReallyCold, Some(Heat::ReallyCold)), 59.5);
        let full = Heat::ALL.map(filled);
        assert!(full.is_sorted() && full[0] < 10. && full[7] > 90. && full[7] <= 100., "{full:?}");
        let (points, r) = reading_marks(&[Heat::Warm, Heat::Hot, Heat::Hot, Heat::Cold], 4);
        assert_eq!(points, [(50., -1.5), (62., -18.5), (74., -18.5), (86., 42.5)]);
        assert!((r - 4.32).abs() < 1e-9);
        // However many a card gives, the marks fit side by side.
        let (points, r) = reading_marks(&[Heat::OnFire; 20], 20);
        assert!(points[0].0 - r >= 44. && points[19].0 + r <= 92. && points[1].0 - points[0].0 > 2. * r);
        assert_eq!(reading_marks(&[], 0).0, []);
    }
}
