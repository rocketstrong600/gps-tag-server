# Card Packs, Templates & Verification Spec

This document specifies the self-contained **Card Pack** format, shared artwork/typography templates, **Decision Model + Gamemaster** verification schema, SQLite runtime snapshotting, and the **Card Studio** (`/admin/packs`) authoring workflow for `gps-tag-server`.

---

## 1. Design Goals

1. **Human-editable & shareable:** Every pack is a self-contained directory under `Config.toml`'s `packs_dir` (default `"packs"`) using clean, hand-editable TOML plus local image/font assets. Any pack can be zipped (`.zip` / `.gtpack`), shared, or tracked in Git without external dependencies.
2. **Card Studio first-class:** The Gamemaster UI (`/admin/packs`) reads and writes the exact same TOML + asset layout, providing live card previews, artwork/font uploads, text-region tuning, and `.zip` import/export.
3. **Immutable active games:** When a game starts, enabled packs are **snapshotted into SQLite** (`game_card_templates`, `game_cards`). Editing or deleting a pack on disk never breaks a running game or a completed game's history.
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
```

- **Pack ID:** The directory name (`[a-z0-9_-]+`, e.g. `melbourne-base`).
- **Asset URLs:** Served by `gps-tag-server` at `GET /api/packs/{pack_id}/assets/{rel_path}` with strict path-traversal & canonical symlink containment checks (matching `src/server/audio.rs`).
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

# Curse channels: group mutually exclusive curses and apply per-channel cooldowns.
# User-friendly `name` and `description` are displayed directly in the player UI & Cast Modal.
# Built-in defaults exist for `box_movement`, `task_prompt`, and `disruption`; packs can
# override them or define additional custom channels.
[channels.box_movement]
name          = "Box Movement"
description   = "Restricts how the Hunted team can move or handle The Box."
icon          = "box"          # optional icon key for UI chips
color         = "#ef4444"      # accent hex color for badges & status strips
applies_to    = "hunted"       # hunted (default) | all | none (GM can override per game)
max_active    = 1              # max simultaneous active curses in this channel
cooldown_secs = 180            # pause-aware breather after a curse in this channel ends

[channels.task_prompt]
name          = "Photo & Task"
description   = "Requires the target to complete a timed photo, video, or location prompt."
icon          = "camera"
color         = "#f59e0b"
applies_to    = "hunted"
max_active    = 1
cooldown_secs = 120

[channels.disruption]
name          = "Disruption"
description   = "Interferes with power-ups, cards, or team actions."
icon          = "bolt"
color         = "#a855f7"
applies_to    = "hunted"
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
badge    = "$50"                     # rendered in template's `badge` region
rarity   = 25                        # optional numeric rarity (1..=100, default 25); used for weighted draws & Curse Shop
copies   = 1                         # number of copies shuffled into the deck
tags     = ["outdoor", "travel"]

[cards.economy]
reward_cash      = 50                # shorthand cash reward on verified completion
reward_time_secs = 0                 # optional bonus score seconds
# cost_cash      = 40                # fixed cost to buy/play (powerups; curses may instead be bought via the Curse Shop)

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
badge        = "R75"
rarity       = 75                    # high numeric rarity (1..=100) — favored by higher Curse Shop spend
can_backfire = false                 # box-hardware curse; never applied as a self-curse backfire to a Hunter buyer
copies       = 2

[cards.targeting]
target = "hunted"                    # hunted | self | all_hunters | chosen_team

[[cards.effects]]
type          = "box_fragile"        # dispatches BoxCommand::StartCurse(FragileBox) + timed_effects row
warmup_secs   = 15
duration_secs = 300
max_accel_mg  = 1200
max_gyro_dps  = 0

[[cards.on_play]]
type         = "place_call"          # intimidating VoLTE call via comms_queue!
target       = "hunted"
clip         = "fragile_box.wav"
fallback_sms = "CURSE: Fragile Box active in 15 seconds — handle The Box gently for 5 minutes!"

[[cards.on_violation]]
type   = "add_time_secs"
target = "hunted"
delta  = -120
reason = "Fragile Box shock violation"
```

### Example: Video + Audio Challenge (`Traffic Light Beeping`)

```toml
[[cards]]
id       = "get-to-work-crosswalk"
kind     = "challenge"
category = "Get to Work"
template = "challenge_amber"
title    = "Beat the Light"
body     = "Record a short video with audio of a pedestrian crossing signal beeping while you dance to the beat."
badge    = "$60"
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
badge           = "$120"
copies          = 1
checkpoint_mode = "any_order"        # any_order | sequential

[cards.economy]
reward_cash = 120                    # granted once all checkpoints are Approved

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
badge    = "Curse!"
rarity   = 60
copies   = 3

# Rolled once when the card is drawn into a team's hand and frozen on the card instance.
# Built-in runtime vars also available in card text and in verify context, questions,
# yes_means / no_means and choice prompts & criteria:
#   {{current_time}}, {{team_name}}, {{hunted_team_name}}, {{game_name}}
[cards.vars]
item = { pick = ["red postbox", "yellow umbrella", "street-art bird", "wooden bench plaque"] }
# pattern = "[A-Z]{2}[0-9]{2}"       # optional regex-lite generator (e.g. number plates)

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

Curses and power-ups that force a target team to prove compliance within a deadline combine `duration_secs`, `[cards.verify]`, and `[[cards.on_expire]]`. Setting `share_evidence_with = "caster"` forwards the verified photo/video directly to the casting team (powering *Scrying*):

```toml
[[cards]]
id           = "powerup-scrying"
kind         = "powerup"
category     = "Hunter Power-Up"
template     = "powerup_blue"
title        = "Scrying"
body         = "The Hunted team has 3 minutes to take a live photo of their immediate surroundings — sent straight to you."
badge        = "$65"
rarity       = 55
copies       = 2

[cards.economy]
cost_cash = 65

[cards.targeting]
target        = "hunted"
duration_secs = 180                  # creates a pausable timed_effects deadline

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
type         = "place_call"
target       = "hunted"
clip         = "scrying_alert.wav"
fallback_sms = "SCRYING: Submit a live surroundings photo in the app within 3 minutes or lose 2 minutes of hold time!"

[[cards.on_expire]]                  # fires only if deadline expires without an Approved submission
type   = "add_time_secs"
target = "hunted"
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
badge    = "$80"
rarity   = 65
copies   = 1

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
type          = "box_projection"     # offsets coordinates served to Hunter intel
duration_secs = 600
bearing_deg   = "{{bearing_deg}}"
distance_m    = "{{distance_m}}"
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
badge    = "$70"
rarity   = 40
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

The [Gemini Decisions API](https://aistudio.google.com/docs/decisions-api) evaluates typed questions over one **shared input** (here, the evidence plus optional `context` text) and returns **calibrated probabilities**. Each question is answered on its own: questions never see each other, the card, or their own keys. The API applies no thresholds and never combines answers, so the server does both in `card_studio::decision` (`questions` builds the request, `evaluate` judges the response).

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

- One fact per question, written in full and phrased so **yes means the challenge is done** ("Is a real pelican visible?", not "Is there no pelican?").
- Spell out tricky cases with `yes_means` / `no_means` (e.g. a statue on a screen counts as no).
- Keep `context` to trusted background the questions need (e.g. the city); unrelated text lowers accuracy.
- Let the server compare numbers and GPS; ask the model only about what it can see or hear.

### Verification Field Reference (`[cards.verify]`)

| Field | Values / Type | Purpose |
| :--- | :--- | :--- |
| `capture` | `"none"` \| `"photo"` \| `"video"` \| `"audio"` \| `"gps"` \| `"text"` | Controls which live-capture widget opens on the player's phone (never a gallery picker for photo/video). |
| `camera_facing` | `"environment"` \| `"user"` \| `"any"` | Preferred `getUserMedia` camera (`facingMode`). |
| `audio` | `bool` (default `false` for video, `true` for audio) | Whether `MediaRecorder` captures microphone audio. |
| `min_secs` / `max_secs` | `u16?` | Enforced client-side and server-side on video/audio clips. |
| `require_gps` | `bool` (default `false`) | Requires attaching a fresh `navigator.geolocation` fix with the submission. |
| `gps_rule` | Optional table (`{ lat, lon, radius_m }` or `{ kind = "within_box_m", radius_m }`) | Used when `reviewer = "auto_gps"` (and shown to GM on map). |
| `reviewer` | `"ai_with_gm_fallback"` \| `"gm_only"` \| `"auto_gps"` \| `"honor"` | Chooses the Decision Model vs. **GM-only** (skips AI entirely) vs. deterministic GPS vs. honor auto-approve. `ai_with_gm_fallback` needs at least one check or a choice. |
| `context` | `string?` | Trusted background sent with the evidence to every question (supports `{{var}}`). AI reviewer only. |
| `anti_spoof` | `bool` (default `true`) | Adds the required `live-capture` check for photo and video: rejects screens, printouts and photos of photos. |
| `pass_confidence` | `f32?` (`0.5 < x <= 1.0`, default `0.85`) | Card default: how sure of yes the model must be for a check to pass. |
| `fail_confidence` | `f32?` (`0.5 < x <= 1.0`, default `0.90`) | Card default: how sure of no the model must be for a check to fail. |
| `min_checks_pass` | `u16?` (default: all checks) | How many of the card's checks must pass. |
| `checks` | `Vec<{ id, question, yes_means?, no_means?, required?, pass_confidence?, fail_confidence? }>` | Yes/no questions the Decision Model answers about the evidence. `yes_means` and `no_means` are set together; the confidence fields override the card's. |
| `choice` | `Option<{ prompt, options, min_confidence? }>` | Optional multi-option question (e.g. Tram `$40` / Train `$60` / Ferry `$100` / Reject). Each option defines `{ id, label, criteria, reject?, on_choose? }`. Applied after the checks approve; on `gm_only` cards the Gamemaster picks the option. |
| `allow_appeal` | `bool` (default `true`) | Allows a player whose submission was auto-rejected by AI to escalate it to the Gamemaster review queue. |
| `share_evidence_with` | `"none"` \| `"caster"` \| `"all_hunters"` (default `"none"`) | Optionally grants read access to the approved evidence via `GET /api/media/:id` and pushes an SSE notification (used by *Scrying*). |
| `gm_notes` | `string?` | Private reviewer guidance displayed **only** to Gamemasters in the review queue (stripped from player DTOs). |

### Multi-Checkpoint Progress & Mandatory Tag Lock
- Single-step `[cards.verify]` is treated internally as a 1-checkpoint card (`checkpoint_id = "default"`), so the submission, AI Decision Model, and GM review tables stay completely uniform.
- Multi-checkpoint cards track per-team progress per `checkpoint_id` (displaying a live checklist like `2 / 3 done`). If `checkpoint_mode = "sequential"`, checkpoint `N + 1` unlocks as soon as checkpoint `N` is `Approved`.
- When a team is under a **Tag-Triggered Mandatory Challenge Lock** (from `PLAN.md` M5), they choose a challenge card from their hand and lock it as their active mandatory challenge. Once **all** checkpoints on that card reach `Approved` (via AI Decision Model, deterministic GPS, or Gamemaster), the server atomically credits `team_ledger`, clears the team's claim lock, and emits `EventAudience::Team` SSE so they can immediately claim The Box again.

---

## 6. Numeric `rarity` & Risky Curse Shop Mechanic

Rather than rigid string tiers (`common` / `rare` / `epic`), cards carry a continuous numeric **`rarity`** (`1..=100`, default `25`) where lower values are common/mild and higher values are rare/potent:
- **Curses (required/primary use):** Drives the **Risky Curse Shop** probability distribution below.
- **Challenges & Power-Ups (optional):** Enables weighted deck drawing (e.g., harder/rarer challenges appearing less often unless boosted), rarity-bounded rewards (`rarity_min` / `rarity_max` in `[[cards.on_complete]]`), and optional rarity badges in `CardView`.

### Buying Curses: Spend-to-Shift Distribution + Backfire Risk

Instead of picking a specific curse for a fixed price, a team buys a **mystery curse draw** by spending any amount of cash `spend >= min_curse_cost`. Spending more shifts the probability distribution toward higher-`rarity` curses — **at the cost of increasing the chance that the purchase backfires and curses the buyer too**:

Let normalized overpay be:

```text
overpay = max(0, spend - min_curse_cost) / curse_spend_scale
```

1. **Shifting Rarity Distribution (Gaussian Target Center):**
   - The target rarity center `mu(spend)` shifts monotonically upward from `rarity_floor` (e.g. `20`) toward `100` as spend grows:
     ```text
     mu(spend) = rarity_floor + (100 - rarity_floor) * (1 - exp(-overpay))
     ```
   - Each eligible curse `c` in the active game's curse pool receives draw weight:
     ```text
     weight(c) = c.copies * exp(-((c.rarity - mu(spend))^2) / (2 * sigma^2))
     ```
   - At `spend == min_curse_cost`, `mu = rarity_floor` so common/low-rarity curses dominate; spending significantly above the minimum shifts the bell curve upward so high-rarity curses become much more likely while low-rarity curses taper off.

2. **Escalating Self-Curse Backfire Probability:**
   - Every Curse Shop purchase independently rolls a **backfire check** with probability:
     ```text
     P_backfire(spend) = backfire_base + (backfire_max - backfire_base) * (1 - exp(-overpay * backfire_rate))
     ```
   - Example defaults (tunable per game on `game_sessions`):
     - `min_curse_cost = 50`
     - `curse_spend_scale = 100`
     - `curse_rarity_floor = 20.0`, `curse_rarity_sigma = 22.0`
     - `curse_backfire_base = 0.08` (8% at minimum spend), `curse_backfire_max = 0.70` (asymptotic cap), `curse_backfire_rate = 1.0`
   - **What happens on a backfire:** The buyer still receives the drawn curse card in their hand (or casts it), **and** immediately gets hit by a self-curse drawn from the game's eligible backfire pool (`can_backfire = true` — excluding box-hardware-only curses like *Fragile Box* when the buyer is a Hunter so the penalty is always meaningful, e.g. *Lethargy*, *Paparazzi*, *Floor is Lava*, *Stranded*, or an inventory blocker).
   - **Risk-Free Curse Rewards:** Tough challenges (such as *Tourist* cards in [`GPS_Tag_Rules_Example.md`](../GPS_Tag_Rules_Example.md)) can grant curses via `[[cards.on_complete]]` with `type = "grant_curse_card"` and `risk_free = true`, bypassing the backfire roll completely and giving players a strategic alternative to gambling in the Curse Shop.
   - **Shop UI Transparency:** As the player drags the spend slider in the Curse Shop, the UI displays live computed odds (e.g., expected rarity range + current **Backfire Risk %**) without spoiling which specific curse will be drawn.

### Curse Channels & Per-Channel Cooldowns (Anti-Swamping)

To prevent frustrating dogpiles and physically contradictory curses (like *Don't Move* overlapping *40 Minute Mile*) **without** taking away Hunters' ability to coordinate combos, every curse belongs to a named **Curse Channel** defined in `pack.toml` under `[channels.<key>]`:

| Field | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `name` | `string` | *required* | User-friendly channel label shown on cards, target status strips, and cast modals (e.g. `"Box Movement"`, `"Photo & Task"`, `"Disruption"`). |
| `description` | `string` | `""` | Short plain-English explanation shown in tooltips / help drawers so players understand what shares a channel. |
| `icon` | `string?` | `None` | Optional icon identifier rendered beside the channel badge. |
| `color` | `string` | `"#ef4444"` | Accent color for channel chips and status indicators. |
| `applies_to` | `"hunted"` \| `"all"` \| `"none"` | `"hunted"` | Who the channel cap & cooldown protect. Defaults to **`"hunted"`** so the lone Hunted team isn't dogpiled in larger games while Hunters can still be stacked freely; set `"none"` (or lower `cooldown_secs`) for small games, or `"all"` to protect Hunters too. Overridable per game on Game Setup. |
| `max_active` | `u8` | `1` | Max simultaneous active curses in this channel on a protected target. |
| `cooldown_secs` | `u32` | `120` | Pause-aware breather on a protected target **after** a curse in this channel expires/ends before another curse in the same channel can be cast on them. |

- **How it plays:**
  - **Asymmetric protection (`applies_to = "hunted"` by default):** Because there is only 1 Hunted team against multiple Hunter teams, channel limits & cooldowns protect the **Hunted** by default while **Hunters have no channel cap or cooldown** (so the Hunted can unload multiple curses onto a dangerous closing Hunter, or rival Hunters can pile onto a leader). Pack authors can set `applies_to = "all"` on any specific channel if they ever want it capped on Hunters too.
  - Different channels are completely independent — Hunters can still pull off high-impact cross-channel combos against the Hunted (e.g. a **Box Movement** curse + a **Photo & Task** curse at the same time).
  - Within the same channel on a protected target, once `max_active` is reached, that channel is occupied until the curse finishes and then enters its **per-channel cooldown** (`cooldown_secs`, tracked as a pause-aware `timed_effects` entry so game pauses freeze cooldowns too).
  - When The Box changes hands on a tag, active `box_movement` curses (and their channel cooldown) reset cleanly for the new Hunted team.
  - **Per-Game Tuning & Cross-Pack Merging:** On Game Setup (before snapshotting), the Gamemaster can override each channel's `applies_to` (`"hunted"` / `"all"` / `"none"`), `max_active`, and `cooldown_secs` to suit the group size, and optionally set **`merge_into`** to combine two differently named channels from separate packs into one canonical channel at snapshot time (rewriting matching cards' `channel` cleanly with cycle detection).

- **Clear Player UI Requirements:**
  - **On Curse Cards in Hand:** Always display the card's user-friendly channel chip (`color` + `icon` + `name`, e.g., `Box Movement`) so players immediately see which cards share a channel vs. combo together.
  - **Target Channel Status Strip (in the Cast Modal & Team Target Picker):** When targeting the **Hunted** (or any target covered by `applies_to = "all"`), show each channel's live status using its friendly `name` and a clear 3-state indicator — while strictly preserving **Curse Anonymity Until Expiry** (never revealing *which* curse is active to other teams):
    - **Ready** (green): `Box Movement — Ready to cast`
    - **Busy / Active** (red): `Box Movement — Active curse (2m 40s left)` *(button disabled or clearly explains when it frees up, without naming the active curse)*
    - **Cooling Down** (amber): `Box Movement — Cooling down (52s left)` *(live ticking countdown so Hunters know exactly when to strike next)*
    - When targeting a **Hunter** on a `hunted`-only channel, show `"No channel limit on Hunters — casts immediately"` (plus their anonymised active curse count if any).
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
   - `game_curse_channels (id, game_id, channel_key, name, description, icon, color, applies_to, max_active, cooldown_secs)`
   - `game_card_templates (id, game_id, pack_id, template_key, layout_json)`
   - `game_cards (id, game_id, pack_id, card_key, kind, category, channel_key, rarity, can_backfire, template_key, definition_json)`
   - Pack asset files referenced by the snapshot remain addressable by content hash (or pack copy) so post-game history always renders the exact card artwork players saw.

---

## 9. Card Studio UI (`/admin/packs`)

A dedicated Gamemaster authoring page integrated into `gps-tag-server`:
- **Pack Browser:** List packs in `packs_dir`, create/duplicate/delete packs, import `.zip`, export `.zip`, and validate TOML/asset integrity with inline error diagnostics.
- **Curse Channels Editor:** Manage `[channels.*]` in `pack.toml` with user-friendly names, descriptions, colors/icons, `max_active`, and `cooldown_secs` — with a live preview of how channel chips and Ready/Active/Cooldown status rows appear to players.
- **Asset & Font Manager:** Upload/preview shared front images, back images, and `.woff2`/`.ttf` fonts into `packs/<id>/assets/`.
- **Template Editor:** Live side-by-side preview of `CardView` (front & back flip toggle) with sliders/numeric inputs for region `x/y/w/h` and font hints (`font`, `size_cqh`, `weight`, `align`, `color`, `shadow`, `overflow`).
- **Card Editor:** Form editor for card metadata, friendly **Channel** dropdown (for curses), numeric `rarity` slider & `can_backfire` toggle, template picker, artwork overrides and "Text drawn on the card" toggles (`hide_regions`), text fields + `[cards.vars]` fill-in pools, economy / `[[cards.on_complete]]` rewards, one verification editor shared by single-step `[cards.verify]` and each `[[cards.checkpoints]]` step (reviewer, capture, `share_evidence_with`, `gm_notes`, and for the AI reviewer: `context`, the live-capture check, yes/no questions with `yes_means` / `no_means`, pass / fail confidence limits per card and per question, questions needed to pass, and choice rewards with their minimum confidence), `[[cards.play_inputs]]`, `[cards.usage]` charges/cooldowns, and declarative `effects` / `on_play` / `on_violation` / `on_expire` blocks — writing clean, nicely formatted TOML back to `packs/<id>/` so you can switch seamlessly between Card Studio and a text editor.
