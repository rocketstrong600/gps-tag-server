# The Card Game File

The card code never asks which game it's in. It reads what it needs from one file, and GPS Tag's is
[`card-game.toml`](../card-game.toml). [Card packs](CARD_PACKS.md) then name what the file defines.
[Cards](CARDS.md) covers the rules a game writes in code, and how to put the card game in a new one.

## Card types

The code never asks which type a card is either. It asks what the type is like: does it run out,
how does a team get it, is it played on someone? A new type is a new `[[types]]` block, with no
code. A pack names a type in each card's `kind`. One with a type the game doesn't have is refused,
and the message lists the ones it does.

```toml
name = "GPS Tag"        # on plain card backs

[[types]]
id = "trap"
name = "Trap"
plural = "Traps"
colour = "emerald"
get = "draw"
stock = "limited"
use = "play"
target = "required"
hostile = true
hand_limit = 2
discard_fee = 0
```

Piles, hands and lists follow the order of the blocks.

| Setting | Values | What it decides |
|---|---|---|
| `id` | Lowercase letters, digits, `-`, `_` | The `kind` packs and the database use. Don't change it once a game has been played with it |
| `name`, `plural` | Text | Every label and message. Inside a sentence they're in lowercase |
| `colour` | `cyan`, `rose`, `amber`, `emerald`, `grey` | Labels in Card Studio |
| `get` | `draw` | Free, from a pile |
| | `mystery` | Bought unseen. The spend sets how rare the card is likely to be, and the chance it backfires. Its cards need a `rarity`, and the type needs `[types.odds]` |
| | `shop` | Bought face up, at each card's own price |
| | `given` | Only from rewards and the Gamemaster |
| `stock` | `limited` | Each card has `copies`. Used ones are shuffled back in when the pile runs out |
| | `unlimited` | There's always another |
| `use` | `prove` | The team does what the card says and sends proof, for a reward |
| | `play` | The team swipes it up, and its effects happen |
| `target` | `never`, `optional`, `required` | Whether playing it picks out another team |
| `hostile` | `true` | It's against the team it lands on. Who played it stays secret until it ends |
| `by_role` | `true` | Each card says which side can use it (`used_by`) |
| `channels` | `true` | Cards can belong to a channel, which limits how many run on a team at once |
| `can_stand` | `true` | A card can be in every team's hand all game (`standing`) |
| `can_pass` | `true` | Another card can hand one of these to another team |
| `hand_limit` | 1 or more | How many a team can hold before it can't get more. Leave it out for no limit |
| `starting` | 0 or more | How many each team is dealt |
| `discard_fee` | 0 or more | What throwing one away costs. Leave it out if it can't be thrown away |
| `[types.odds]` | `rarity_sigma`, `steps` | What each spend is worth: see [the Curse Shop](CARD_PACKS.md) |
| `art` | Colours | The plain cards a new pack starts with: `front` (background, border, lines), `back` (background, lines), `category` and `badge` text |

The flags are `false` unless set. The server checks the file as it starts, and stops with the
reason if a type makes no sense, such as a pile that never runs out.

### A game's own numbers

`hand_limit`, `starting`, `discard_fee` and the odds are where a new game starts. The Gamemaster
changes them for one game in its Setup tab, and `game_card_types` keeps them. Everything else comes
from the file, which is built into the server. So a change to a type's rules reaches running games
with the next build, but a change to its numbers only reaches new ones. Don't change `get` or
`stock` while games use the type: their piles were dealt under the old rule.

## Roles

A role is a side a team can be on. Every team starts in the first one. Packs use a role's `id`
wherever a card says who can use it, whom it's played on or who an action pays.

```toml
[[roles]]
id = "hunted"
name = "Hunted"
plural = "Hunted"
holds = "The Box"
near = "within_box_m"
immunity = "tag immunity"
```

| Setting | What it means |
|---|---|
| `id` | Don't change it once a pack uses it |
| `name`, `plural` | Labels and messages: "A Hunter team", "All Hunters" |
| `holds` | The thing that gives a team this role. Only one team can hold it, so a card played on this role asks for no team. One role at most has it |
| `near` | The `kind` of a GPS rule that measures to that thing |
| `immunity` | What protects a team for a while after it takes the thing. A card can be made to wait it out |

Packs can play a card on a role, pay it, or limit a channel to the one team that holds something. For
the other roles they can also say `all_<plural>`, such as `all_hunters`, for every team at once.

The file only names the sides. [`src/server/gps_tag.rs`](../src/server/gps_tag.rs) says which team
is on which, from who holds The Box.

## Channels

`[channels.<id>]` is a channel every pack has unless it changes it, written as a pack writes one
(see [Card Packs](CARD_PACKS.md)).

## Effects

An effect is one thing a played card can do. Each `[[effects]]` block names one and the fields a
pack fills in for it. Card Studio's form, the validator's limits and the pack format all come from
the block.

```toml
[[effects]]
id = "stranded"
label = "Stranded"
summary = "The target can't cross a road."
breakable = true
fields = [
    { key = "duration_secs", label = "Duration (seconds)", kind = "seconds", start = 300 },
]

[[effects]]
id = "lethargy"
label = "Lethargy"
summary = "The target can't use power-ups."
does = { block_cards = "powerup" }
```

| Setting | What it means |
|---|---|
| `id` | The `type` packs and the database use. Don't change it once a pack uses it |
| `label`, `summary` | What Card Studio and messages call it, and one line on what it does |
| `fits` | The cards it belongs on: `played` (the default), `hostile`, `helpful` or `any` |
| `does` | What the card engine does for it (below). Without it, the game has the code |
| `on_holder` | `true`: it works on the thing one team holds, so its card has to be a hostile one played on that team |
| `helps` | `{ role, why }`: the one side it's any use to. Card Studio warns when a card leaves that side out |
| `breakable` | `true`: the target can break it, which runs the card's `on_violation`. The Gamemaster can always say so |
| `reads_position` | `true`: it measures from where the player is, so playing it asks for their location |
| `compass` | `true`: the card points the way with the phone's compass |
| `on_map` | `true`: what it finds shows on the map |
| `fields` | What a pack fills in |

### What the card engine can do

An effect with one of these needs no code, and brings its own fields:

| `does` | What happens | Fields |
|---|---|---|
| `"swap_hands"` | The two teams trade the cards that can be passed on | |
| `"pass_card"` | A card from the player's hand goes to the target, against the clock | `input` |
| `{ block_cards = "<type>" }` | The target can't use cards of that type for a while | `duration_secs` |
| `"fill_slot"` | Takes the place of one of the target's cards until it's paid off | `remove_cost_cash` |
| `"by_hand"` | The Gamemaster is told what it says, and does it | `handler`, `params` |

Paying, charging, drawing cards and sending messages aren't effects. They're
[actions](CARD_PACKS.md), which every game has.

### Fields

| Setting | What it means |
|---|---|
| `key` | Its name in a pack |
| `label`, `help`, `example` | What Card Studio shows |
| `kind` | `seconds`, `integer`, `number`, `yes_no`, `text`, `long_text`, `direction`, `distance`, `hand_card` or `params`. A `direction` or `distance` can also be `{ input = "key" }`, for the player to choose |
| `min`, `max` | The limits of a number |
| `below` | The key of another field this one has to stay below |
| `default` | What it is when a card leaves it out |
| `optional` | `true`: a card can leave it blank. Card Studio leaves it out of the pack too when it's at its `default` |
| `start` | What a new one starts as in Card Studio, if that isn't the `default` |

### The code for an effect

GPS Tag's own effects are in [`src/server/gps_tag/`](../src/server/gps_tag/effects.rs): the Box
curses, *Projection*, *Decoy*, *Stranded* and the location cards. `Effect` there has a variant for
each, with the fields its block lists. A test plays through the file and fails if an effect has
neither `does` nor code.

## Recipes

A recipe is a button in Card Studio that fills a new card in. `kind` is the type it's for, and
`[recipes.card]` is written as a pack writes a card.

## Trying a type out

- **Card Lab** plays GPS Tag's types and one more, *Trap*, which only exists in
  [its own file](../crates/card-lab/src/card-game.toml).
- **Card Studio** on its own reads the file in `CARD_GAME` (this repo's by default), and seeds an
  empty packs folder from the pack in `STARTER_PACK`.

## Keeping it that way

`card_game.rs` has a test that fails if the card code names one of GPS Tag's types, roles or
effects, or The Box. [`another_game.rs`](../crates/card-studio/tests/another_game.rs) runs the card
code with a game that shares nothing with GPS Tag.

## What still needs code

- A new way to get or use cards, such as an auction. Every type can then use it.
- A new effect that the card engine can't already do.
