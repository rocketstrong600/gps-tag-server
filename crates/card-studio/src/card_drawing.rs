//! What a card tells its team, drawn on the card itself: a compass, a ring
//! around you, a trail of hotter and colder. [`CardView`](crate::card_view::CardView)
//! puts a drawing over the card's art and says through [`DrawnOn`] whether the
//! art behind it is light or dark, so every drawing keeps its contrast on any
//! pack's cards. The host supplies the drawing, so maps and photos from the
//! game sit in the same place as the shapes here.
//!
//! The shapes take their colours from custom properties the drawing's layer
//! sets by tone (`style/card-reading.css`), and are hidden from screen
//! readers: the caption under each says the same thing in words.
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{
    decision::CheckOutcome,
    gps::{turn_deg, Temperature, FACING_DEG},
};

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
/// [`follow_heading`](crate::gps::follow_heading)), or the dial spins the long
/// way round as it passes north.
#[component]
pub fn CompassDial(
    #[prop(into)] bearing: Signal<Option<f64>>,
    #[prop(optional, into)] heading: Signal<Option<f64>>,
) -> impl IntoView {
    // The needle takes the short way to a new bearing as well.
    let needle = Memo::new(move |last: Option<&Option<f64>>| {
        let next = bearing.get()?;
        Some(crate::gps::follow_heading(last.copied().flatten(), next, 1.))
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

/// One reading of a *Thermometer*: where it started, or how it compares with
/// the reading before.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Warmth {
    Start,
    #[serde(untagged)]
    Than(Temperature),
}

impl Warmth {
    pub fn label(self) -> &'static str {
        match self {
            Self::Start => "Starting reading",
            Self::Than(t) => t.label(),
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Than(Temperature::Hotter) => "hotter",
            Self::Than(Temperature::Colder) => "colder",
            Self::Than(Temperature::Same) => "same",
        }
    }

    fn step(self) -> i32 {
        match self {
            Self::Than(Temperature::Hotter) => 1,
            Self::Than(Temperature::Colder) => -1,
            _ => 0,
        }
    }
}

/// Where each reading in `trail` sits in a 200 by 120 box: along by its turn
/// among `total`, and a step up when it was hotter or down when colder. The
/// steps are all one size, so the trail gives away no distance.
fn trail_points(trail: &[Warmth], total: usize) -> Vec<(f64, f64)> {
    let mut level = 0;
    let levels: Vec<i32> = trail
        .iter()
        .map(|w| {
            level += w.step();
            level
        })
        .collect();
    let (low, high) = levels.iter().fold((0, 0), |(l, h), &v| (l.min(v), h.max(v)));
    let rise = f64::from((high - low).max(1));
    let step = (80. / rise).min(34.);
    let middle = f64::from(high + low) / 2.;
    let gap = 160. / (total.max(trail.len()).max(2) - 1) as f64;
    levels
        .into_iter()
        .enumerate()
        .map(|(i, v)| (-80. + gap * i as f64, (middle - f64::from(v)) * step))
        .collect()
}

/// The readings so far as a trail that climbs as you get warmer, with a mark
/// for each one left.
#[component]
pub fn WarmthTrail(
    #[prop(into)] trail: Signal<Vec<Warmth>>,
    /// How many readings the card gives in all.
    #[prop(into)]
    total: Signal<usize>,
) -> impl IntoView {
    let shape = move || {
        let trail = trail.get();
        let total = total.get().max(trail.len());
        let points = trail_points(&trail, total);
        let line = points
            .iter()
            .enumerate()
            .map(|(i, (x, y))| format!("{}{x:.1} {y:.1}", if i == 0 { "M" } else { "L" }))
            .collect::<String>();
        let (last_x, last_y) = points.last().copied().unwrap_or((-80., 0.));
        let gap = 160. / (total.max(2) - 1) as f64;
        let left = (1..=total - trail.len())
            .map(|i| {
                let x = if trail.is_empty() { last_x + gap * (i - 1) as f64 } else { last_x + gap * i as f64 };
                view! { <circle class="to-come" cx=x cy=last_y r="7" /> }
            })
            .collect_view();
        let newest = trail.len().saturating_sub(1);
        let taken = trail
            .iter()
            .zip(points)
            .enumerate()
            .map(|(i, (warmth, (x, y)))| {
                // An arrow in each mark, so it doesn't rest on colour.
                let arrow = match warmth.step() {
                    1 => "M0 5V-5M-4-1 0-5 4-1",
                    -1 => "M0-5V5M-4 1 0 5 4 1",
                    _ if *warmth == Warmth::Start => "",
                    _ => "M-4-2H4M-4 2H4",
                };
                let r = if i == newest { 14. } else { 10. };
                view! {
                    <g class=format!("reading-mark {}", warmth.key()) class:newest=i == newest
                        transform=format!("translate({x:.1} {y:.1})")>
                        <circle r=r />
                        <path d=arrow />
                    </g>
                }
            })
            .collect_view();
        view! { <path class="trail" d=line />{left}{taken} }
    };
    view! {
        <svg class="reading-shape warmth" viewBox="-100 -64 200 128" aria-hidden="true">
            <rect class="plate" x="-99" y="-63" width="198" height="126" rx="16" />
            {shape}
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
    fn a_trail_climbs_as_it_warms_and_stays_in_its_box() {
        use Temperature::*;
        let trail = [Warmth::Start, Warmth::Than(Hotter), Warmth::Than(Same), Warmth::Than(Colder)];
        let points = trail_points(&trail, 4);
        assert!(points[1].1 < points[0].1 && points[2].1 == points[1].1 && points[3].1 == points[0].1);
        assert_eq!((points[0].0, points[3].0), (-80., 80.));
        let long: Vec<Warmth> = std::iter::once(Warmth::Start).chain([Warmth::Than(Hotter); 9]).collect();
        assert!(trail_points(&long, 10).iter().all(|&(x, y)| x.abs() <= 80. && y.abs() <= 45.));
        assert_eq!(trail_points(&[Warmth::Start], 1), [(-80., 0.)]);
        assert!(trail_points(&[], 3).is_empty());
    }

    #[test]
    fn a_warmth_is_one_word_in_json() {
        let json = r#"["start","hotter","same"]"#;
        let trail: Vec<Warmth> = serde_json::from_str(json).unwrap();
        assert_eq!(trail, [Warmth::Start, Warmth::Than(Temperature::Hotter), Warmth::Than(Temperature::Same)]);
        assert_eq!(serde_json::to_string(&trail).unwrap(), json);
    }
}
