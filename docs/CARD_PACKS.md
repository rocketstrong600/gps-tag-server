# Card Packs, Templates & Verification Spec

This document specifies the self-contained **Card Pack** format, shared artwork/typography templates, **Decision Model + Gamemaster** verification schema, SQLite runtime snapshotting, and the **Card Studio** (`/admin/packs`) authoring workflow for `gps-tag-server`.

---

## 1. Design Goals

1. **Human-editable & shareable:** Every pack is a self-contained directory under `Config.toml`'s `packs_dir` (default `"packs"`) using clean, hand-editable TOML plus local image/font assets. Any pack can be zipped (`.zip` / `.gtpack`), shared, or tracked in Git without external dependencies.
2. **Card Studio first-class:** The Gamemaster UI (`/admin/packs`) reads and writes the exact same TOML + asset layout, providing live card previews, artwork/font uploads, text-region tuning, and `.zip` import/export.
3. **Stable active games:** When a game starts, enabled packs are **snapshotted into SQLite** (`game_card_templates`, `game_cards`). Editing or deleting a pack on disk never breaks a running game or a completed game's history; the Gamemaster brings edits into a running game by refreshing it (see §8).
4. **Shared artwork & proportional typography:** Cards reuse pack-local front/back templates with `%` text regions and CSS Container Query (`cqh`/`cqw`) font hints, so the exact same `CardView` component renders crisply at any size (hand tray, modal, spectator feed, or Card Studio).
5. **Declarative first, WASM when needed:** Challenges, economy rewards, verification rules, and standard curses/power-ups are defined declaratively in TOML; bespoke game/sensor mechanics can hook into `wasmi` without requiring every pack to compile Rust.

---

## 2. Directory Layout & Archive Format

```text
packs/
  melbourne-base/
    pack.toml              # Metadata, pack-local fonts, shared card templates
    cards.toml             # All card definitions (or split into cards/*.toml)
    assets/
      back_challenge.png   # Shared card back artwork
      back_curse.png
      front_tourist.png    # Shared front frame artwork
      front_curse.png
      fonts/
        Cinzel-Bold.woff2  # Optional pack-bundled webfont (.woff2 / .ttf)
        Cinzel-OFL.txt     # The font's licence, if it requires one to travel with it
```

- **Pack ID:** The directory name (`[a-z0-9_-]+`, e.g. `melbourne-base`).
- **Asset URLs:** Served by `gps-tag-server` to the Gamemaster at `GET /api/packs/{pack_id}/assets/{rel_path}` with strict path-traversal & canonical symlink containment checks (matching `src/server/audio.rs`).
- **`.zip` Import/Export:** Exporting zips the pack directory cleanly; importing validates `pack.toml`, all referenced assets, file-size limits, and card schemas before extracting atomically into `packs_dir`.

---

## 3. `pack.toml` — Metadata, Fonts & Shared Templates

```toml
schema_version = 1

[pack]
id = "melbourne-base"
name = "Melbourne Base Pack"
version = "1.0.0"
author = "Ethan"
description = "Core challenges, curses, and power-ups for city-wide GPS Tag."
# Optional default toggle when creating new games
enabled_by_default = true

# Optional pack-local webfonts (served from assets/ and auto-registered via @font-face)
[fonts]
display = { file = "assets/fonts/Cinzel-Bold.woff2", weight = "700" }
body    = { file = "assets/fonts/Inter-Regular.woff2", weight = "400" }
# The built-in "sans", "serif" and "mono" keys use whatever the device has, so
# lines wrap differently on each phone. Bundle fonts for a consistent card.

# Curse channels: group mutually exclusive curses and apply per-channel cooldowns.
# Only curses have a channel.
# User-friendly `name` and `description` are displayed directly in the player UI & Cast Modal.
# Built-in defaults exist for `box_movement`, `task_prompt`, and `disruption`; packs can
# override them or define additional custom channels.
[channels.box_movement]
name          = "Box Movement"
description   = "Restricts how the Hunted team can move or handle The Box."
icon          = "box"          # optional icon key for UI chips
color         = "#ef4444"      # accent hex color for badges & status strips
applies_to    = "all"          # all (default) | hunted | none (GM can override per game)
max_active    = 1              # max simultaneous active curses in this channel
cooldown_secs = 180            # pause-aware breather after a curse in this channel ends
clears_on_handoff = true       # end these curses and reset the cooldown when The Box changes hands

[channels.task_prompt]
name          = "Photo & Task"
description   = "Requires the target to complete a timed photo, video, or location prompt."
icon          = "camera"
color         = "#f59e0b"
applies_to    = "all"
max_active    = 1
cooldown_secs = 120

[channels.disruption]
name          = "Disruption"
description   = "Interferes with power-ups, cards, or team actions."
icon          = "bolt"
color         = "#a855f7"
applies_to    = "all"
max_active    = 1
cooldown_secs = 90

# Shared card templates: many cards reference the same front/back artwork + text layout.
[templates.challenge_tourist]
front_image  = "assets/front_tourist.png"
back_image   = "assets/back_challenge.png"
aspect_ratio = "5:7"    # width:height CSS aspect-ratio (standard poker/tarot ~5:7)

# All coordinates are percentages (0..=100) of the card frame.
# Font sizes use `size_cqh` (% of card height via CSS container-type: size)
# so typography scales pixel-proportionally at any card width.
[templates.challenge_tourist.regions.category]
x = 12; y = 4; w = 76; h = 6
font = "display"        # key in [fonts], or built-in: "sans" | "serif" | "mono"
size_cqh = 2.6
weight = 700
align = "center"        # left | center | right
valign = "middle"       # top | middle | bottom
transform = "uppercase" # none | uppercase | lowercase | capitalize
letter_spacing = "0.08em"
color = "#bae6fd"

[templates.challenge_tourist.regions.title]
x = 10; y = 11; w = 80; h = 12
font = "display"
size_cqh = 4.6
weight = 700
align = "center"
valign = "middle"
line_height = 1.15
color = "#f8fafc"
shadow = "0 1px 3px rgba(0, 0, 0, 0.85)"

[templates.challenge_tourist.regions.body]
x = 10; y = 26; w = 80; h = 50
font = "body"
size_cqh = 3.2
weight = 400
align = "left"
valign = "top"
line_height = 1.35
color = "#e2e8f0"
overflow = "shrink"     # shrink | scroll | ellipsis

[templates.challenge_tourist.regions.badge]
x = 64; y = 82; w = 26; h = 10
font = "mono"
size_cqh = 4.0
weight = 700
align = "right"
valign = "middle"
color = "#34d399"
```

### Supported Region & Font Hints

| Field | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `x`, `y`, `w`, `h` | `f32` (`0..=100`) | *required* | Region box in `%` of card width/height |
| `font` | `string` | `"sans"` | Key in `[fonts]` or built-in `"sans"`, `"serif"`, `"mono"` |
| `size_cqh` | `f32` | `3.2` | Font size in `%` of card height (`cqh` container unit) |
| `min_size_cqh` | `f32` | `2.0` | Floor when `overflow = "shrink"` |
| `weight` | `u16` | `400` | CSS font-weight (`100..=900`) |
| `italic` | `bool` | `false` | Italic style |
| `align` | `enum` | `"left"` | `"left"` \| `"center"` \| `"right"` |
| `valign` | `enum` | `"top"` | `"top"` \| `"middle"` \| `"bottom"` |
| `transform` | `enum` | `"none"` | `"none"` \| `"uppercase"` \| `"lowercase"` \| `"capitalize"` |
| `line_height` | `f32` | `1.3` | CSS line-height multiplier |
| `letter_spacing` | `string` | `"normal"` | CSS letter-spacing (e.g. `"0.05em"`) |
| `color` | `string` | `"#f8fafc"` | Hex/CSS text color |
| `shadow` | `string?` | `None` | Optional CSS `text-shadow` for contrast over artwork |
| `overflow` | `enum` | `"shrink"` | `"shrink"` \| `"scroll"` \| `"ellipsis"` |


### Details Face

A challenge shows its checkpoints, or its single proof, when the player taps
**Checkpoints**. A template can give it a details face to turn to: its own
artwork, drawn with a large clear area, and its own text regions. The
`checkpoints` region marks where the list goes. Its font, size, colour and
shadow style the list, and the list scrolls when it doesn't fit. Without a
details face, or without a `checkpoints` region, the list shows on a plain
panel over the front.

```toml
[templates.challenge_tourist.details]
image = "assets/details_tourist.svg"

[templates.challenge_tourist.details.regions.title]
x = 12; y = 9; w = 76; h = 6
font = "inter_extrabold"
size_cqh = 4.2
align = "center"
color = "#000000"

[templates.challenge_tourist.details.regions.checkpoints]
x = 18; y = 16.5; w = 70; h = 74
font = "inter"
size_cqh = 3.0
color = "#000000"
shadow = "0 0 0.25em #fff"
overflow = "scroll"
```

#### Readings

What a card tells its team is drawn on the card itself: *Echo*'s map, the ring
around you for *Farsighted* and *Nearsighted*, *Thermometer*'s scale, the place
*Take-Out* names, the photo or location another team sent for a *Scrying* or
*Radar*. It goes on the details face, in a `reading` region:

```toml
[templates.powerup.details.regions.reading]
x = 14; y = 20.5; w = 69; h = 60
font = "inter"
size_cqh = 2.9
align = "center"
color = "#000000"
```

Without a `reading` region it takes the `checkpoints` region's place. Without a
details face it goes on a see-through sheet over the front, under the card's
title.

The ink follows the artwork: each card measures how bright its art is under the
region, then draws in dark ink on light art and light ink on dark art. `color`
is used when it suits the art, and is otherwise replaced. Maps come in a light
and a dark style to match.

In Card Studio, choose **Details artwork** on the Templates tab, then switch
**Text regions** to **Details** to lay it out. The preview shows the sample
card's steps.

---

## 4. `cards.toml` — Card Definitions & Effects

Cards can live in a single `cards.toml` or split across `cards/*.toml` (e.g. `cards/challenges.toml`, `cards/curses.toml`, `cards/powerups.toml`). Every `[[cards]]` entry shares the same base envelope:

```toml
[[cards]]
id       = "tourist-statue-selfie"   # unique within pack
kind     = "challenge"               # challenge | curse | powerup
category = "Tourist"
template = "challenge_tourist"
# Optional per-card artwork overrides (reuses template regions!)
# front_image = "assets/custom_statue.png"
# back_image  = "assets/back_challenge.png"
# Template regions NOT drawn on this card because the art already shows them
# (e.g. a title or symbol painted into the image). "channel" hides the floating
# curse-channel chip. The text is still used for screen readers, lists and AI checks.
# hide_regions = ["title", "badge"]

title    = "Strike a Pose"
body     = "Find a public statue and mimic its pose with at least two teammates in frame."
# badge  = "$50"                     # optional: leave it out and the card shows its reward (see below)
copies   = 1                         # stock: copies of this card in the whole game (default 1)
tags     = ["outdoor", "travel"]

[cards.economy]
reward_cash      = 50                # cash reward on verified completion
reward_time_secs = 0                 # optional bonus score seconds
# cost_cash      = 40                # power-ups only: the price to buy one

[cards.verify]
capture         = "photo"            # none | photo | video | audio | gps | text
camera_facing   = "any"              # environment | user | any
require_gps     = false              # attach player's live browser GPS to submission
reviewer        = "ai_with_gm_fallback"  # ai_with_gm_fallback | gm_only | auto_gps | honor
anti_spoof      = true               # adds the built-in live-capture check (photo & video)
pass_confidence = 0.85               # optional card default: how sure of "yes" to pass
fail_confidence = 0.90               # optional card default: how sure of "no" to fail
allow_appeal    = true               # player may escalate an AI rejection to Gamemaster
gm_notes        = "Be lenient on exact pose as long as it's clearly a real public statue."

# Each check is one yes/no question the Decision Model answers about the evidence.
# Questions are answered independently, so each must be complete on its own.
[[cards.verify.checks]]
id        = "public-statue"
question  = "Is a real public statue clearly visible in the photo?"
yes_means = "A physical statue or monument standing in a public place."     # optional, with no_means
no_means  = "No statue, or a statue shown on a screen, poster or printout."

[[cards.verify.checks]]
id       = "two-people"
question = "Are at least two people clearly visible in the photo?"

[[cards.verify.checks]]
id              = "copying-pose"
question        = "Are the people in the photo copying the pose of the statue?"
pass_confidence = 0.75               # per-check override: more lenient on the pose
```

### Fields by Card Type

A game's card types and their rules are in a file of their own ([The Card Game File](CARD_GAME.md)); this document describes GPS Tag's. Each type uses some fields and not others. The validator warns about a field that has no effect on that type, and errors when a required one is missing.

| Field | Challenge | Curse | Power-up |
| --- | --- | --- | --- |
| `rarity` (1..=100) | — | **required**: the Curse Shop's odds (not on a standing card) | — |
| `copies` (default 1) | stock in the deck | stock in the deck | — (power-ups never run out) |
| `can_backfire` (default `true`) | — | opt out of hitting a Curse Shop buyer | — |
| `standing` (default `false`) | — | optional: `true` puts it in every team's hand instead of the deck ([Standing cards](#example-standing-card-photo-tag)) | — |
| `play_verb` | — | optional: the word on the swipe cue of a held-up card (default `"Play"`) | optional, as for curses |
| `channel` | — | optional [curse channel](#curse-channels--per-channel-cooldowns-anti-swamping) | — |
| `used_by` | — | — | **required**: `"hunter"`, `"hunted"` or `"any"` |
| `economy.cost_cash` | — | — (curses are bought through the Curse Shop) | the price |
| `[cards.targeting]` | not allowed | **required** | optional |
| `[[cards.effects]]` | not allowed | yes | yes |

**Stock and the discard pile.** Challenges and curses are dealt from per-game decks that hold `copies` of each card. A used card goes to that deck's discard pile, and the discard pile is shuffled back in when the deck runs out. A team can also throw away a challenge it doesn't have to do, or a curse it hasn't played, for that kind's discard fee in Setup. Power-ups are bought, not drawn, so `copies` has no effect on them.

**Badges.** `badge` is an optional override for the template's `badge` region. When a card leaves it out, the card shows:

- **Challenge:** the cash it pays. That is `economy.reward_cash`, plus every checkpoint's `reward_cash`, plus `add_cash` actions in `[[cards.on_complete]]` that pay your own team. If the card has a verify `choice` (see [Judging Checks](#judging-checks)), it shows a range such as `$40–$100`. A challenge that pays only time shows `+N min`.
- **Curse:** its rarity, e.g. `R75`.
- **Power-up:** its price, e.g. `$65`.

Set `badge` only when the card needs different wording (for example `"$40 + Curse"`). Otherwise the badge can't drift away from the real reward.

### Who Plays a Card, and on Whom

A curse says which team it is played on in `[cards.targeting]`. So does a power-up that reaches another team. Every power-up also says who may buy and play it with `used_by`. Challenges have no target: the team that holds a challenge completes it.

```toml
[cards.targeting]
target        = "hunted"   # see the table below
deadline_secs = 180        # only when the target must send proof (see below)
not_during_tag_immunity = true  # optional, "hunted" only: wait out tag immunity like a tag
```

| `target` | Who it lands on | Curses | Power-ups |
| --- | --- | --- | --- |
| `"none"` (default) | Nobody: the card only helps the player's team | — | yes |
| `"hunted"` | Whoever holds The Box | yes | yes |
| `"hunter"` | A Hunter team the player picks | yes | yes |
| `"any_team"` | Any other team the player picks | yes | yes |
| `"all_hunters"` | Every Hunter team at once (e.g. *Radar*) | — | yes |

**Backfire.** A curse bought in the Curse Shop can backfire on the buyer only when `can_backfire` is on and its `target` could hit the buyer's role. A Hunter buying a `"hunted"`-only curse such as *Fragile Box* is never cursed with it. A backfire plays the curse on the buyer as if another team had cast it, with no caster to name or reward. It never picks a curse already in play on the buyer. It makes the caster's choices at random: a `direction` or `distance` within the input's `min`/`max`, another team for `target_team` and `swap_hands`, and one of the buyer's own loose challenges for `own_hand_card` and `assign_challenge` (a backfired *Not It* puts that challenge on the buyer's clock where it is). A curse whose choices can't be made at random can't backfire: one with a `text` input or a `distance` with no `max`, or one that needs a loose challenge or another team that the buyer doesn't have right now.

**Tag immunity.** With `not_during_tag_immunity = true`, a card played on the Hunted can't be played while their tag immunity runs, just as they can't be tagged. Without it, tag immunity doesn't hold a card back.

**Deadlines.** A curse or power-up that asks its target for proof (it has `[cards.verify]`, `[[cards.checkpoints]]` or an `assign_challenge` effect) needs a target and `deadline_secs`. That is how long the target has to send proof. Proof sent in time counts even if it's approved after the deadline (a rejection then misses it, unless an appeal of that attempt wins); proof sent later doesn't count. A clip that began uploading in time gets 10 minutes to arrive, and after an automatic rejection the team has 2 minutes to appeal. The deadline waits no longer than that: it runs out as soon as the upload fails, the Gamemaster turns the proof down, or the time to appeal is up. Doing it in time spares the team the `on_expire` penalty. A card played for proof pays nothing else; an assigned challenge still pays its own reward. The countdown starts once there is evidence the team has seen the card: a text gets through, a call is answered, or someone on the team has the app open. With `all_hunters`, each team's countdown starts separately. A deadline on a card with nothing to prove is an error. Effects keep their own `duration_secs`, which is how long the effect lasts.

**Who actions affect.** Actions (`add_cash`, `add_time_secs`, `place_call`, `send_sms`) take an optional `to`:

| `to` | Recipient |
| --- | --- |
| `"self"` | The team that played or completed the card |
| `"target"` | The team the card was played on |
| `"hunted"` | Whoever holds The Box when the action runs |
| `"all_hunters"` | Every Hunter team |

Leave `to` out to use the default: `[[cards.on_complete]]` and `on_choose` go to `"self"`. `[[cards.on_play]]`, `[[cards.on_violation]]` and `[[cards.on_expire]]` go to `"target"` (or `"self"` on a card with no target). An `on_expire` penalty runs once for each target team that missed its deadline. Because recipients follow the play rather than a role, a penalty on *Scrying* still lands on the team that was asked, even if The Box has changed hands since.

### Example: Standing Card (`Photo Tag`)

A curse with `standing = true` isn't in the deck. When the game includes it, every team holds one copy all game, and playing it doesn't use it up. It has no rarity, stock or Curse Shop price, never backfires, doesn't count toward hand limits and can't be granted or removed. In Setup the Gamemaster can switch each standing card in the enabled packs off for that game.

A standing card's `[cards.verify]` is how the player plays it. Swiping it up opens the capture for that proof (a photo, a clip, a typed answer or a location), and the card's effects and `on_play` actions land on the Hunted once the proof is approved. So a standing card targets `"hunted"`, has one `[cards.verify]` and no checkpoints, play inputs, vars, `[cards.usage]` or `deadline_secs`, and needs effects or `on_play` actions. It pays nothing, so it has no reward, `on_complete` actions or verify `choice`. The proof can't be sent by the team holding The Box, or while nobody holds it. The play lands only if the same team has held The Box since the proof was sent. Otherwise the attempt shows that it was approved but didn't land.

Everything else comes from fields any card can use:

- `channel` works as for any curse: the capture stays shut while that channel is busy or cooling down on the Hunted, and a play with a lasting effect counts toward the channel, whose cooldown starts when its last curse there ends.
- `targeting.not_during_tag_immunity = true` keeps the capture shut while the Hunted's tag immunity runs.
- `verify.lands_within_secs` is how soon the proof must be approved. Game time counts, so time paused doesn't. Unset, a late approval still lands. Only a standing card's proof uses it.
- `play_verb` sets the swipe's word, so *Photo Tag*'s cue says "Tag".

*Photo Tag* puts them together:

```toml
[[cards]]
id       = "photo-tag"
kind     = "curse"
category = "Hunted"
channel  = "box_movement"   # shares the movement curses' limit and cooldown
template = "curse"
title    = "Photo Tag"
body     = "Photograph the Hunted with The Box. Once it's approved, they have 15 seconds to put it down. If it moves in the next minute, they lose 2 minutes."
standing  = true            # in every hand all game: no rarity, copies or shop
play_verb = "Tag"           # the word on the swipe cue

[cards.targeting]
target = "hunted"           # no deadline_secs: the proof is the player's own
not_during_tag_immunity = true

[cards.verify]
capture      = "photo"
require_gps  = true
gps_rule     = { kind = "within_box_m", radius_m = 150.0 }
lands_within_secs = 120     # later than this, The Box may well be somewhere else
reviewer     = "ai_with_gm_fallback"
context      = "The Box is a purple case, a little bigger than a smartphone, with a pink streamer."
allow_appeal = false        # an appeal would be decided too late to land

[[cards.verify.checks]]
id       = "box"
question = "Is The Box in the photo?"

[[cards.effects]]
type          = "box_dont_move"
warmup_secs   = 15
duration_secs = 60          # the freeze
max_accel_mg  = 250

[[cards.on_violation]]      # moving The Box early ends the freeze, so it costs something
type   = "add_time_secs"
delta  = -120
reason = "Moved after a Photo Tag"
```

With `gps_rule = within_box_m`, an AI approval goes to the Gamemaster instead when the player's location and The Box's fix are close enough in time to compare (as for `auto_gps`) and clearly put them more than `radius_m` apart.

### Example: Hardware-Backed Curse Card (`Fragile Box`)

```toml
[[cards]]
id           = "curse-fragile-box"
kind         = "curse"
category     = "Curse"
channel      = "box_movement"        # key from [channels.*] (shown to players by its friendly name: "Box Movement")
template     = "curse_red"
title        = "Fragile Box"
body         = "For 5 minutes, any sharp bump to The Box costs the Hunted team 2 minutes of hold time."
rarity       = 75                    # high rarity (1..=100): favoured by bigger Curse Shop spends; badge shows "R75"
can_backfire = false                 # optional opt-out; a Hunter buyer could never be hit by a "hunted" curse anyway
copies       = 2                     # stock

[cards.targeting]
target = "hunted"                    # hunted | hunter | any_team (curses)

[[cards.effects]]
type              = "box_fragile"    # dispatches BoxCommand::StartCurse(FragileBox) + timed_effects row
warmup_secs       = 15
duration_secs     = 300
max_accel_mg      = 1200
max_gyro_dps      = 0
ends_on_violation = false            # keep running after a bump (default false; box_dont_move defaults to true)

[[cards.on_play]]
type         = "place_call"          # intimidating VoLTE call via comms_queue; `to` defaults to the target
clip         = "fragile_box.wav"
fallback_sms = "CURSE: Fragile Box active in 15 seconds — handle The Box gently for 5 minutes!"

[[cards.on_violation]]
type   = "add_time_secs"             # `to` defaults to the target: the team that was cursed
delta  = -120
reason = "Fragile Box shock violation"
```

The three Box curses are `box_fragile`, `box_dont_move` and `box_speed_limit`. They need a curse aimed at `"hunted"`, and they belong in a channel with `clears_on_handoff = true` so a new Hunted never inherits them (the built-in `box_movement` channel has it). `[[cards.on_violation]]` runs when one is broken. The Box reports that itself. The Gamemaster can also call it with **Broken** beside the curse in the Log, which ends the curse. That's the only way a `stranded` curse with no `get_back_secs` is broken.

**Road checks (an experiment).** With `get_back_secs`, `stranded` watches The Box's GPS against OpenStreetMap's streets. The team has crossed once the whole circle of error around a fix is past the road. The Box then beeps, faster and faster, for `get_back_secs`, and their card counts down with it. A fix that may be back on their side stops it. If there's none by the end, the curse is broken: `on_violation` runs and it ends. Nothing is judged while The Box has no signal or its ribbon is out, or until the streets around it are saved, which happens while a game with the card is on. Driveways, car parks and paths don't count, and nor does going round the end of a dead-end street.

### Example: Video + Audio Challenge (`Traffic Light Beeping`)

```toml
[[cards]]
id       = "get-to-work-crosswalk"
kind     = "challenge"
category = "Get to Work"
template = "challenge_amber"
title    = "Beat the Light"
body     = "Record a short video with audio of a pedestrian crossing signal beeping while you dance to the beat."
copies   = 1

[cards.economy]
reward_cash = 60

[cards.verify]
capture       = "video"
audio         = true
min_secs      = 3
max_secs      = 12
camera_facing = "any"
reviewer      = "ai_with_gm_fallback"
anti_spoof    = true
allow_appeal  = true

[[cards.verify.checks]]
id       = "crossing-beeps"
question = "Can you hear the beeping of a pedestrian crossing signal in the recording?"

[[cards.verify.checks]]
id              = "dancing"
question        = "Is a person dancing in time with the beeping?"
pass_confidence = 0.75
```

### Example: Multi-Checkpoint Challenge (`Treasure Hunt` / Multi-Part)

Cards with multiple independent steps use `[[cards.checkpoints]]` instead of a single `[cards.verify]` block. Each checkpoint runs through the exact same live capture + Decision Model / Gamemaster pipeline independently, so a rejected checkpoint only requires retrying that step without losing completed progress:

```toml
[[cards]]
id              = "treasure-city-triangle"
kind            = "challenge"
category        = "Treasure Hunt"
template        = "challenge_tourist"
title           = "City Triangle"
body            = "Photograph your team at all three landmarks in any order."
copies          = 1
checkpoint_mode = "any_order"        # any_order | sequential

[cards.economy]
reward_cash = 120                    # granted once all checkpoints are Approved (badge: "$120")

[[cards.checkpoints]]
id    = "flinders-clocks"
label = "Flinders St Station Clocks"
# reward_cash = 20                   # optional partial payout per checkpoint
[cards.checkpoints.verify]
capture  = "photo"
reviewer = "ai_with_gm_fallback"
context  = "The photo was taken in central Melbourne, Australia."
[[cards.checkpoints.verify.checks]]
id       = "station-clocks"
question = "Does the photo show the row of clocks above the entrance of Flinders Street Station?"
[[cards.checkpoints.verify.checks]]
id       = "person"
question = "Is at least one person standing under the clocks?"

[[cards.checkpoints]]
id    = "state-library"
label = "State Library"
[cards.checkpoints.verify]
capture  = "photo"
reviewer = "ai_with_gm_fallback"
context  = "The photo was taken in central Melbourne, Australia."
[[cards.checkpoints.verify.checks]]
id       = "library"
question = "Is the State Library Victoria building, or its interior, clearly visible?"
[[cards.checkpoints.verify.checks]]
id       = "person"
question = "Is at least one person visible in front of or inside the library?"

[[cards.checkpoints]]
id    = "river-bridge"
label = "Cross a Footbridge"
[cards.checkpoints.verify]
capture  = "video"
audio    = true
min_secs = 3
max_secs = 10
reviewer = "ai_with_gm_fallback"
[[cards.checkpoints.verify.checks]]
id       = "crossing-footbridge"
question = "Does the video show a person walking across a pedestrian footbridge over a river?"
```

### Example: Template Variables (`[cards.vars]`) & Flexible Completion Rewards (`[[cards.on_complete]]`)

Cards like *Treasure Hunt* (*"Find a {{item}}"*) or *Tourist* (*"Gain a curse card without the risk of being cursed"*) can roll per-instance variables at draw time and grant arbitrary completion rewards:

```toml
[[cards]]
id       = "treasure-hunt-item"
kind     = "challenge"
category = "Treasure Hunt"
template = "challenge_tourist"
title    = "Scavenger Find"
body     = "Find a {{item}} and photograph it next to a public clock showing the current time."
badge    = "$40 + Curse"              # override: the derived badge would only say "$40"
copies   = 3

# Rolled once when the card is drawn into a team's hand and frozen on the card instance.
# Rolled vars fill card text and the verify context, questions, yes_means / no_means
# and choice prompts & criteria. The verify fields also get {{current_time}}: when
# the team sent the evidence, on the game's clock.
[cards.vars]
item = { pick = ["red postbox", "yellow umbrella", "street-art bird", "wooden bench plaque"] }
# plate = { pattern = "[A-Z]{2}[0-9]{2}" }   # generates text instead, e.g. a number plate
#   Patterns support literal characters, `\` escapes, classes with ranges such as
#   `[A-Z0-9-]`, and repeats `{n}` or `{min,max}` up to 32. `pick` wins when both are set.

[cards.verify]
capture  = "photo"
reviewer = "ai_with_gm_fallback"

[[cards.verify.checks]]
id       = "item"
question = "Is a real {{item}} clearly visible in the photo?"

[[cards.verify.checks]]
id       = "clock-time"
question = "Is a clock visible next to the {{item}}, showing a time within 5 minutes of {{current_time}}?"

# Flexible reward actions (runs alongside or instead of [cards.economy] shorthand)
[[cards.on_complete]]
type       = "add_cash"
delta      = 40

[[cards.on_complete]]
type          = "grant_curse_card"   # risk-free curse draw (0% backfire chance!)
risk_free     = true
rarity_min    = 20                   # optional rarity bounds for the granted curse
rarity_max    = 80

# Other supported [[cards.on_complete]] actions:
#   { type = "add_time_secs", delta = 60 }
#   { type = "draw_cards", deck = "challenge", count = 2 }
```

### Example: Timed Verification Curse & Evidence Sharing (`Scrying` / `Paparazzi` / `Floor is Lava`)

Curses and power-ups that make a target team prove something combine `targeting.deadline_secs`, `[cards.verify]` and `[[cards.on_expire]]`. Setting `share_evidence_with = "caster"` sends the card back to the casting team's hand with the verified photo or video on it (powering *Scrying*):

```toml
[[cards]]
id           = "powerup-scrying"
kind         = "powerup"
category     = "Hunter Power-Up"
template     = "powerup_blue"
title        = "Scrying"
body         = "The Hunted team has 3 minutes to take a live photo of their immediate surroundings — sent straight to you."
used_by      = "hunter"              # hunter | hunted | any

[cards.economy]
cost_cash = 65

[cards.targeting]
target        = "hunted"
deadline_secs = 180                  # pausable; starts once the Hunted have seen the card

[cards.verify]
capture             = "photo"
camera_facing       = "environment"
reviewer            = "ai_with_gm_fallback"
share_evidence_with = "caster"       # none | caster | all_hunters

[[cards.verify.checks]]
id        = "surroundings"
question  = "Does the photo clearly show the surroundings where the photographer is standing?"
yes_means = "Buildings, streets, landmarks or other features that show the location."
no_means  = "The view is blocked, black, blurred, or pointed at the ground, sky or a person."

[[cards.on_play]]
type         = "place_call"           # to the target (the default)
clip         = "scrying_alert.wav"
fallback_sms = "SCRYING: Submit a live surroundings photo in the app within 3 minutes or lose 2 minutes of hold time!"

[[cards.on_expire]]                  # runs only if nothing sent before the deadline is approved
type   = "add_time_secs"             # to the team that was asked, even if The Box has changed hands since
delta  = -120
reason = "Failed to answer Scrying prompt in time"
```

### Example: Cast-Time Inputs (`[[cards.play_inputs]]`), Inventory Blockers & Multi-Charge Power-Ups

Cards that ask the caster for parameters (*Decoy* direction, *Projection* offset, *Change of Plans* target team, *Not It* card selection) declare `[[cards.play_inputs]]`. Stateful tools like *Thermometer* use `[cards.usage]`, and hand-clogging curses use `replace_hand_card_blocker`:

```toml
[[cards]]
id       = "powerup-projection"
kind     = "powerup"
category = "Hunted Power-Up"
template = "powerup_purple"
title    = "Projection"
body     = "Project a false box signature in a chosen direction and distance for 10 minutes."
used_by  = "hunted"                  # no [cards.targeting]: it only helps the player's team

[cards.economy]
cost_cash = 80

[[cards.play_inputs]]
key   = "bearing_deg"
label = "Direction"
type  = "direction"                  # direction | distance | target_team | own_hand_card | text

[[cards.play_inputs]]
key     = "distance_m"
label   = "Offset Distance (m)"
type    = "distance"
min     = 100
max     = 1000

[[cards.effects]]
type          = "box_projection"     # moves the signature the Hunters see
duration_secs = 600
bearing_deg   = { input = "bearing_deg" }   # a number, or { input = "key" } to read a play input
distance_m    = { input = "distance_m" }    # the input must be a matching type (direction / distance)
```

```toml
# Stateful multi-charge power-up (e.g. Thermometer)
[cards.usage]
charges          = 5                 # total presses before card is consumed
cooldown_secs    = 120               # minimum pause-aware wait between presses
expires_after_secs = 1800            # optional overall expiry after first activation

# Inventory-slot blocker curse (replaces or occupies a hand slot until paid off)
[[cards.effects]]
type             = "replace_hand_card_blocker"
remove_cost_cash = 50                # team must pay $50 to discard this blocker
```

### Effect Reference (`[[cards.effects]]`)

Only curses and power-ups have effects. Every `duration_secs` must be above 0 and is how long the effect lasts. The effects and their fields are listed in the game's own file, which also says how to add one ([The Card Game File](CARD_GAME.md#effects)); these are GPS Tag's.

**The signature** is the location The Box reports to Hunters. *Decoy* and *Projection* move it, and every location power-up reads it rather than The Box's real position, so a well-timed *Projection* fools *Dowsing* too. The validator warns when a signature-reading effect is on anything but a power-up.

| `type` | Fields | Used for |
| --- | --- | --- |
| `box_fragile` | `warmup_secs`, `duration_secs`, `max_accel_mg`, `max_gyro_dps`, `ends_on_violation` (default `false`) | *Fragile Box* (curse on the Hunted) |
| `box_dont_move` | `warmup_secs`, `duration_secs`, `max_accel_mg`, `max_gyro_dps`, `ends_on_violation` (default `true`) | *Don't Move* (curse on the Hunted) |
| `box_speed_limit` | `warmup_secs`, `duration_secs`, `max_speed_mps`, `window_secs`, `ends_on_violation` (default `false`) | *40 Minute Mile* (curse on the Hunted) |
| `box_projection` | `duration_secs`, `bearing_deg`, `distance_m` | *Projection*: the signature stays `distance_m` from the Hunted in direction `bearing_deg` |
| `box_decoy` | `duration_secs`, `bearing_deg`, `distance_m`, `speed_mps` (optional, default walking pace) | *Decoy*: the signature walks off and waits there |
| `bearing` | `duration_secs` | *Dowsing*: the bearing from the player to the signature, on a live compass on the card while it lasts |
| `sector` | — | *Echo*: which of the sectors the Gamemaster drew on the game's map holds the signature, or that it's outside them all. Where sectors overlap, it names the one on top, which is the newest unless the Gamemaster restacks them. It can't be played until there are at least two. |
| `within_radius` | `radius_m` | *Farsighted* / *Nearsighted*: whether the signature is within `radius_m` of the player |
| `hotter_colder` | `hottest_m` (default 40), `coldest_m` (default 2000), `vary_pct` (0 to 100, default 50) | *Thermometer*: how hot or cold the player is at each press (pair with `[cards.usage]`). The eight levels go from "You're on fire" within `hottest_m` of the signature to "Really cold" beyond `coldest_m`. The six between are spread evenly by ratio, so with the defaults each one hotter is about half the distance. The first press multiplies or divides both distances by a random amount, up to 1.5 times for a `vary_pct` of 50, and the card keeps that scale for all its readings, so a word never gives away an exact distance. 0 keeps the distances fixed. A poor location fix holds the reading back from the hottest levels |
| `nearest_place` | `place_type` (e.g. `"restaurant"`) | *Take-Out*: the nearest such place to the signature, within 1.5 km. A pub counts as a restaurant. With a `google_places_key` in `Config.toml` the server asks Google Maps. Without one, or if Google doesn't answer, it uses OpenStreetMap, whose places around The Box it saves while the game is on |
| `swap_hands` | — | *Change of Plans*: swap challenge hands with the target team |
| `assign_challenge` | `input` (an `own_hand_card` play input) | *Not It*: the target must complete the chosen challenge before `deadline_secs` |
| `lethargy` | `duration_secs` | *Lethargy*: the target can't use power-ups |
| `stranded` | `duration_secs`, `get_back_secs` (default `0`) | *Stranded*: the target can't cross a road. With `get_back_secs`, The Box's GPS watches for it (below); without it, the Gamemaster says if they did |
| `replace_hand_card_blocker` | `remove_cost_cash` | A curse that clogs a hand slot until paid off |
| `custom` | `handler`, `params` | [WASM escape hatch](#7-custom-logic-escape-hatch-optional-wasm) |

`bearing_deg` and `distance_m` take a number or `{ input = "key" }`. A bearing must be in `0..360` and read a `direction` input. A distance must be above 0 and read a `distance` input. `swap_hands`, `assign_challenge` and `replace_hand_card_blocker` need a target that is a single team. `box_projection` and `box_decoy` belong on power-ups with `used_by = "hunted"`.

### Example: Every Hunter at Once (`Radar`)

*Radar* needs no special effect. It targets every Hunter, gives each a deadline to send a GPS fix, brings the card back to the player with the fixes on one map and fines each team that misses:

```toml
[[cards]]
id       = "powerup-radar"
kind     = "powerup"
category = "Hunted Power-Up"
template = "powerup_default"
title    = "Radar"
body     = "Every Hunter team has 2 minutes to send you its location."
used_by  = "hunted"

[cards.economy]
cost_cash = 70

[cards.targeting]
target        = "all_hunters"
deadline_secs = 120                  # each team's countdown starts when that team has seen the card

[cards.verify]
capture             = "gps"
reviewer            = "auto_gps"     # with no gps_rule, any fresh fix passes
share_evidence_with = "caster"

[[cards.on_expire]]                  # runs once for each Hunter team that missed the deadline
type   = "add_time_secs"
delta  = -60
reason = "Ignored Radar"
```

### Example: GM-Only Verification Card (`reviewer = "gm_only"`)

For subjective, social, or real-world challenges where the AI Decision Model should **not** be invoked at all, set `reviewer = "gm_only"`. Submissions bypass Gemini completely and appear immediately in the Gamemaster Review Queue (`EventAudience::Admins`). Set `capture = "none"` when no media upload is needed (GM confirms directly):

```toml
[[cards]]
id       = "social-stranger-highfive"
kind     = "challenge"
category = "Do I Know You?"
template = "challenge_amber"
title    = "Convince a Stranger"
body     = "Get a stranger to sign a piece of paper with a creative compliment about your team."
copies   = 1

[cards.economy]
reward_cash = 70

[cards.verify]
capture  = "photo"                   # or "none" for pure honor / verbal GM sign-off
reviewer = "gm_only"                 # skips Gemini Decision Model entirely → straight to GM queue
gm_notes = "Verify the handwriting looks genuine and the compliment is actually creative."
```

---

## 5. Verification Spec: Decision Model + Gamemaster Pipeline

Every verifiable card (challenges, plus timed verification curses/power-ups like *Scrying*, *Paparazzi*, *Floor is Lava*, and *Radar*) uses `[cards.verify]` to drive **four** parts of the system with a single source of truth:

```mermaid
flowchart TD
    CARD["Card [cards.verify]"] --> UI["1. Live Capture UI\n(camera / video / audio / GPS / text)"]
    UI -->|"single-use capture_token\n+ media upload"| SUB["2. Submission Stored\n(status = pending)"]
    SUB --> ROUTE{"reviewer?"}

    ROUTE -->|"honor"| APPROVED["Auto-Approve\n(logged to Game Feed)"]
    ROUTE -->|"auto_gps"| GPS["Deterministic GPS Check"]
    ROUTE -->|"gm_only"| GM["Gamemaster Review Queue\n(SSE EventAudience::Admins)"]
    ROUTE -->|"ai_with_gm_fallback"| AI["3. Gemini Decisions API\n(evidence + context → one answer per question)"]

    GPS -->|pass| APPROVED
    GPS -->|fail| REJECTED["Rejected\n(retry or appeal)"]

    AI --> JUDGE{"Judge each check\n(pass / fail / unsure)"}
    JUDGE -->|"a required check fails,\nor quorum unreachable"| REJECTED
    JUDGE -->|"any check unsure,\nor API error / safety block"| GM
    JUDGE -->|"all required pass\nand quorum met"| CHOICE{"choice?"}
    CHOICE -->|"none"| APPROVED
    CHOICE -->|"confident option"| APPROVED
    CHOICE -->|"confident reject option"| REJECTED
    CHOICE -->|"below min_confidence"| GM

    REJECTED -->|"player taps Appeal\n(if allow_appeal = true)"| GM
    GM -->|GM Approve / picks option| APPROVED
    GM -->|GM Reject| REJECTED
    APPROVED --> PAYOUT["4. Credit team_ledger\n+ Clear Mandatory Tag Lock\n+ Emit Team SSE"]
```

### How the Decisions API Works

The [Gemini Decisions API](https://aistudio.google.com/docs/decisions-api) evaluates typed questions over one **shared input** and returns **calibrated probabilities**. The shared input is the evidence, then the card's title and body (with the checkpoint's label, for a checkpoint), then the team's label when the card has a `label_prompt`, marked as the team's own claim, then the optional `context` text. So a question can refer to "the task" or "what the team says it shows". Each question is answered on its own: questions never see each other or their own keys. The API applies no thresholds and never combines answers, so the server does both in `proof::decision` (`questions` builds the request, `evaluate` judges the response).

| Card field | Decisions API |
| :--- | :--- |
| evidence (photo / video / audio) + `context` | shared `input` (content blocks; `context` as a text block) |
| `[[checks]]` `id` | question key |
| `[[checks]]` `question` | `noul` question `instructions` |
| `[[checks]]` `yes_means` / `no_means` | `noul` `criteria.true_description` / `criteria.false_description` |
| `anti_spoof = true` (photo / video) | built-in `live-capture` `noul` question |
| `[choice]` `prompt` | `choice` question `instructions` (key `choice`) |
| `[choice]` option `id` / `criteria` | `choice` `criteria` map (option key → description) |
| `pass_confidence`, `fail_confidence`, `min_checks_pass`, `required`, `min_confidence` | applied by the server to the answers; never sent |

`live-capture` and `choice` are reserved question keys. Template variables are filled in before sending.

The evidence is recorded and sent with fixed settings, so pack authors don't tune image quality. Photos are scaled to a 1600 px long edge and sent at `ultra_high`, which keeps the fine texture the `live-capture` check needs to spot screens and prints. Video is recorded at 720p and sampled at four frames a second, so a short action like a bottle flip isn't missed between frames. The settings and the reasons for them are in [`PLAN.md`](../PLAN.md#m5-capture-settings-decided) and [`capture.rs`](../crates/card-studio/src/capture.rs).

### Judging Checks

A `noul` answer is the probability `p` that the answer is yes. Each check becomes:

- **Pass** when `p >= pass_confidence` (the model is sure enough of yes).
- **Fail** when `1 - p >= fail_confidence` (the model is sure enough of no).
- **Unsure** otherwise, or when the answer is missing.

Both limits are confidences between 0.5 and 1.0, so a lenient pass and a strict fail can differ (rejecting a genuine attempt costs a retry or appeal; approving a fake one pays out). Each check uses its own limit, then the card's, then the defaults (`pass_confidence = 0.85`, `fail_confidence = 0.90`). Decision 1 never reports above 0.99; retune limits when changing model or when adding or removing a card's questions, since Decision 2 answers shift slightly with sibling questions.

The submission is then:

- **Rejected** when any required check fails (`required` defaults to `true`, and the `live-capture` check is always required), or when too many checks failed for `min_checks_pass` to be reached.
- **Approved** when every required check passes and at least `min_checks_pass` of the card's own checks pass (default: all of them; `live-capture` is not counted). Use `required = false` with `min_checks_pass = 2` for "two out of three" cards.
- **Sent to the Gamemaster** otherwise, with each question's probability and the limit that decided it.

A `choice` question is answered alongside the checks but only applied once they approve: a chosen option at or above `min_confidence` (default `0.70`) runs its `on_choose` actions, or rejects if it is a `reject = true` option; anything less goes to the Gamemaster, who picks an option. A choice always picks some option, so add a `reject = true` catch-all (avoid ids like `none_of_the_above`) and a yes/no check that the evidence is in scope.

### Writing Good Questions

- One fact per question, written in full and phrased so **yes means the challenge is done** ("Is a real pelican visible?", not "Is there no pelican?"). Split a task with several parts ("standing on one leg *next to water*") into one check per part. A combined question gets a lower probability than its parts, so it lands with the Gamemaster more often, and a rejection can't say which part was missing.
- Spell out tricky cases with `yes_means` / `no_means` (e.g. a pelican statue counts as no).
- The `live-capture` check already rejects screens, printouts and blank or covered frames, so a check doesn't need to repeat that. When the subject is itself printed, as with a menu, book cover or map, turn `anti_spoof` off and ask whether the subject is physical rather than on a screen.
- The model can't tell who is on which team. A card that turns on who someone is (a stranger, another team's Hunter, the team's own dog) needs `reviewer = "gm_only"`: on an AI card, `gm_notes` only reach the Gamemaster when the model is unsure or the team appeals. A `label_prompt` can ask which person is the teammate.
- Keep `context` to trusted background the questions need (e.g. the city); unrelated text lowers accuracy.
- Let the server compare numbers and GPS; ask the model only about what it can see or hear.

### Verification Field Reference (`[cards.verify]`)

| Field | Values / Type | Purpose |
| :--- | :--- | :--- |
| `capture` | `"none"` \| `"photo"` \| `"video"` \| `"audio"` \| `"gps"` \| `"text"` | Controls which live-capture widget opens on the player's phone (never a gallery picker for photo/video). |
| `camera_facing` | `"environment"` \| `"user"` \| `"any"` | Preferred `getUserMedia` camera (`facingMode`). |
| `audio` | `bool` (default `false` for video, `true` for audio) | Whether `MediaRecorder` captures microphone audio. |
| `min_secs` / `max_secs` | `u16?` | Video/audio clip length. The phone's recorder stops at `max_secs` and won't stop before `min_secs`; the server refuses a clip whose reported length is outside them (with 1.5 s of slack). `max_secs` defaults to 60 and may be at most 120. |
| `require_gps` | `bool` (default `false`) | Requires attaching a fresh `navigator.geolocation` fix with the submission. |
| `gps_rule` | Optional table (`{ lat, lon, radius_m }` or `{ kind = "within_box_m", radius_m }`) | Used when `reviewer = "auto_gps"` (and shown to GM on map). A fix passes when it is inside the radius and its accuracy is no wider than the radius, fails when even its nearest edge is outside, and goes to the Gamemaster otherwise. For `within_box_m`, The Box's own accuracy counts too, and a rejection never says how far away The Box is. With no `gps_rule`, any fresh fix passes. |
| `reviewer` | `"ai_with_gm_fallback"` \| `"gm_only"` \| `"auto_gps"` \| `"honor"` | Chooses the Decision Model vs. **GM-only** (skips AI entirely) vs. deterministic GPS vs. honor auto-approve. `ai_with_gm_fallback` needs at least one check or a choice. |
| `label_prompt` | `string?` | Photo, video or audio only. Asks the team to type what their recording shows before sending, e.g. `"What did you draw?"`. The answer (up to 500 characters) is stored with the submission and sent to the model as the team's claim, so a check can ask whether the recording matches it. Use it when the team chooses the subject, as in *Pictionary* or *Charades*; when the card assigns the subject, roll it into a `{{var}}` instead. |
| `context` | `string?` | Trusted background sent with the evidence to every question (supports `{{var}}`). AI reviewer only. |
| `anti_spoof` | `bool` (default `true`) | Adds the required `live-capture` check for photo and video: rejects screens, printouts and photos of photos. |
| `pass_confidence` | `f32?` (`0.5 < x <= 1.0`, default `0.85`) | Card default: how sure of yes the model must be for a check to pass. |
| `fail_confidence` | `f32?` (`0.5 < x <= 1.0`, default `0.90`) | Card default: how sure of no the model must be for a check to fail. |
| `min_checks_pass` | `u16?` (default: all checks) | How many of the card's checks must pass. |
| `checks` | `Vec<{ id, question, yes_means?, no_means?, required?, pass_confidence?, fail_confidence? }>` | Yes/no questions the Decision Model answers about the evidence. `yes_means` and `no_means` are set together; the confidence fields override the card's. |
| `choice` | `Option<{ prompt, options, min_confidence? }>` | Optional multi-option question (e.g. Tram `$40` / Train `$60` / Ferry `$100` / Reject). Each option defines `{ id, label, criteria, reject?, on_choose? }`. Applied after the checks approve; on `gm_only` cards the Gamemaster picks the option. |
| `allow_appeal` | `bool` (default `true`) | Allows a player whose submission was auto-rejected by AI to escalate it to the Gamemaster review queue. |
| `share_evidence_with` | `"none"` \| `"caster"` \| `"all_hunters"` (default `"none"`) | Once a card played on a team is done in time, shows each step's approved proof to these teams in their Intel, as that step sets it: the recording through `GET /api/media/:id`, a typed answer, or where it was sent from (used by *Scrying* and *Radar*). With `"caster"` the card itself also comes back to the hand it was played from, with every team's proof on it, until that team swipes it away. It can't be played again and takes no place in the hand limit. A fix from the team holding The Box is never shown, since its phone is where The Box is. |
| `gm_notes` | `string?` | Private reviewer guidance displayed **only** to Gamemasters in the review queue (stripped from player DTOs). |
| `lands_within_secs` | `u32?` | A [standing card](#example-standing-card-photo-tag)'s proof only: the play lands only if the proof is approved within this much game time of being sent. |

### Live hands and approvals

At game start, deal one round at a time to teams with confirmed players. Empty placeholders receive no hand or automatic handoff draw. A team that later gains a confirmed player can draw normally, subject to remaining stock and the hand limit.

The inspector resolves rolled text and lists public proof, checkpoint and completion payouts, timing and penalties. A custom badge only changes the print. Each reward grant runs separately, even if two grants are identical. Players never receive raw verifier definitions, GPS targets, variable pools, custom handlers or message contents. The GM confirms the payout before each approval. Missing grants and manual actions stay in the game until a GM acknowledges them.

A proof request's countdown starts on delivery, as **Deadlines** describes, and its proof goes through the same submissions and decisions as a challenge's. A backfired card's countdown starts the same way. Timed movement effects use their own clocks, and a handoff ends curses and cooldowns in channels marked `clears_on_handoff`.

### Multi-Checkpoint Progress & Mandatory Tag Lock
- Single-step `[cards.verify]` is treated internally as a 1-checkpoint card (`checkpoint_id = "default"`), so the submission, AI Decision Model, and GM review tables stay completely uniform.
- The pack provides each checkpoint’s ID, label and verification requirements. The team’s game state identifies the mandatory hand instance and its approved checkpoint IDs. Show the claim unlock instruction only on that instance.
- Multi-checkpoint cards track per-team progress per `checkpoint_id` (displaying a live checklist like `2 / 3 done`). If `checkpoint_mode = "sequential"`, checkpoint `N + 1` unlocks as soon as checkpoint `N` is `Approved`.
- When a team is under a **Tag-Triggered Mandatory Challenge Lock** (from `PLAN.md` M4), they choose a challenge card from their hand and lock it in as their mandatory challenge. Finishing any other one pays but leaves the lock. Once **all** checkpoints on that card reach `Approved` (via AI Decision Model, deterministic GPS, or Gamemaster), the server atomically credits `team_ledger`, clears the team's claim lock, and emits `EventAudience::Team` SSE so they can immediately claim The Box again.

---

## 6. Numeric `rarity` & Risky Curse Shop Mechanic

Every curse has a numeric **`rarity`** (`1..=100`, required) instead of string tiers such as `common` / `rare` / `epic`. Low values are common and mild, high values rare and potent. Rarity drives the **Risky Curse Shop** odds below and the `rarity_min` / `rarity_max` bounds on `grant_curse_card`. Challenges and power-ups have no rarity: challenges are dealt evenly from their deck by stock (`copies`), and power-ups are bought.

### Buying Curses: What Each Spend Is Worth

Instead of picking a specific curse for a fixed price, a team buys a **mystery curse draw** by spending any amount of cash from the minimum up. What a spend is worth is set per game as a list of **steps**, each giving a spend, the rarity a draw centres on and the chance of a backfire.

Hunters and the Hunted use the same backfire probability for a given spend. The shop quotes the team's chosen whole-dollar spend against the current curse stock and holder. The purchase transaction checks that quote before drawing or taking cash. A stale quote requires a fresh confirmation. Private hand changes on other teams leave it valid.

The Gamemaster edits the steps under **Curse Shop** in Setup, from one to ten of them (`game_card_types.odds_json`). They lock when the game starts. The defaults make a dearer curse both rarer and safer:

| Spend | Rarity | Backfire |
| ---: | ---: | ---: |
| $50 | 20 | 40% |
| $100 | 50 | 25% |
| $200 | 80 | 10% |
| $350 | 95 | 5% |

- The first step is the minimum spend.
- Between two steps, rarity and risk move in a straight line, so $150 here centres on 65 with a 17.5% risk.
- After the last step they stay the same, so the shop's slider stops there.
- Either number can rise, fall or stay level from step to step. Backfire chances that climb make a dearer curse the bigger gamble. The same chance on every step makes the risk constant.
- A single step is a fixed price.

1. **Rarity:**
   - Each curse `c` still in the game's curse deck receives draw weight, where `rarity(spend)` comes from the steps and `copies_left(c)` counts its copies not yet dealt (the discard pile is shuffled back in when the deck runs out):
     ```text
     weight(c) = copies_left(c) * exp(-((c.rarity - rarity(spend))^2) / (2 * sigma^2))
     ```
   - `sigma` is the **Rarity spread** setting (`rarity_sigma = 22.0`). A higher one lets a draw stray further from the step's rarity.

2. **Backfire:**
   - Every Curse Shop purchase independently rolls a **backfire check** with the chance its spend has from the steps.
   - **A purchase uses one copy.** Roll for backfire before choosing a card. On success, draw one curse into inventory. On a backfire, charge the chosen spend and apply one curse immediately to the buyer. The buyer gets no playable card.
     - For a backfire, restrict the live draw pile to cards with `can_backfire = true`, a `target` that covers the buyer's role, choices a backfire can make at random, and no copy already in play on the buyer. Apply the same `weight(c)` at the chosen spend. A Hunter cannot be hit by a `"hunted"`-only curse such as *Fragile Box*. Discard the active copy when it ends.
     - If no curse in the draw pile could hit the buyer right now, the purchase doesn't backfire and gives a curse as usual. The shop doesn't say so: before the purchase it shows the risk that spend carries, whatever is left.
   - **Risk-Free Curse Rewards:** Tough challenges (such as *Tourist* cards in [`GPS_Tag_Rules_Example.md`](../GPS_Tag_Rules_Example.md)) can grant curses via `[[cards.on_complete]]` with `type = "grant_curse_card"` and `risk_free = true`, bypassing the backfire roll completely and giving players a strategic alternative to gambling in the Curse Shop. With `risk_free = false`, the curse backfires as often as one bought at the minimum spend, which by default is the riskiest.
   - **Shop preview.** As the player changes the spend, show the likely rarity and backfire risk in broad bands such as “Rare” and “High backfire risk”. Keep the price exact. The draw still uses the full probabilities above.

### Curse Channels & Per-Channel Cooldowns (Anti-Swamping)

To prevent frustrating dogpiles and physically contradictory curses (like *Don't Move* overlapping *40 Minute Mile*) **without** taking away Hunters' ability to coordinate combos, every curse belongs to a named **Curse Channel** defined in `pack.toml` under `[channels.<key>]`:

| Field | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `name` | `string` | *required* | User-friendly channel label shown on cards, and on the tab of a card that waits for it (e.g. `"Box Movement"`, `"Photo & Task"`, `"Disruption"`). |
| `description` | `string` | `""` | Short plain-English explanation shown in tooltips / help drawers so players understand what shares a channel. |
| `icon` | `string?` | `None` | Optional icon identifier for the channel chip. The built-in keys are `box`, `camera` and `bolt`. An unknown or missing key shows a colour dot. |
| `color` | `string` | `"#ef4444"` | Accent color for channel chips and status indicators. |
| `applies_to` | `"all"` \| `"hunted"` \| `"none"` | `"all"` | Who the channel cap & cooldown protect. With `"hunted"`, a Hunter can be hit by any number of the channel's curses at once. Set `"none"` (or lower `cooldown_secs`) for small games. Overridable per game on Game Setup. |
| `max_active` | `u8` | `1` | Max simultaneous active curses in this channel on a protected target. |
| `cooldown_secs` | `u32` | `120` | Pause-aware breather on a protected target **after** a curse in this channel expires/ends before another curse in the same channel can be cast on them. |
| `clears_on_handoff` | `bool` | `false` (`true` on the built-in `box_movement`) | When The Box changes hands, end this channel's curses on the old Hunted and reset its cooldown, so the new Hunted never inherit them. The validator warns when a curse with a Box effect sits in a channel without it. |

- **How it plays:**
  - **Who is protected (`applies_to`):** Every team, unless a channel says otherwise: one curse at a time on each, then a cooldown. A pack or a game that wants Hunters to be piled onto can set `applies_to = "hunted"` on a channel.
  - **A curse that passes a challenge on:** `assign_challenge` counts toward its channel until the challenge is done, missed or called off, and its copy stays out of the draw pile until then, like any other curse's.
  - Different channels are completely independent — Hunters can still pull off high-impact cross-channel combos against the Hunted (e.g. a **Box Movement** curse + a **Photo & Task** curse at the same time).
  - Within the same channel on a protected target, once `max_active` is reached, that channel is occupied until the curse finishes and then enters its **per-channel cooldown** (`cooldown_secs`, tracked as a pause-aware `timed_effects` entry so game pauses freeze cooldowns too).
  - When The Box changes hands, curses in channels with `clears_on_handoff = true` (by default just `box_movement`) end, and their channel cooldown resets, so the new Hunted start clean.
  - **Per-Game Tuning & Cross-Pack Merging:** On Game Setup (before snapshotting), the Gamemaster can override each channel's `applies_to` (**Protects**: `"all"` / `"hunted"` / `"none"`), `max_active`, and `cooldown_secs` to suit the group size, and optionally set **`merge_into`** to combine two differently named channels from separate packs into one canonical channel at snapshot time (rewriting matching cards' `channel` cleanly with cycle detection).

- **Clear Player UI Requirements:**
  - **On Curse Cards in Hand:** Always display the card's user-friendly channel chip (`color` + `icon` + `name`, e.g., `Box Movement`) so players immediately see which cards share a channel vs. combo together.
  - **On a card that can't be played yet:** The held-up card's own tab says what holds it and for how long, in place of its swipe cue: `Box Movement` over `Busy · about 04:40` or `Cooldown · 02:56`. There is one number, the time to the next chance to play it, so a busy channel counts what's left of the curse *and* the cooldown after it. It never names the curse or its caster. When nobody can say (the target hasn't seen the curse yet, it has no clock, or a proof is being checked) it says `Busy for now`, without saying which. In the fan, only the card in front shows a small `~04:40` or `02:56`.
  - **When a card can go to several teams:** It stays playable while any of them can take it. The team picker shows each team's wait beside its name and only offers the free ones. If they all have to wait, the card shows the shortest wait.
  - **When a card passes a challenge on (`own_hand_card`):** The team comes first, and is skipped if there's only one it could be. Then the team's own challenges fan out as they do in the shop, and swiping one up sends it. The mandatory challenge and any on the clock are left out. With none to pass on, the card's tab says `No challenge to pass on` before it's swiped.
  - **On a challenge a curse put on the clock:** The seal names the curse and counts down. Under the held-up card, one line says whether another team passed it on or the team's own purchase backfired, and what missing it costs (from the curse's `on_expire`). Once it's missed, the line says what was really lost and that the challenge can still be done.
  - **The same for every hold-up:** Tag immunity shows the same way. If both immunity and a channel are in the way, the longer wait shows. A hold-up that waiting doesn't fix gets one line, such as `Your team holds The Box`. A pause freezes the time and says `Paused`.
  - **On the Cursed Team's Screen:** Shows the active curse's full details (still hiding the caster until expiry) and, once it ends on a protected channel, displays a brief `"Box Movement protected for 3m 00s"` breather chip so the Hunted team clearly feels the relief window.

---

## 7. Custom Logic Escape Hatch (Optional WASM)

Most cards (all standard challenges, cash/point rewards, curses like *Fragile Box*, *Don't Move*, *40 Minute Mile*, *Lethargy*, *Decoy*, *Projection*, *Radar*, *Paparazzi*, *Floor is Lava*, *Scrying*, *Thermometer*) are expressed declaratively with built-in TOML `effects`, `on_play`, `on_violation`, `on_complete`, and `on_expire` primitives.

For truly bespoke mechanics that cannot be expressed cleanly in TOML:
- **Hardware / Sensor Curses:** Custom sensor logic runs on The Box inside `crates/box-logic` (`box_logic.wasm`) using our existing `wasmi 2.0.6` + `postcard` ABI ([BOX_WASM_ABI.md](BOX_WASM_ABI.md)).
- **Future Server-Side Pack WASM:** Because cards trigger typed `Action` primitives (`add_cash`, `add_time_secs`, `start_box_curse`, `apply_timed_effect`, `enqueue_sms`, `enqueue_call`, `draw_card`, `grant_curse_card`), a pack can later optionally include `custom_wasm = "pack_logic.wasm"` using the exact same `wasmi 2.0.6` + `postcard` `handle(CardEvent) -> Vec<ServerAction>` sandbox without changing the card pack format.

---

## 8. SQLite Runtime Snapshotting

To keep active and completed games immune to disk pack edits:
1. On `/admin` (Create Game / Setup), the Gamemaster toggles which packs from `packs_dir` are enabled for the game (`game_enabled_packs`) and tunes Curse Shop curve settings if desired.
2. When `admin_start_game` transitions `Setup → Running`, the server loads the enabled packs, validates them, and snapshots:
   - `game_curse_channels (id, game_id, channel_key, name, description, icon, color, applies_to, max_active, cooldown_secs, clears_on_handoff)`
   - `game_card_templates (id, game_id, pack_id, template_key, layout_json)`
   - `game_cards (id, game_id, pack_id, card_key, kind, category, channel_key, rarity, can_backfire, copies, template_key, definition_json, standing)`: `rarity` is set for curses only, apart from standing ones. A card switched off in Setup (`game_excluded_cards`) is left out. Each standing card is dealt to every team, including a team added later, instead of the deck
   - Pack asset files referenced by the snapshot remain addressable by content hash (or pack copy) so post-game history always renders the exact card artwork players saw.
3. While the game is running or paused, **Refresh from Card Studio** on the game's admin page brings it up to date with the packs on disk (`admin_refresh_game_packs`):
   - Templates, fonts and artwork are replaced, and players' screens redraw with them.
   - Cards keep their identity (`pack_id` + `card_key`), so a card in a hand, with its checkpoint approvals, shows its new text at once.
   - New cards are shuffled into their piles, and raising `copies` adds copies to the pile. A new standing card goes into every team's hand.
   - Channel names, descriptions, icons and colours follow the packs; their limits stay as the game started. A new channel is added with its pack settings.
   - Some edits can't follow the copies already dealt: removing a card from its pack, lowering its `copies`, changing its type (for example a challenge made into a curse), making it standing or no longer standing, or changing the checkpoints of a card a team holds (their ids, their order mode, or whether it has a single proof), which its submissions and approvals are filed under. The refresh stops and names them, changing nothing. Undo the edit; to change a card anyway, restore its original entry and add the edited version under a new id.

---

## 9. Card Studio UI (`/admin/packs`)

A dedicated Gamemaster authoring page integrated into `gps-tag-server`:
- **Pack Browser:** List packs in `packs_dir`, create/duplicate/delete packs, import `.zip`, export `.zip`, and validate TOML/asset integrity with inline error diagnostics.
- **Curse Channels Editor:** Manage `[channels.*]` in `pack.toml` with user-friendly names, descriptions, colors/icons, `max_active`, `cooldown_secs` and `clears_on_handoff`, with a live preview of how channel chips and Ready/Active/Cooldown status rows appear to players.
- **Asset & Font Manager:** Upload/preview shared front images, back images, and `.woff2`/`.ttf` fonts into `packs/<id>/assets/`.
- **Template Editor:** Live side-by-side preview of `CardView` (front & back flip toggle) with sliders/numeric inputs for region `x/y/w/h` and font hints (`font`, `size_cqh`, `weight`, `align`, `color`, `shadow`, `overflow`).
- **Card Editor:** Form editor for card metadata whose fields follow the card type: a friendly **Channel** dropdown, **Where it lives** (in the deck, or in every hand as a standing card, which is played by its single proof on the Hunted, with an optional **Must be approved within**), `rarity` slider and `can_backfire` toggle for curses; **Stock** (`copies`) for challenges and curses; **Used by** for power-ups; **Played on** (`targeting.target`) for curses and power-ups, plus a **Deadline** when the target must send proof and **Not during tag immunity** for the Hunted; **Swipe word** (`play_verb`) for curses and power-ups; a badge field showing the derived badge as its placeholder; template picker, artwork overrides and "Text drawn on the card" toggles (`hide_regions`), text fields + `[cards.vars]` fill-in pools, economy / `[[cards.on_complete]]` rewards, one verification editor shared by single-step `[cards.verify]` and each `[[cards.checkpoints]]` step (reviewer, capture, `share_evidence_with`, `gm_notes`, and for the AI reviewer: `context`, the live-capture check, yes/no questions with `yes_means` / `no_means`, pass / fail confidence limits per card and per question, questions needed to pass, and choice rewards with their minimum confidence), `[cards.usage]` charges for power-ups, and form editors for `[[cards.effects]]`, `[[cards.play_inputs]]` and each action list (`on_play`, `on_complete`, `on_violation`, `on_expire`). The effect forms come from the game's file and the rest from `crates/card-studio/src/registry.rs`: each effect, action and play input type has a label, a summary, the card types it belongs on and typed fields, so nobody has to write effect JSON. Number fields can switch to a play input, and picking "New … input" creates one. Adding something that asks the target for proof fills in a 3-minute deadline. A raw JSON drawer stays available for `[cards.vars]` and anything the forms don't cover. Card Studio writes clean, nicely formatted TOML back to `packs/<id>/` so you can switch seamlessly between Card Studio and a text editor.
