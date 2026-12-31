# Cards as the player interface

Use the conventions of a tabletop game. Where a card sits tells you who has it and what it's doing. Moving it shows what changed. The layout at rest should make sense to a teammate who just opened the app.

## Give each fact a home

Before adding a banner, counter or explanation, check whether the card, pile or control the player is already looking at can carry that information. Repeat a fact in another view when it changes a decision there.

- **Deck.** Tap the stack to draw. The edges of the pile suggest how much stock remains. Show challenge count and capacity on the draw control. At capacity the stack stays visible with a short reason on the control. An empty deck leaves an empty space labelled “Empty”. These states explain different things.
- **Hand.** Swipe through a single row of challenges, inventory and active curses. Keep the centre card upright with its Studio title, category and reward visible. Put a marker on a mandatory challenge and show progress on that card. For *City Triangle*, two filled spaces out of three tell the team how far along they are. Tap to see which stop remains. If the claim page is blocked, link straight to that card.
- **Shop.** Lay power-ups face up with their price on each card. Keep the mystery curse deck face down with the spend, likely rarity and backfire risk together at the point of purchase. A successful purchase moves the card and updates the balance. A failed purchase explains why beside the control.
- **In play.** A curse affecting the team glows red in the fan and carries an Active seal. Its position stays marked even when scrolled out of view. Put the remaining time in the seal. A timed power-up uses a teal seal, and an accepted challenge shows its time left in amber. Keep urgent instructions visible there. Opening the card gives the full rules. The existing Feed handles history.

Keep plain language for decisions with consequences, unfamiliar rules and errors. Give markers accessible names and pair colour with shape or text. A player should be able to read the rules without deciphering an icon or watching a flip.

## Component boundaries

The [player screen](../src/ui/player.rs) places the shared hand below the HUD in portrait and beside it on short landscape screens. The [drawers](../src/ui/drawer.rs) open the scoreboard and log without replacing the hand.

| Responsibility | Shared UI | Feature code |
| --- | --- | --- |
| Face and back | [CardView](../crates/card-studio/src/card_view.rs) renders the pack artwork, template, fonts, resolved text and flip. | Supply the authorized card data. Keep game rules, requests and viewer permissions outside the renderer. |
| Placement | A hand or pile lays out keyed children and exposes a destination for motion. | Choose order, capacity, selection and the marker attached to each card. |
| Inspection | One view handles enlargement, readable content, dismissal and focus return. | Supply the relevant details and actions as children. The same challenge can offer **Lock** to a player and **Mark complete** to the GM. |
| Movement | A reusable transition takes a source, destination and face orientation. It owns animation and cleanup. | Decide which confirmed change merits movement. Keep purchases, rewards and curse handling in their respective features. |

Reuse the [live game clock](../src/ui/live_game.rs), [effect timer and rules](../src/ui/game_log.rs) and existing tab navigation. Keep one selected instance ID and read its current state from the authorized resource so an open card reflects a teammate's progress. Avoid copying card state into the animation or adding a renderer flag for every new game mechanic.

## Using the shared table

The [table components](../crates/card-studio/src/card_table.rs) render the same hand, piles, shops and inspector in each host. The [wire model](../crates/card-studio/src/card_table/model.rs) separates the pack artwork from a team's changing state.

1. Provide the game's `StoredValue<CardCatalog>` as Leptos context and render `CatalogFonts` once. Each face selects its pack's templates, fonts, channels and asset URL.
2. Pass a reactive `TableState` to `HandTable`. Give each acquisition its own `instance_id`. Keep that ID through acceptance, approvals and pauses so the same card stays focused. A reshuffled card gets a new ID. Use `TableState::supersedes` for successive snapshots of the same team.
3. Construct faces with `CardFace::new`, which resolves rolled text and projects only [player-facing fields](../crates/card-studio/src/card_table/face.rs). The host must withhold unrevealed instructions and proof details before creating the face. Use `CardStatus::for_card` to derive checkpoint availability from the approvals for that instance.
4. Supply the clock, pause state, balance, selection and error signals. The Details button opens a scrollable text view of the task, proof and rewards. The separate checklist shows payouts and remaining stops. The GM reviews each payout before approval. Handle draw, purchase, checkpoint and appeal requests through `TableActions`. On a player's table, a card that waits for proof is swiped up, or its tab tapped, to send it: `TableCard::ask` says which step the tab offers, a card with several open steps offers its list instead, and `TableActions::checkpoint` gets the step's id (`default` for a card's single proof, `PlayerCard::proof`). Steps have rows; a single proof has a side of its own only for a verdict. Both show the latest attempt from `CardStatus::attempts`, as the rings in the fan do. Supply role-specific buttons through `card_actions` and extra inspector controls through `inspector_extra`.

The [lab adapter](../crates/card-lab/src/state.rs) uses local fixtures, a simulated clock and deterministic shop outcomes. The lab can read the whole sample pack. A live host must build authorized faces on the server and keep balances on the scoreboard.

## What the player sees

| Moment | Motion | What stays visible |
| --- | --- | --- |
| Draw a challenge | The top card lifts off the deck face down, travels in a shallow arc and turns face up as it settles into the new space. Neighbouring cards slide aside. | The new card's title, reward and proof type. Tap to read it. |
| Receive several cards | Stagger the deals slightly and settle them together. Try a short fan for a starting hand. | The hand count can go above the limit for rewards. All cards remain reachable. |
| Inspect a card | Tap to lift the card from its slot into a large, front-facing view. Close to return it to the same place. Give flipping a separate control. | Full instructions, proof requirements, rewards, checkpoint progress and available actions in readable text. |
| Buy a mystery curse | Choose a spend below the face-down card. A run of card backs slows to a stop. The selected card turns over and joins the fan. | The updated balance and the card in the team's inventory. |
| Receive a curse | A curse back enters from off screen, turns over and pauses face up. A backfire ends the shop shuffle with a glowing reveal and awards no playable card. | The curse lands in the same hand with a glow and Active seal. The player can reopen the details. |
| Lock in a mandatory challenge | The notice opens the team’s challenges in a fan with none chosen. Tap one, then swipe it up. It stays up and gains its padlock. | Show the lock and remaining steps on the card, with a direct route from the notice above the table and from the claim page. Keep immunity and the challenge lock distinct. |

M4 can exercise the incoming curse sequence with shop backfires. M6 can reuse it for player-cast curses. If another task is open, show a compact alert with a **View curse** action. Don't take over the screen or open a drawer or another card on the player's behalf.

## First prototype

Run `npm run build` from the project root if shared styles changed, then run `cargo leptos watch` inside [`crates/card-lab`](../crates/card-lab/) and open [the card lab](http://localhost:3004). The standalone sandbox uses the [illustrated sample pack](../artwork/gps-tag-art/), the shared renderer and one horizontally scrolling fan, completely separate from `gps-tag-server`. It has its own local state. Refreshing resets it. There is no login or running game requirement.

- The hand opens with **City Triangle** centered. Swipe the fan or use the arrows. The fan pose is CSS, so swiping and tilting work before the app loads. The arrows, dots and keyboard arrive with the app. Browsers without `scroll-initial-target` open on the first card until then. Tap a card to inspect it. Tap the face of **City Triangle** to see its checkpoints. **Toggle claim lock** changes whether the claim unlock instruction and lock appear. The approved checkpoint IDs stay the same. **Flip** shows the back.
- Draw twice. Inspect both copies of **Scavenger Find** and check their different items. The challenge count should reach 5/5. Choose **Grant reward** from the sliders menu to test overflow.
- Buy a curse from the dark stack. Enter a whole-dollar amount or move the slider to see the likely rarity and backfire risk in words. The controls sit below the artwork in portrait and alongside it in landscape. Use the sliders menu to choose a fixed test outcome before buying. **Backfire** charges the chosen spend and reveals one active curse. A successful draw gives a playable curse.
- Open the gold stack and swipe through the power-ups. Swipe one up to buy it; let go early and it settles back. The card in the middle has a **Buy** tab hanging off its bottom edge, and a swipe can start on it. Tap a card to choose it first, and anywhere off it to cancel. A card that can't be bought stays put, and its tab says why. Buy **Dowsing** twice, then open one copy in the hand and swipe it up to use it, to compare its countdown with the unused copy. **Echo** and **Farsighted** give sample answers. A curse swiped up from the hand leaves as if played on another team. With a keyboard, Tab reaches the same action as a button.
- Tap **City Triangle** and swipe it up: its tab names the unfinished stop, which can also be picked from its checkpoints. The lab simulates immediate proof approval. The last approval frees a hand slot, clears the claim lock and awards the reward. Completing **Scavenger Find** also deals a risk-free curse while stock lasts.
- **Public Gym** awards two minutes when completed and has no deadline. Choose **Timed challenge** in the sliders menu for **Quick Snap**, a separate cash challenge with a three-minute deadline that starts on acceptance. Its title, reward and time limit are visible from the deal. The task appears only after the team accepts that copy. Its duration is a lab setting until the pack supports acceptance deadlines. **Not It curse** in the sliders menu assigns a separate required challenge with the curse’s three-minute deadline. A missed deadline removes that example without a reward. The lab does not simulate penalties.
- Try **Pause**, **Resume** and **+1 minute** from the sliders menu. Check that timers agree between the hand and inspection. Expiring a card closes its inspection and leaves other cards alone.
- Open the sliders menu while inspecting a challenge to simulate a teammate update or an incoming curse. The incoming reveal waits until you close the current card. The default speed is slow. The system reduced-motion preference takes priority.
- Keep the standalone [lab sandbox](../crates/card-lab/src/lab.rs) separate from the reusable [fan and inspection components](../crates/card-studio/src/card_motion.rs) and [motion controller](../crates/card-studio/src/card_motion/browser.rs) and [motion styles](../style/card-motion.css). Run the [touch tests](../crates/card-lab/tests/card-lab.spec.ts) with `NODE_PATH=end2end/node_modules end2end/node_modules/.bin/playwright test -c crates/card-lab/tests/playwright.config.cjs` while the Card Lab is running.

The live game shows the same table with no tabs: the scoreboard and log are side drawers, opened by tapping their handles rather than by swiping, so the fan has the only horizontal gesture. The [live card test](../end2end/tests/cards.spec.ts) drives the real player and GM screens with touch, at 320 px and 375 px wide and in landscape, with a teammate watching with motion on. Run it with `npx playwright test` in `end2end` after `cargo leptos build`.

## Rendering and timing

Use the shared [CardView](../crates/card-studio/src/card_view.rs) and its controlled `show_back` state. It already has two faces, perspective, hidden reverse faces and a flip transition in [Card Studio's stylesheet](../crates/card-studio/style/studio.css). Preserve the Studio's existing click-to-flip behaviour.

- Put translation, scale and a small tilt on an outer wrapper. Let the inner card own the flip. Use a slight change in shadow opacity to suggest lift. Settle the card flat so text stays sharp.
- Measure the deck and final slot in viewport coordinates before starting. Reserve the slot in the layout. Animate a temporary, non-interactive copy in a fixed layer outside the [card fan](../crates/card-studio/src/card_motion.rs), where scrolling cannot clip it. Hide the duplicate from assistive technology.
- Let the browser run the motion. The fan pose is a scroll-driven CSS animation sampled from the pose formula, so it moves in step with the native scroll without script. Arrivals, the curse shuffle and inspection are CSS keyframes. Rust measures each path once, passes it in as custom properties and cleans up when the animation finishes. If the page scrolls or resizes while a card is on its way in, as when a phone's keyboard closes after a purchase, Rust measures the path again and the card carries on to its new place. A touch still ends the motion at once. Never update the pose from scroll events. When a card leaves, its width becomes a margin that closes, and a growing leading spacer keeps the focused card still. View timelines ignore transforms, so move cards with layout or scrolling, never a slot transform. Animate transforms and opacity, and avoid per-frame Leptos updates or layout reads. Browsers without scroll-driven animations (Firefox before 159) show a flat fan that still scrolls and snaps. If the destination is off screen, use a visible tab indicator or skip the travel. On scroll, resize, rotation or tab change, cancel safely and show the final layout. Clean up the temporary copy on cancellation and unmount.
- **Starting values to test** — try a 450 ms deal with the flip overlapping the flight, 70 ms between cards, a 220 ms inspection lift and a slightly slower 500 ms curse turn. Let the player control reading time. Keep skip and close responsive throughout. These are the base durations. The shared `--card-tempo` multiplier on `:root` in [the motion styles](../crates/card-studio/style/motion.css) defaults to slow motion (2.5×), so live tables run each one two and a half times longer. A host can set its own tempo, as the Card Lab's motion menu does.

## Live game behaviour

- Use stable hand instance IDs. Two copies of one definition can have different rolled values and progress. Key a reveal by the acquisition or effect instance so the action response and subsequent SSE refresh can't animate it twice.
- Start a purchase reveal only after server confirmation. A failed purchase leaves the deck and balance untouched. Use team-scoped invalidation and authorized reads for teammate updates. On initial load, reconnect or return from the background, show the current state without replaying old deals.
- Render only what the viewer is allowed to know. For live timed challenges, withhold the task and proof details on the server until the team accepts. The development lab uses local sample data. A face-down card still has a front in the DOM. Never send private GM notes, another team's hand or a hidden caster to the client. Other teams get the anonymous active-hostile indicator.
- Apply balances, locks, instructions and timers immediately. Gameplay never waits for an animation callback. Future notice acknowledgements must reflect a visible, readable prompt, even when motion is skipped.

## Mobile checks before rollout

- [ ] Open a populated hand with motion off and no introductory text. Can a player find where to draw, identify the mandatory challenge and tell what remains? Remove any repeated cue that adds no information or action. Check again with a screen reader.
- [ ] Exercise narrow and tall phones in Playwright with touch enabled in Chromium and WebKit. On physical iOS Safari and Android Chrome, check frame pacing, text sharpness mid-flip, safe areas and browser toolbar changes. Aim for smooth 60 fps on a mid-range phone.
- [ ] Swipe the fan, use both drawer handles and scroll vertically starting on a card. Neither gesture should open it. Try rapid taps, rotation mid-deal, long hands, a full hand, an empty deck and slow artwork loading. Check for duplicate cards, blank faces, layout jumps or stranded overlays.
- [ ] Verify long titles, different aspect ratios, large text and a multi-part reward. Keep the full text available independently of the fitted artwork. Use touch targets at least 44 CSS px across and tall.
- [ ] With reduced motion, show the result immediately without travel, tilt or flips. Check keyboard activation, focus return after inspection and a single screen-reader announcement per outcome.
- [ ] With two teammates, test simultaneous purchases, delayed and duplicate updates, pause, reconnect and a curse expiring during inspection. Confirm the final hand, cash, active effects and claim eligibility agree on both devices.
