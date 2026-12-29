# The Card Game File

The card code never asks which game it's in. It reads what it needs from one file, and GPS Tag's is
[`card-game.toml`](../card-game.toml). [Card packs](CARD_PACKS.md) then name what the file defines.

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

## Trying a type out

- **Card Lab** plays GPS Tag's types and one more, *Trap*, which only exists in
  [its own file](../crates/card-lab/src/card-game.toml).
- **Card Studio** on its own reads the file in `CARD_GAME` (this repo's by default), and seeds an
  empty packs folder from the pack in `STARTER_PACK`.

## What still needs code

- A new way to get or use cards, such as an auction. Every type can then use it.
- A new effect. Some effects still name GPS Tag's types and The Box, such as `grant_curse_card`.
  [Step 2 of the plan](MODULES.md) makes those settings. A test in `card_game.rs` lists what's left
  and fails if any other card code names a type.
