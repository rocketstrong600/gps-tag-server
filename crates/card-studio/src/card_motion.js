function tempo(element) {
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) return 0;
    return Number(getComputedStyle(element).getPropertyValue("--card-tempo").trim() || 1);
}

const easing = "cubic-bezier(.28,.08,.2,1)";
const tilt = 11;
const shrink = .087;

// As two cards trade places, separate their edges before changing the stacking
// order. Both cards settle flat at the centre of the native snap point.
function pose(distance, slide = 0) {
    const depth = Math.abs(distance);
    const spread = depth < 1 ? Math.sign(distance) * 14 * Math.sin(Math.PI * depth) ** 2 : 0;
    return `translate3d(calc(${slide}px + ${spread}%),${depth * 10}%,0) rotate(${distance * tilt}deg) scale(${1 - depth * shrink})`;
}

function offset(a, b, angle = 0, width = a.width) {
    const x = a.left + a.width / 2 - b.left - b.width / 2;
    const y = a.top + a.height / 2 - b.top - b.height / 2;
    return `translate3d(${x}px,${y}px,0) rotate(${angle}deg) scale(${width / b.width})`;
}

// A decelerating run of backs keeps the draw hidden until the last turn.
// These are copies of the public deck image, never other cards from the hand.
function shuffle(source, end, centre, delay, speed) {
    const backs = [];
    for (const beat of [0, 65, 155, 280, 445]) {
        const back = source.querySelector(".pile-back").cloneNode();
        back.className = "lottery-back";
        back.setAttribute("aria-hidden", "true");
        Object.assign(back.style, {
            left: end.left + "px", top: end.top + "px",
            width: end.width + "px", height: end.height + "px"
        });
        document.body.append(back);
        backs.push(back);
        const sweep = back.animate([
            { transform: centre + " translateX(135%) rotate(13deg) scale(.7)", opacity: 0 },
            { transform: centre + " translateX(85%) rotate(8deg) scale(.84)", opacity: 1, offset: .14 },
            { transform: centre, opacity: 1, offset: .45 },
            { transform: centre + " translateX(-90%) rotate(-8deg) scale(.84)", opacity: 1, offset: .81 },
            { transform: centre + " translateX(-135%) rotate(-13deg) scale(.7)", opacity: 0 }
        ], { delay: delay + beat * speed, duration: 335 * speed, fill: "both" });
        sweep.onfinish = () => back.remove();
    }
    return () => backs.forEach(back => back.remove());
}

// The real card is already in the hand. A fixed, inert face crosses the scroll
// boundary. Large reveals pause at the centre before settling into the fan.
function fly(slot, distance, delay, speed) {
    const kind = slot.dataset.arrival;
    const incoming = kind === "incoming";
    const lottery = kind === "lottery" || kind === "backfire";
    const reveal = lottery || incoming || kind === "reveal";
    const source = incoming ? null : document.getElementById(slot.dataset.source);
    const stage = slot.querySelector(".game-card-stage");
    const rect = stage.getBoundingClientRect();
    if (!speed || !stage.animate || !rect.width || (!source && !incoming)) return () => {};
    // Render the clone at reading size so its text is crisp during the hold.
    const lift = reveal ? Math.min(innerWidth * .91 / stage.offsetWidth,
        innerHeight * .82 / stage.offsetHeight, 460 / stage.offsetWidth) : 1;
    const width = stage.offsetWidth * lift;
    const height = stage.offsetHeight * lift;
    const end = {
        left: rect.left + (rect.width - width) / 2, top: rect.top + (rect.height - height) / 2,
        width, height
    };
    const centre = offset({ left: (innerWidth - width) / 2, top: (innerHeight - height) / 2, width, height }, end);
    const stopShuffle = lottery ? shuffle(source, end, centre, delay, speed) : null;
    if (lottery) delay += 580 * speed;
    const start = lottery ? centre + " translateX(90%) rotate(12deg) scale(.8)" : incoming
        ? offset({ left: innerWidth, top: -height / 2, width, height }, end, 26, width * .75)
        : offset(source.getBoundingClientRect(), end);
    const scale = (1 - Math.abs(distance) * shrink) / lift;
    const finish = `translate3d(0,0,0) rotate(${distance * tilt}deg) scale(${scale})`;
    const copy = stage.cloneNode(true);
    copy.inert = true;
    copy.setAttribute("aria-hidden", "true");
    copy.classList.add("card-flight");
    if (incoming || kind === "backfire") copy.classList.add("incoming");
    Object.assign(copy.style, {
        top: end.top + "px", left: end.left + "px", width: width + "px"
    });
    document.body.append(copy);
    slot.classList.add("in-flight");

    // Use a single easing curve across the whole deal. The middle keyframe
    // bends the path without braking and restarting just before landing.
    const frames = reveal ? [
        { transform: start, opacity: lottery ? 0 : 1, easing },
        { transform: centre, opacity: 1, offset: lottery ? .23 : .36 },
        { transform: centre, offset: .72, easing },
        { transform: finish }
    ] : [
        { transform: start },
        { transform: offset({
            left: (source.getBoundingClientRect().left + end.left) / 2,
            top: (source.getBoundingClientRect().top + end.top) / 2 - 25,
            width, height
        }, end, -4, width * .89), offset: .52 },
        { transform: finish }
    ];
    const flight = copy.animate(frames, {
        duration: (reveal ? 1150 : 460) * speed, delay, fill: "backwards",
        easing: reveal ? "linear" : easing
    });
    if (kind !== "face-up") {
        const timing = {
            duration: (reveal ? 400 : 350) * speed,
            delay: delay + (reveal ? 125 : 65) * speed,
            fill: "backwards", easing: "cubic-bezier(.45,.02,.22,1)"
        };
        copy.querySelector(".game-card-flip").animate(
            [{ transform: "rotateY(180deg)" }, { transform: "rotateY(0)" }],
            timing
        );
        for (const face of copy.querySelectorAll(".game-card-face")) {
            const back = face.classList.contains("game-card-back");
            face.animate([
                { opacity: back ? 1 : 0, easing: "steps(2, jump-none)" },
                { opacity: back ? 0 : 1 }
            ], timing);
        }
    }
    function settle() {
        stopShuffle?.();
        copy.remove();
        slot.classList.remove("in-flight");
    }
    flight.onfinish = flight.oncancel = settle;
    return settle;
}

// Scroll snap supplies inertia and gesture arbitration. Tilt follows the fractional
// position without putting scroll events through the application state.
const fans = new WeakMap();

export function fan(root) {
    // The module runs before the WASM download finishes. Hydration takes over
    // the same instance, including any selection the player already made.
    if (fans.has(root)) return fans.get(root);
    const initial = Number(root.dataset.initial);

    const track = root.querySelector(".fan-track");
    const dots = root.querySelector(".fan-dots");
    const [prev, next] = root.querySelectorAll("[data-step]");
    const events = new AbortController();
    const options = { signal: events.signal };
    let slots = [], step = 0, current = initial, frame = 0, settledAt = 0;
    const distances = new WeakMap();
    let pending = [];
    function settle() {
        for (const cancel of pending) cancel();
        pending = [];
    }
    // Native scrollLeft is measured in layout pixels. The inspection lift
    // scales the whole fan, so its on-screen bounds are not usable as a step.
    function slotWidth() {
        return slots.length ? parseFloat(getComputedStyle(slots[0]).width) || 0 : 0;
    }
    function paint() {
        frame = 0;
        if (!step) {
            prev.disabled = next.disabled = true;
            // A closed dialog or hidden page has no layout yet. Retain the
            // requested index until there is a measurable snap point.
            return;
        }
        const raw = track.scrollLeft / step;
        const position = Math.abs(raw - Math.round(raw)) < .006 ? Math.round(raw) : raw;
        current = Math.max(0, Math.min(slots.length - 1, Math.round(position)));
        prev.disabled = current === 0;
        next.disabled = current === slots.length - 1;
        slots.forEach((slot, i) => {
            const distance = Math.min(1.6, Math.max(-1.6, i - position));
            if (distances.get(slot) !== distance) {
                distances.set(slot, distance);
                slot.firstElementChild.style.transform = pose(distance);
                slot.style.zIndex = String(100 - Math.round(Math.abs(distance) * 50));
            }
            dots.children[i].classList.toggle("current", i === current);
        });
    }
    function moveTo(index) {
        track.scrollTo({ left: index * step, behavior: tempo(root) ? "smooth" : "instant" });
    }
    function align(index) {
        current = index;
        step = track.clientWidth && (slots.length < 2 || track.scrollWidth > track.clientWidth) ? slotWidth() : 0;
        track.scrollLeft = index * step;
        settledAt = track.scrollLeft;
        paint();
    }
    function refresh() {
        settle();
        const old = new Map(slots.map((slot, i) => [slot, { distance: distances.get(slot), i }]));
        const previous = current;
        const focused = slots[previous];
        slots = Array.from(track.children);
        const added = slots.filter(s => !old.has(s) && s.dataset.arrival !== "rest");
        dots.replaceChildren(...slots.map(slot => {
            const dot = document.createElement("i");
            dot.classList.toggle("lit", !!slot.querySelector(".active-curse"));
            return dot;
        }));
        const retained = slots.indexOf(focused);
        const target = retained >= 0 ? retained : Math.min(current, slots.length - 1);
        align(added.length ? slots.indexOf(added.at(-1)) : Math.max(0, target));
        const speed = tempo(root);
        if (!speed) return;
        for (const [i, slot] of slots.entries()) {
            const before = old.get(slot);
            if (!before || before.distance == null || !slot.animate) continue;
            const delta = (before.i - i + current - previous) * step;
            if (delta) {
                const shift = slot.firstElementChild.animate([
                    { transform: pose(before.distance, delta) },
                    { transform: pose(distances.get(slot)) }
                ], { duration: 345 * speed, easing });
                pending.push(() => shift.cancel());
            }
        }
        let delay = 0;
        for (const slot of added) {
            pending.push(fly(slot, distances.get(slot), delay, speed));
            delay += 80 * speed;
        }
    }
    refresh();
    const mutations = new MutationObserver(refresh);
    mutations.observe(track, { childList: true });
    const resize = new ResizeObserver(() => {
        if (slotWidth() !== step) { settle(); align(current); }
    });
    resize.observe(track);
    // Preserve focus if rotation delivers a scroll before ResizeObserver.
    window.addEventListener("resize", () => align(current), options);
    track.addEventListener("click", event => {
        const pick = event.target.closest("[data-center-on-pick]");
        if (pick && !pick.disabled && !root.classList.contains("locked")) {
            align(slots.indexOf(pick.closest(".card-slot")));
        }
    }, { ...options, capture: true });
    track.addEventListener("scroll", () => {
        if (Math.abs(track.scrollLeft - settledAt) > 1) settle();
        if (!frame) frame = requestAnimationFrame(paint);
    }, options);
    root.addEventListener("keydown", event => {
        if (root.classList.contains("locked") || !["ArrowLeft", "ArrowRight"].includes(event.key)) return;
        event.preventDefault();
        const index = current + (event.key === "ArrowLeft" ? -1 : 1);
        slots[index]?.querySelector("button")?.focus({ preventScroll: true });
        moveTo(index);
    }, options);
    for (const button of [prev, next]) {
        button.addEventListener("click", () => moveTo(current + Number(button.dataset.step)), options);
    }
    // Direct manipulation always wins, even halfway through a backfire.
    for (const name of ["resize", "pagehide", "pointerdown", "keydown"]) {
        window.addEventListener(name, settle, options);
    }
    window.addEventListener("scroll", settle, options);
    function dispose() {
        fans.delete(root);
        settle();
        cancelAnimationFrame(frame);
        events.abort();
        resize.disconnect();
        mutations.disconnect();
    }
    fans.set(root, dispose);
    return dispose;
}

// Server-rendered hands are interactive as soon as the module loads. Fans
// mounted later (including the shop) use the same entry point from Leptos.
function boot() {
    document.querySelectorAll(".card-fan[data-initial]").forEach(fan);
}
if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", boot, { once: true });
} else {
    boot();
}

export function inspect(dialog, source) {
    dialog.showModal();
    const face = dialog.querySelector(".inspection-face");
    const origin = source?.querySelector(".game-card-stage") ?? source;
    const speed = tempo(dialog);
    const travel = speed && face.animate && origin?.isConnected;
    const rest = "translate3d(0,0,0) rotate(0deg) scale(1)";
    function fromOrigin() {
        const leaf = origin.closest(".card-leaf");
        if (!leaf) return offset(origin.getBoundingClientRect(), face.getBoundingClientRect());
        const m = new DOMMatrixReadOnly(getComputedStyle(leaf).transform);
        return offset(origin.getBoundingClientRect(), face.getBoundingClientRect(),
            Math.atan2(m.b, m.a) * 180 / Math.PI, origin.offsetWidth * Math.hypot(m.a, m.b));
    }
    if (travel) {
        face.animate([{ transform: fromOrigin() }, { transform: rest }], { duration: 220 * speed, easing });
    }
    let closing = false;
    function dismiss(event) {
        event.preventDefault();
        if (closing) return;
        closing = true;
        if (!travel || !origin.isConnected) {
            dialog.close();
            return;
        }
        const start = getComputedStyle(face).transform;
        // Measure the destination against the resting box, even mid-lift.
        for (const animation of face.getAnimations()) animation.cancel();
        const returnTrip = face.animate([{ transform: start === "none" ? rest : start }, { transform: fromOrigin() }],
            { duration: 180 * speed, easing, fill: "forwards" });
        returnTrip.onfinish = returnTrip.oncancel = () => dialog.close();
    }
    dialog.querySelector("form").addEventListener("submit", dismiss);
    dialog.addEventListener("cancel", dismiss);
    dialog.addEventListener("click", event => {
        // The native backdrop retargets clicks to the dialog. Its transparent
        // padding and gaps around the actions should dismiss the same way.
        if (event.target === dialog || event.target.matches(".inspect-actions")) {
            const disarm = dialog.querySelector("[data-disarm]");
            if (disarm) {
                event.preventDefault();
                disarm.click();
                return;
            }
            dismiss(event);
        }
    });
}
