//! Browser side of the card motion. Nothing here runs per frame. Each path is
//! measured once and handed to the CSS keyframes in `style/card-motion.css` as
//! custom properties. The browser plays the motion and this module tidies up
//! when it finishes, or as soon as the player touches the screen. If the page
//! scrolls or is laid out again meanwhile, an arriving card's path is measured
//! once more.
use std::{cell::RefCell, f64::consts::PI, rc::Rc};

use leptos::{prelude::*, task::spawn_local};
use wasm_bindgen::{prelude::*, JsCast};
use web_sys::{
    AbortController, AddEventListenerOptions, Element, Event, HtmlDialogElement, HtmlElement,
    KeyboardEvent, MutationObserver, MutationObserverInit, ResizeObserver, ScrollBehavior,
    ScrollToOptions,
};

use super::FanDots;

/// Same constants as the sampled `fan-pose` keyframes.
const TILT: f64 = 11.0;
const SHRINK: f64 = 0.087;
const CLAMP: f64 = 1.6;

fn window() -> web_sys::Window {
    web_sys::window().expect("window")
}

/// Motion speed multiplier. Zero when the player prefers reduced motion.
fn tempo(el: &Element) -> f64 {
    let w = window();
    let reduced = w
        .match_media("(prefers-reduced-motion: reduce)")
        .ok()
        .flatten()
        .is_some_and(|m| m.matches());
    if reduced {
        return 0.0;
    }
    w.get_computed_style(el)
        .ok()
        .flatten()
        .and_then(|s| s.get_property_value("--card-tempo").ok())
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(1.0)
}

fn query(el: &Element, selector: &str) -> Option<HtmlElement> {
    el.query_selector(selector).ok().flatten()?.dyn_into().ok()
}

/// The nearest match for `selector` around what `ev` landed on.
fn target_within(ev: &JsValue, selector: &str) -> Option<Element> {
    let target = ev.unchecked_ref::<Event>().target()?;
    target.dyn_into::<Element>().ok()?.closest(selector).ok().flatten()
}

fn set_vars(el: &HtmlElement, vars: &[(&str, String)]) {
    let style = el.style();
    for (name, value) in vars {
        let _ = style.set_property(name, value);
    }
}

#[derive(Clone, Copy)]
struct Rect {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}

impl Rect {
    fn of(el: &Element) -> Self {
        let r = el.get_bounding_client_rect();
        Self {
            left: r.left(),
            top: r.top(),
            width: r.width(),
            height: r.height(),
        }
    }
}

/// A transform that draws a box shaped like `to` over `from`, turned by `angle`
/// and scaled to `width`.
fn offset(from: Rect, to: Rect, angle: f64, width: f64) -> String {
    let x = from.left + from.width / 2. - to.left - to.width / 2.;
    let y = from.top + from.height / 2. - to.top - to.height / 2.;
    format!(
        "translate3d({x}px,{y}px,0) rotate({angle}deg) scale({})",
        width / to.width
    )
}

/// The fan pose `distance` steps from centre, as in the CSS keyframes, for a
/// `width` × `height` card drawn `lift` times larger.
fn pose(distance: f64, width: f64, height: f64, lift: f64) -> String {
    let depth = distance.abs();
    let spread = if depth < 1. {
        distance.signum() * 0.14 * (PI * depth).sin().powi(2)
    } else {
        0.
    };
    format!(
        "translate3d({}px,{}px,0) rotate({}deg) scale({})",
        spread * width,
        depth * 0.1 * height,
        distance * TILT,
        (1. - depth * SHRINK) / lift
    )
}

/// Resolves once the element's own CSS animations and transitions have finished
/// or been cancelled. Resolves at once if nothing is running.
async fn finished(el: &Element) {
    let Ok(get) = js_sys::Reflect::get(el, &"getAnimations".into()) else {
        return;
    };
    let Ok(get) = get.dyn_into::<js_sys::Function>() else {
        return;
    };
    let Ok(list) = get.call0(el) else {
        return;
    };
    let promises = js_sys::Array::from(&list)
        .iter()
        // Scroll-driven fan animations never finish. Wait only for timed motion.
        .filter(|a| {
            js_sys::Reflect::get(a, &"animationName".into())
                .ok()
                .and_then(|n| n.as_string())
                .is_none_or(|n| !n.starts_with("fan-"))
        })
        .filter_map(|a| js_sys::Reflect::get(&a, &"finished".into()).ok())
        .collect::<js_sys::Array>();
    let _ = wasm_bindgen_futures::JsFuture::from(js_sys::Promise::all_settled(&promises)).await;
}

/// A clean-up step that is safe to run more than once.
type Settle = Rc<dyn Fn()>;

fn once(f: impl FnOnce() + 'static) -> Settle {
    let f = RefCell::new(Some(f));
    Rc::new(move || {
        if let Some(f) = f.borrow_mut().take() {
            f();
        }
    })
}

/// Settle once the element's motion ends.
fn settle_after(el: Element, settle: Settle) {
    spawn_local(async move {
        finished(&el).await;
        settle();
    });
}

struct State {
    root: HtmlElement,
    track: HtmlElement,
    dots: RwSignal<FanDots>,
    slots: Vec<HtmlElement>,
    step: f64,
    current: usize,
    /// Last scroll position seen, before any removal shortened the track.
    scroll: i32,
    pending: Vec<Settle>,
    /// The cards on their way in, and the slot the fan glides to for them.
    flights: Vec<Flight>,
    landing: usize,
}

impl State {
    /// Native scrollLeft is measured in layout pixels. The inspection lift scales
    /// the whole fan, so its on-screen bounds are not usable as a step.
    fn slot_width(&self) -> f64 {
        let Some(first) = self.slots.first() else {
            return 0.;
        };
        window()
            .get_computed_style(first)
            .ok()
            .flatten()
            .and_then(|s| s.get_property_value("width").ok())
            .and_then(|w| w.trim_end_matches("px").parse().ok())
            .unwrap_or(0.)
    }

    fn measure(&mut self) {
        let width = self.track.client_width();
        // A closed dialog or hidden page has no layout yet. Retain the requested
        // index until there is a measurable snap point.
        self.step = if width > 0 && (self.slots.len() < 2 || self.track.scroll_width() > width) {
            self.slot_width()
        } else {
            0.
        };
    }

    /// Bring the slot holding `el` to the centre, unless the row is locked.
    fn centre(&mut self, el: &Element) {
        if self.root.class_list().contains("locked") {
            return;
        }
        let slot = el.closest(".card-slot").ok().flatten();
        if let Some(index) = self.slots.iter().position(|s| Some(s.unchecked_ref::<Element>()) == slot.as_ref()) {
            self.align(index);
        }
    }

    fn align(&mut self, index: usize) {
        self.current = index;
        self.measure();
        self.track
            .set_scroll_left((index as f64 * self.step).round() as i32);
        self.paint();
    }

    /// Follow the scroll position. The pose itself is CSS; this only moves the
    /// focus marker and the arrow states.
    fn paint(&mut self) {
        // While a gap closes, the scroll position lags the focus on purpose.
        if self.step > 0. && !self.slots.is_empty() && !self.track.class_list().contains("settling")
        {
            self.scroll = self.track.scroll_left();
            let raw = f64::from(self.scroll) / self.step;
            self.current = (raw.round().max(0.) as usize).min(self.slots.len() - 1);
        }
        // The shop's swipe cue travels with the card at the current dot.
        if let Some(slot) = self.slots.get(self.current) {
            if !slot.class_list().contains("centred") {
                if let Some(old) = query(&self.track, ".card-slot.centred") {
                    let _ = old.class_list().remove_1("centred");
                }
                let _ = slot.class_list().add_1("centred");
            }
        }
        let next = FanDots {
            count: self.slots.len(),
            current: self.current,
            lit: self
                .slots
                .iter()
                .map(|s| s.query_selector(".active-hostile").ok().flatten().is_some())
                .collect(),
        };
        self.dots.maybe_update(|dots| {
            let changed = *dots != next;
            if changed {
                *dots = next;
            }
            changed
        });
    }

    /// How far the fan still has to scroll to bring the newest card to the centre.
    fn glide_left(&self) -> f64 {
        self.landing as f64 * self.step - f64::from(self.track.scroll_left())
    }

    /// Point the cards still on their way at where their slots are now.
    fn aim(&mut self) {
        self.flights.retain(Flight::airborne);
        let shift = self.glide_left();
        for flight in &self.flights {
            flight.aim(shift);
        }
    }

    fn move_to(&mut self, index: usize) {
        if self.step == 0. {
            self.measure();
        }
        let options = ScrollToOptions::new();
        options.set_left(index as f64 * self.step);
        options.set_behavior(if tempo(&self.root) > 0. {
            ScrollBehavior::Smooth
        } else {
            ScrollBehavior::Instant
        });
        self.track.scroll_to_with_scroll_to_options(&options);
    }

    fn slots_in_track(&self) -> Vec<HtmlElement> {
        let children = self.track.children();
        (0..children.length())
            .filter_map(|i| children.item(i)?.dyn_into::<HtmlElement>().ok())
            .filter(|el| el.class_list().contains("card-slot"))
            .collect()
    }
}

fn settle(state: &Rc<RefCell<State>>) {
    let (pending, flights) = {
        let mut s = state.borrow_mut();
        (std::mem::take(&mut s.pending), std::mem::take(&mut s.flights))
    };
    for done in pending {
        done();
    }
    for flight in flights {
        (flight.land)();
    }
}

/// The fan was laid out again, as when the phone turns, or its keyboard closes
/// on the shop a card was just bought from. Cards on their way in carry on to
/// where the fan is now; anything else settles.
fn relayout(state: &Rc<RefCell<State>>) {
    let flying = state.borrow().flights.iter().any(Flight::airborne);
    if !flying {
        settle(state);
    }
    let mut s = state.borrow_mut();
    let index = if flying { s.landing } else { s.current };
    s.align(index);
    s.aim();
}

/// React to slots being added or removed by the caller's keyed list.
fn refresh(state: &Rc<RefCell<State>>) {
    settle(state);
    let mut s = state.borrow_mut();
    let old = std::mem::take(&mut s.slots);
    let previous = s.current;
    let focused = old.get(previous).cloned();
    s.slots = s.slots_in_track();
    let len = s.slots.len();
    let added: Vec<(usize, HtmlElement)> = s
        .slots
        .iter()
        .enumerate()
        .filter(|(_, slot)| {
            !old.contains(slot) && slot.dataset().get("arrival").as_deref() != Some("rest")
        })
        .map(|(i, slot)| (i, slot.clone()))
        .collect();
    let removed: Vec<usize> = old
        .iter()
        .enumerate()
        .filter(|(_, slot)| !s.slots.contains(slot))
        .map(|(i, _)| i)
        .collect();
    let retained = focused
        .as_ref()
        .and_then(|f| s.slots.iter().position(|slot| slot == f));
    let speed = tempo(&s.root);
    if len == 0 {
        s.align(0);
        return;
    }

    if let Some((target, _)) = added.last().cloned() {
        // Keep what's on screen still, then glide the fan to the newest card
        // with native smooth scrolling. The pose follows the scroll.
        s.align(retained.unwrap_or(previous.min(len - 1)));
        s.landing = target;
        let shift = s.glide_left();
        if speed > 0. {
            s.move_to(target);
        } else {
            s.align(target);
            return;
        }
        let mut delay = 0.;
        for (i, slot) in added {
            let distance = (i as f64 - target as f64).clamp(-CLAMP, CLAMP);
            if let Some(flight) = Flight::start(slot, distance, shift, delay, speed) {
                s.flights.push(flight);
            }
            delay += 80. * speed;
        }
        return;
    }

    if removed.is_empty() && old != s.slots {
        return reorder(&mut s, &old, retained.unwrap_or(previous.min(len - 1)), speed);
    }

    match (removed.as_slice(), speed > 0. && s.step > 0.) {
        ([r], true) => close_gap(&mut s, &old, *r, retained, previous),
        _ => {
            let index = retained.unwrap_or(previous.min(len - 1));
            s.align(index);
        }
    }
}

/// The same cards in a new order, as when the hand is sorted. The focused card
/// keeps its place on screen and the others slide from where they were to
/// where they now belong. Each slot starts offset by `left`, which moves its
/// layout box, so its scroll-driven pose follows it across the fan; the
/// offset then eases to nothing.
fn reorder(s: &mut State, old: &[HtmlElement], focus: usize, speed: f64) {
    let before = old.iter().position(|el| *el == s.slots[focus]).unwrap_or(focus);
    s.align(focus);
    if speed == 0. || s.step == 0. {
        return;
    }
    let step = s.step;
    for (now, slot) in s.slots.clone().into_iter().enumerate() {
        let Some(was) = old.iter().position(|el| *el == slot) else {
            continue;
        };
        let shift = (was as f64 - before as f64) - (now as f64 - focus as f64);
        if shift == 0. {
            continue;
        }
        let style = slot.style();
        let _ = style.set_property("left", &format!("{}px", shift * step));
        // Commit the start before the transition takes over.
        let _ = slot.offset_width();
        let _ = slot.class_list().add_1("sorting");
        let _ = style.set_property("left", "0px");
        let done = once({
            let slot = slot.clone();
            move || {
                let _ = slot.class_list().remove_1("sorting");
                let _ = slot.style().remove_property("left");
            }
        });
        s.pending.push(done.clone());
        settle_after(slot.into(), done);
    }
}

/// Close the space left by a removed card. The removed card's width becomes a
/// margin that shrinks to nothing. When the space is left of the card that ends
/// up in focus, the leading spacer grows at the same rate, so the focused card
/// holds still and the cards on the left slide in towards it.
fn close_gap(
    s: &mut State,
    old: &[HtmlElement],
    r: usize,
    retained: Option<usize>,
    previous: usize,
) {
    let next = old.get(r + 1).filter(|el| s.slots.contains(el)).cloned();
    let before = old[..r]
        .iter()
        .rev()
        .find(|el| s.slots.contains(el))
        .cloned();
    let (focus, lead) = match retained {
        // The focused card stays. A gap on its left shifts its index down.
        Some(index) => (index, r < previous),
        // The focused card left. Its right-hand neighbour slides into its place,
        // or the left-hand neighbour if it was the last card.
        None if next.is_some() => (r, false),
        None => (r.saturating_sub(1), true),
    };
    let (hole, side) = match (next, before) {
        (Some(el), _) => (el, "gap-before"),
        (None, Some(el)) => (el, "gap-after"),
        (None, None) => return s.align(focus),
    };
    s.current = focus;
    let track = s.track.clone();
    // The browser may already have clamped the scroll position to the shorter
    // track. With the gap open the track is full length again, so restore it.
    let classes = track.class_list();
    let _ = classes.add_1("settling");
    let hole_classes = hole.class_list();
    let _ = hole_classes.add_1(side);
    track.set_scroll_left(s.scroll);
    let end = f64::from(s.scroll) - if lead { s.step } else { 0. };
    let _ = hole_classes.add_1("closing");
    let _ = hole_classes.remove_1(side);
    if lead {
        let _ = classes.add_1("lead");
    }
    let done = once({
        let hole = hole.clone();
        move || {
            let _ = hole.class_list().remove_2("closing", side);
            let classes = track.class_list();
            let _ = classes.remove_1("lead");
            track.set_scroll_left(end.round() as i32);
            let _ = classes.remove_1("settling");
        }
    });
    s.pending.push(done.clone());
    settle_after(hole.into(), done);
    s.paint();
}

/// How a card makes its entrance, from its slot's `data-arrival`.
struct Entrance {
    kind: String,
    /// From off the screen rather than from a pile.
    sent: bool,
    lottery: bool,
    /// Pauses at the centre at reading size before settling into the fan.
    reveal: bool,
    /// The pile it comes from.
    source: Option<Element>,
}

impl Entrance {
    fn of(slot: &HtmlElement) -> Option<Self> {
        let kind = slot.dataset().get("arrival").unwrap_or_default();
        let sent = kind == "incoming" || kind == "returned";
        let lottery = kind == "lottery" || kind == "backfire";
        let source = slot
            .dataset()
            .get("source")
            .filter(|id| !id.is_empty())
            .and_then(|id| window().document()?.get_element_by_id(&id));
        (source.is_some() || sent).then(|| Self {
            sent,
            lottery,
            reveal: lottery || sent || kind == "reveal",
            source,
            kind,
        })
    }
}

/// The path of a flight, as the CSS keyframes take it.
struct Course {
    /// Where the copy is laid out: over the slot, at the size it's drawn.
    end: Rect,
    from: String,
    /// A bend in the path of a card that doesn't pause.
    mid: Option<String>,
    centre: String,
    to: String,
}

impl Course {
    /// `distance` is how many steps from the centre the card lands. `shift` is
    /// how far the fan still has to scroll to bring the newest card there.
    fn plot(slot: &HtmlElement, entrance: &Entrance, distance: f64, shift: f64) -> Option<Self> {
        let leaf: HtmlElement = slot.first_element_child()?.dyn_into().ok()?;
        let stage = query(slot, ".game-card-stage")?;
        let (width, height) = (
            f64::from(stage.offset_width()),
            f64::from(stage.offset_height()),
        );
        if width == 0. {
            return None;
        }
        // Lay out against the untransformed slot, where the card will rest once
        // the fan has finished scrolling.
        let mut left = Rect::of(slot).left + f64::from(leaf.offset_left()) - shift;
        let mut top = Rect::of(slot).top + f64::from(leaf.offset_top());
        let mut el = stage;
        while el != leaf {
            left += f64::from(el.offset_left());
            top += f64::from(el.offset_top());
            let Some(parent) = el
                .offset_parent()
                .and_then(|p| p.dyn_into::<HtmlElement>().ok())
            else {
                break;
            };
            el = parent;
        }
        let (vw, vh) = (
            window().inner_width().ok()?.as_f64()?,
            window().inner_height().ok()?.as_f64()?,
        );
        // Draw the copy at reading size so its text is crisp during the hold.
        let lift = if entrance.reveal {
            (vw * 0.91 / width)
                .min(vh * 0.82 / height)
                .min(460. / width)
        } else {
            1.
        };
        let (w, h) = (width * lift, height * lift);
        let end = Rect {
            left: left + (width - w) / 2.,
            top: top + (height - h) / 2.,
            width: w,
            height: h,
        };
        let centre = offset(
            Rect {
                left: (vw - w) / 2.,
                top: (vh - h) / 2.,
                width: w,
                height: h,
            },
            end,
            0.,
            w,
        );
        let from = match &entrance.source {
            _ if entrance.lottery => format!("{centre} translateX(90%) rotate(12deg) scale(.8)"),
            _ if entrance.sent => offset(
                Rect {
                    left: vw,
                    top: -h / 2.,
                    width: w,
                    height: h,
                },
                end,
                26.,
                w * 0.75,
            ),
            Some(source) => {
                let rect = Rect::of(source);
                offset(rect, end, 0., rect.width)
            }
            None => return None,
        };
        // Bend the path upwards without braking halfway.
        let mid = entrance.source.as_ref().filter(|_| !entrance.reveal).map(|source| {
            let rect = Rect::of(source);
            offset(
                Rect {
                    left: (rect.left + end.left) / 2.,
                    top: (rect.top + end.top) / 2. - 25.,
                    width: w,
                    height: h,
                },
                end,
                -4.,
                w * 0.89,
            )
        });
        Some(Self {
            end,
            from,
            mid,
            centre,
            to: pose(distance, width, height, lift),
        })
    }

    fn set_card(&self, copy: &HtmlElement) {
        let mut vars = vec![
            ("top", format!("{}px", self.end.top)),
            ("left", format!("{}px", self.end.left)),
            ("width", format!("{}px", self.end.width)),
            ("--from", self.from.clone()),
            ("--centre", self.centre.clone()),
            ("--to", self.to.clone()),
        ];
        vars.extend(self.mid.clone().map(|mid| ("--mid", mid)));
        set_vars(copy, &vars);
    }

    fn set_back(&self, back: &HtmlElement) {
        set_vars(
            back,
            &[
                ("left", format!("{}px", self.end.left)),
                ("top", format!("{}px", self.end.top)),
                ("width", format!("{}px", self.end.width)),
                ("height", format!("{}px", self.end.height)),
                ("--centre", self.centre.clone()),
            ],
        );
    }
}

/// A card on its way in. The real card already sits in its slot. An inert copy
/// crosses the scroll boundary in a fixed layer.
struct Flight {
    slot: HtmlElement,
    copy: HtmlElement,
    /// The shuffled backs that hide a card until it's drawn.
    backs: Vec<HtmlElement>,
    distance: f64,
    /// Put the real card in its place at once.
    land: Settle,
}

impl Flight {
    fn start(slot: HtmlElement, distance: f64, shift: f64, delay: f64, speed: f64) -> Option<Self> {
        let entrance = Entrance::of(&slot)?;
        let course = Course::plot(&slot, &entrance, distance, shift)?;
        let copy: HtmlElement = query(&slot, ".game-card-stage")?
            .clone_node_with_deep(true)
            .ok()?
            .dyn_into()
            .ok()?;
        copy.set_inert(true);
        let _ = copy.set_attribute("aria-hidden", "true");
        let classes = copy.class_list();
        let _ = classes.add_1("card-flight");
        if entrance.reveal {
            let _ = classes.add_1("reveal");
        }
        if entrance.lottery {
            let _ = classes.add_1("lottery");
        }
        if entrance.kind != "face-up" {
            let _ = classes.add_1("turn");
        }
        // The red of a hostile card.
        if entrance.kind == "incoming" || entrance.kind == "backfire" {
            let _ = classes.add_1("incoming");
        }
        let backs = match &entrance.source {
            Some(source) if entrance.lottery => shuffle(source, &course, delay, speed),
            _ => Vec::new(),
        };
        let delay = if entrance.lottery { delay + 580. * speed } else { delay };
        course.set_card(&copy);
        set_vars(
            &copy,
            &[
                ("--card-tempo", speed.to_string()),
                ("--delay", format!("{delay}ms")),
            ],
        );
        window().document()?.body()?.append_with_node_1(&copy).ok()?;
        let _ = slot.class_list().add_1("in-flight");
        let land = once({
            let (slot, copy, backs) = (slot.clone(), copy.clone(), backs.clone());
            move || {
                for back in &backs {
                    back.remove();
                }
                copy.remove();
                let _ = slot.class_list().remove_1("in-flight");
            }
        });
        settle_after(copy.clone().into(), land.clone());
        Some(Self {
            slot,
            copy,
            backs,
            distance,
            land,
        })
    }

    fn airborne(&self) -> bool {
        self.copy.is_connected()
    }

    /// Carry on from where the motion has got to, on a path to where the slot
    /// is now. The keyframes read the new course as they run.
    fn aim(&self, shift: f64) {
        let course = Entrance::of(&self.slot)
            .and_then(|entrance| Course::plot(&self.slot, &entrance, self.distance, shift));
        let Some(course) = course else {
            return (self.land)();
        };
        course.set_card(&self.copy);
        for back in &self.backs {
            course.set_back(back);
        }
    }
}

/// A decelerating run of backs keeps the draw hidden until the last turn. These
/// are copies of the public deck image, never other cards from the hand.
fn shuffle(source: &Element, course: &Course, delay: f64, speed: f64) -> Vec<HtmlElement> {
    let Some(back) = query(source, ".pile-back") else {
        return Vec::new();
    };
    let Some(body) = window().document().and_then(|d| d.body()) else {
        return Vec::new();
    };
    [0., 65., 155., 280., 445.]
        .into_iter()
        .filter_map(|beat| {
            let copy: HtmlElement = back.clone_node().ok()?.dyn_into().ok()?;
            copy.set_class_name("lottery-back");
            let _ = copy.set_attribute("aria-hidden", "true");
            course.set_back(&copy);
            set_vars(
                &copy,
                &[
                    ("--card-tempo", speed.to_string()),
                    ("--delay", format!("{}ms", delay + beat * speed)),
                ],
            );
            body.append_with_node_1(&copy).ok()?;
            let gone = copy.clone();
            spawn_local(async move {
                finished(&gone).await;
                gone.remove();
            });
            Some(copy)
        })
        .collect()
}

/// Scroll snap supplies inertia and gesture arbitration, CSS supplies the pose.
/// This controller keeps the arrows, dots and keyboard in step and starts the
/// arrival and gap motion when the keyed slots change.
pub struct Fan {
    state: Rc<RefCell<State>>,
    events: AbortController,
    mutations: MutationObserver,
    resize: ResizeObserver,
    _callbacks: Vec<Closure<dyn FnMut(JsValue)>>,
}

impl Fan {
    pub fn mount(root: HtmlElement, initial: usize, dots: RwSignal<FanDots>) -> Self {
        let track = query(&root, ".fan-track").expect("fan track");
        let state = Rc::new(RefCell::new(State {
            root: root.clone(),
            track: track.clone(),
            dots,
            slots: Vec::new(),
            step: 0.,
            current: initial,
            scroll: 0,
            pending: Vec::new(),
            flights: Vec::new(),
            landing: 0,
        }));
        // The fan scrolls and poses before the app loads. Keep a card the player
        // already swiped to; otherwise open on the requested card.
        if track.scroll_left() > 0 {
            let mut s = state.borrow_mut();
            s.slots = s.slots_in_track();
            let step = s.slot_width();
            if step > 0. {
                s.current = (f64::from(track.scroll_left()) / step).round() as usize;
            }
            s.slots.clear();
        }
        // The first pass treats server-rendered slots as resting cards.
        refresh(&state);

        let events = AbortController::new().expect("abort controller");
        let mut callbacks = Vec::new();
        let mut listen = |target: &web_sys::EventTarget,
                          name: &str,
                          capture: bool,
                          f: Box<dyn FnMut(JsValue)>| {
            let options = AddEventListenerOptions::new();
            options.set_signal(&events.signal());
            options.set_capture(capture);
            options.set_passive(name == "scroll");
            let callback = Closure::wrap(f);
            let _ = target.add_event_listener_with_callback_and_add_event_listener_options(
                name,
                callback.as_ref().unchecked_ref(),
                &options,
            );
            callbacks.push(callback);
        };

        let s = state.clone();
        listen(
            &track,
            "scroll",
            false,
            Box::new(move |_| s.borrow_mut().paint()),
        );
        let s = state.clone();
        listen(
            &track,
            "click",
            true,
            Box::new(move |ev| {
                let pick = target_within(&ev, "[data-center-on-pick]").filter(|pick| !pick.has_attribute("disabled"));
                if let Some(pick) = pick {
                    s.borrow_mut().centre(&pick);
                }
            }),
        );
        let s = state.clone();
        listen(
            &track,
            CENTRE,
            true,
            Box::new(move |ev| {
                if let Some(slot) = target_within(&ev, ".card-slot") {
                    s.borrow_mut().centre(&slot);
                }
            }),
        );
        let s = state.clone();
        listen(
            &root,
            "keydown",
            false,
            Box::new(move |ev| {
                let ev: KeyboardEvent = ev.unchecked_into();
                let step = match ev.key().as_str() {
                    "ArrowLeft" => -1,
                    "ArrowRight" => 1,
                    _ => return,
                };
                let mut s = s.borrow_mut();
                if s.root.class_list().contains("locked") {
                    return;
                }
                ev.prevent_default();
                let Some(index) = s
                    .current
                    .checked_add_signed(step)
                    .filter(|&i| i < s.slots.len())
                else {
                    return;
                };
                if let Some(button) = query(&s.slots[index], "button") {
                    let options = web_sys::FocusOptions::new();
                    options.set_prevent_scroll(true);
                    let _ = button.focus_with_options(&options);
                }
                s.move_to(index);
            }),
        );
        let buttons = root.query_selector_all("[data-step]").expect("fan buttons");
        for i in 0..buttons.length() {
            let Some(button) = buttons
                .item(i)
                .and_then(|b| b.dyn_into::<HtmlElement>().ok())
            else {
                continue;
            };
            let delta: isize = button
                .dataset()
                .get("step")
                .and_then(|d| d.parse().ok())
                .unwrap_or(0);
            let s = state.clone();
            listen(
                &button,
                "click",
                false,
                Box::new(move |_| {
                    let mut s = s.borrow_mut();
                    if let Some(index) = s
                        .current
                        .checked_add_signed(delta)
                        .filter(|&i| i < s.slots.len())
                    {
                        s.move_to(index);
                    }
                }),
            );
        }
        // Direct manipulation always wins, even halfway through a backfire.
        let win: web_sys::EventTarget = window().into();
        for name in ["pagehide", "pointerdown", "keydown"] {
            let s = state.clone();
            listen(
                &win,
                name,
                name == "pointerdown",
                Box::new(move |_| settle(&s)),
            );
        }
        // The page itself scrolling, as it can when the shop closes.
        let s = state.clone();
        listen(&win, "scroll", false, Box::new(move |_| s.borrow_mut().aim()));
        // Preserve focus if rotation delivers a scroll before the resize observer.
        let s = state.clone();
        listen(&win, "resize", false, Box::new(move |_| relayout(&s)));

        let s = state.clone();
        let on_mutation = Closure::wrap(Box::new(move |_| refresh(&s)) as Box<dyn FnMut(JsValue)>);
        let mutations =
            MutationObserver::new(on_mutation.as_ref().unchecked_ref()).expect("mutation observer");
        let init = MutationObserverInit::new();
        init.set_child_list(true);
        let _ = mutations.observe_with_options(&track, &init);
        callbacks.push(on_mutation);

        let s = state.clone();
        let on_resize = Closure::wrap(Box::new(move |_| {
            let width = s.borrow().slot_width();
            if width != s.borrow().step {
                relayout(&s);
            } else {
                // Something above the fan moved it, such as a backfire's row.
                s.borrow_mut().aim();
            }
        }) as Box<dyn FnMut(JsValue)>);
        let resize =
            ResizeObserver::new(on_resize.as_ref().unchecked_ref()).expect("resize observer");
        resize.observe(&track);
        callbacks.push(on_resize);

        Self {
            state,
            events,
            mutations,
            resize,
            _callbacks: callbacks,
        }
    }

    pub fn dispose(self) {
        settle(&self.state);
        self.events.abort();
        self.mutations.disconnect();
        self.resize.disconnect();
    }
}

/// The inspected card lifts from its slot, tilt included, and returns the same
/// way however the dialog is dismissed.
pub struct Inspection {
    dialog: HtmlDialogElement,
    origin: Option<HtmlElement>,
    closing: std::cell::Cell<bool>,
}

impl Inspection {
    pub fn open(dialog: HtmlDialogElement, source: Option<HtmlElement>) -> Self {
        let _ = dialog.show_modal();
        // showModal focuses the first control, Close, and a phone can draw its
        // focus ring. Hold focus on the dialog itself; Tab still reaches Close.
        let _ = dialog.focus();
        let origin = source.map(|s| query(&s, ".game-card-stage").unwrap_or(s));
        let this = Self {
            dialog,
            origin,
            closing: Default::default(),
        };
        if let (Some(face), true) = (this.face(), this.travels()) {
            if let Some(from) = this.from_origin(&face) {
                set_vars(&face, &[("--origin", from)]);
                let _ = face.class_list().add_1("lifting");
                let done = face.clone();
                spawn_local(async move {
                    finished(&done).await;
                    let _ = done.class_list().remove_1("lifting");
                });
            }
        }
        this
    }

    fn face(&self) -> Option<HtmlElement> {
        query(&self.dialog, ".inspection-face")
    }

    fn travels(&self) -> bool {
        tempo(&self.dialog) > 0. && self.origin.as_ref().is_some_and(|o| o.is_connected())
    }

    /// Where the card sits in the fan, relative to the face at rest.
    fn from_origin(&self, face: &HtmlElement) -> Option<String> {
        let origin = self.origin.as_ref()?;
        let to = Rect::of(face);
        let from = Rect::of(origin);
        let Some(leaf) = origin.closest(".card-leaf").ok().flatten() else {
            return Some(offset(from, to, 0., from.width));
        };
        // The scroll-driven pose is part of the computed transform.
        let transform = window()
            .get_computed_style(&leaf)
            .ok()
            .flatten()
            .and_then(|s| s.get_property_value("transform").ok())
            .unwrap_or_default();
        let m: Vec<f64> = transform
            .trim_start_matches("matrix(")
            .trim_end_matches(')')
            .split(',')
            .filter_map(|v| v.trim().parse().ok())
            .collect();
        let (angle, scale) = match m.as_slice() {
            [a, b, ..] => (b.atan2(*a).to_degrees(), a.hypot(*b)),
            _ => (0., 1.),
        };
        Some(offset(
            from,
            to,
            angle,
            f64::from(origin.offset_width()) * scale,
        ))
    }

    /// The native backdrop retargets clicks to the dialog. Its transparent
    /// padding and the gaps around the actions dismiss the same way, unless a
    /// pending choice should be cancelled first.
    pub fn backdrop_dismisses(ev: &web_sys::MouseEvent) -> bool {
        let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
            return false;
        };
        let Some(dialog) = ev
            .current_target()
            .and_then(|t| t.dyn_into::<Element>().ok())
        else {
            return false;
        };
        if target != dialog && !target.matches(".inspect-actions").unwrap_or(false) {
            return false;
        }
        if let Some(disarm) = query(&dialog, "[data-disarm]") {
            ev.prevent_default();
            disarm.click();
            return false;
        }
        true
    }

    pub fn dismiss(&self, ev: &Event) {
        ev.prevent_default();
        // Escape and the phone's back gesture undo the last step of a play
        // before they close the card.
        if ev.type_() == "cancel" {
            if let Some(back) = query(&self.dialog, "[data-back]:enabled") {
                return back.click();
            }
        }
        if self.closing.replace(true) {
            return;
        }
        let (Some(face), true) = (self.face(), self.travels()) else {
            self.dialog.close();
            return;
        };
        let style = window().get_computed_style(&face).ok().flatten();
        let start = style
            .and_then(|s| s.get_property_value("transform").ok())
            .filter(|t| t != "none")
            .unwrap_or_else(|| "translate3d(0,0,0) rotate(0deg) scale(1)".into());
        // Measure the destination against the resting box, even mid-lift.
        let _ = face.class_list().remove_1("lifting");
        let Some(to) = self.from_origin(&face) else {
            self.dialog.close();
            return;
        };
        set_vars(&face, &[("--start", start), ("--origin", to)]);
        let _ = face.class_list().add_1("returning");
        let dialog = self.dialog.clone();
        spawn_local(async move {
            finished(&face).await;
            dialog.close();
        });
    }
}

/// How far, as a share of the card's height, or how fast, in px/ms, a card
/// must go up to commit.
const COMMIT_SHARE: f64 = 0.22;
const COMMIT_SPEED: f64 = 0.5;
/// Movement before a press becomes a drag, so taps still reach the card.
const SLOP: f64 = 8.0;

struct Drag {
    pointer: i32,
    x: f64,
    y: f64,
    dragging: bool,
    /// The last move's height and time, and the speed up to it.
    last: (f64, f64),
    speed: f64,
}

impl Drag {
    /// How far up the pointer is from where it went down.
    fn height(&self, ev: &web_sys::PointerEvent) -> f64 {
        self.y - f64::from(ev.client_y())
    }

    /// The cue and the release must agree, including on a short, fast flick.
    fn commits(&self, el: &HtmlElement) -> bool {
        let up = self.last.0;
        up > f64::from(el.offset_height()) * COMMIT_SHARE || (self.speed > COMMIT_SPEED && up > 3. * SLOP)
    }

    /// Follow the pointer to `ev`, and return the height.
    fn follow(&mut self, ev: &web_sys::PointerEvent) -> f64 {
        let up = self.height(ev);
        let (last, at) = self.last;
        let dt = ev.time_stamp() - at;
        if dt > 0. {
            self.speed = 0.6 * ((up - last) / dt) + 0.4 * self.speed;
        }
        self.last = (up, ev.time_stamp());
        up
    }
}

/// Asks a card's row to bring it to the centre.
const CENTRE: &str = "centre-card";

/// [`super::centre`].
pub fn centre(card: &Element) {
    if let Ok(ask) = Event::new(CENTRE) {
        let _ = card.dispatch_event(&ask);
    }
}

/// [`super::hop`].
pub fn hop(ev: &web_sys::MouseEvent) {
    let card = ev
        .current_target()
        .and_then(|t| t.dyn_into::<Element>().ok())
        .and_then(|t| query(&t, ".swipe-up.live"));
    if let Some(card) = card {
        let _ = card.class_list().add_1("hop");
    }
}

/// The swipe behind [`SwipeUp`](super::SwipeUp). The card follows the finger
/// through `--lift`, upwards freely and downwards with resistance. CSS
/// settles it back, raises it or throws it.
pub struct Swipe {
    events: AbortController,
    _callbacks: Vec<Closure<dyn FnMut(JsValue)>>,
}

impl Swipe {
    pub fn mount(root: HtmlElement, live: impl Fn() -> bool + 'static, commit: impl Fn() + 'static) -> Self {
        let events = AbortController::new().expect("abort controller");
        let drag = Rc::new(RefCell::new(None::<Drag>));
        // Asked again when the card is let go: a pause can land mid-swipe.
        let live = Rc::new(live);
        // The click a drag ends with isn't a tap.
        let swallow = Rc::new(std::cell::Cell::new(false));
        let mut callbacks = Vec::new();
        let mut listen = |name: &str, capture: bool, f: Box<dyn FnMut(JsValue)>| {
            let options = AddEventListenerOptions::new();
            options.set_signal(&events.signal());
            options.set_capture(capture);
            let callback = Closure::wrap(f);
            let _ = root.add_event_listener_with_callback_and_add_event_listener_options(
                name,
                callback.as_ref().unchecked_ref(),
                &options,
            );
            callbacks.push(callback);
        };
        let lift = {
            let root = root.clone();
            move |px: f64| set_vars(&root, &[("--lift", format!("{px:.1}px"))])
        };

        let (hop, hopped, tappable) = (root.clone(), root.clone(), live.clone());
        let (d, fresh, can) = (drag.clone(), swallow.clone(), live.clone());
        listen(
            "pointerdown",
            false,
            Box::new(move |ev| {
                let ev: web_sys::PointerEvent = ev.unchecked_into();
                // A drag that ended without a click leaves nothing to swallow.
                fresh.set(false);
                let on_control = ev
                    .target()
                    .and_then(|t| t.dyn_into::<Element>().ok())
                    .and_then(|t| t.closest("a, input, select, textarea, [data-control], .swipe-commit").ok().flatten())
                    .is_some();
                if !can() || on_control || !ev.is_primary() || ev.button() != 0 {
                    return;
                }
                let at = (f64::from(ev.client_x()), f64::from(ev.client_y()));
                *d.borrow_mut() = Some(Drag {
                    pointer: ev.pointer_id(),
                    x: at.0,
                    y: at.1,
                    dragging: false,
                    last: (0., ev.time_stamp()),
                    speed: 0.,
                });
            }),
        );
        let (d, el, to) = (drag.clone(), root.clone(), lift.clone());
        listen(
            "pointermove",
            false,
            Box::new(move |ev| {
                let ev: web_sys::PointerEvent = ev.unchecked_into();
                let mut guard = d.borrow_mut();
                let Some(drag) = guard.as_mut().filter(|g| g.pointer == ev.pointer_id()) else {
                    return;
                };
                if !drag.dragging {
                    let dx = f64::from(ev.client_x()) - drag.x;
                    let up = drag.height(&ev);
                    if up.abs() > SLOP && up.abs() > dx.abs() {
                        drag.dragging = true;
                        let _ = el.set_pointer_capture(ev.pointer_id());
                        let _ = el.class_list().add_1("dragging");
                    } else {
                        if dx.abs() > SLOP {
                            *guard = None;
                        }
                        return;
                    }
                }
                // A busy page gets a fast flick as one or two moves, so the
                // move that starts the drag counts too.
                ev.prevent_default();
                let up = drag.follow(&ev);
                let _ = el.class_list().toggle_with_force("will-commit", drag.commits(&el));
                to(if up > 0. { up } else { up * 0.25 });
            }),
        );
        let release = {
            let (d, el, to, swallow) = (drag.clone(), root.clone(), lift.clone(), swallow.clone());
            let commit = Rc::new(commit);
            move |ev: JsValue, cancelled: bool| {
                let ev: web_sys::PointerEvent = ev.unchecked_into();
                let ended = {
                    let mut guard = d.borrow_mut();
                    match guard.as_ref() {
                        Some(g) if g.pointer == ev.pointer_id() => guard.take(),
                        _ => None,
                    }
                };
                let Some(mut drag) = ended.filter(|g| g.dragging) else {
                    return;
                };
                swallow.set(true);
                let _ = el.class_list().remove_2("dragging", "will-commit");
                to(0.);
                if cancelled {
                    return;
                }
                // The pointer can be let go further on than its last move,
                // which a busy page may not have seen.
                if drag.height(&ev) != drag.last.0 {
                    drag.follow(&ev);
                }
                if drag.commits(&el) && live() {
                    commit();
                }
            }
        };
        let r = release.clone();
        listen("pointerup", false, Box::new(move |ev| r(ev, false)));
        let r = release.clone();
        listen("pointercancel", false, Box::new(move |ev| r(ev, true)));
        // Losing the pointer mid-drag (the card re-rendered, say) settles it
        // back. After a pointerup there's no drag left to lose. Only the
        // card's own loss counts: a touch starts captured to whatever is
        // under the finger, and taking it over makes that child lose it, an
        // event that bubbles up here at the start of every touch drag.
        listen(
            "lostpointercapture",
            false,
            Box::new(move |ev| {
                if ev.unchecked_ref::<Event>().event_phase() == Event::AT_TARGET {
                    release(ev, true);
                }
            }),
        );
        listen(
            "click",
            true,
            Box::new(move |ev| {
                let ev: Event = ev.unchecked_into();
                if swallow.replace(false) {
                    ev.prevent_default();
                    ev.stop_propagation();
                } else if tappable()
                    && ev
                        .target()
                        .and_then(|t| t.dyn_into::<Element>().ok())
                        .is_some_and(|t| t.closest(".swipe-cue:not(.taps)").ok().flatten().is_some())
                {
                    // Nor does the tap turn the card over.
                    ev.stop_propagation();
                    let _ = hop.class_list().add_1("hop");
                }
            }),
        );
        listen(
            "animationend",
            false,
            Box::new(move |ev| {
                if ev.unchecked_ref::<Event>().event_phase() == Event::AT_TARGET {
                    let _ = hopped.class_list().remove_1("hop");
                }
            }),
        );
        Self {
            events,
            _callbacks: callbacks,
        }
    }

    pub fn dispose(self) {
        self.events.abort();
    }
}
