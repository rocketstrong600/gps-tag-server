# Splitting the project into parts

**Status: approved 29 December 2026. All eight steps are built. [`UI_KIT.md`](UI_KIT.md),
[`FLOW.md`](FLOW.md), [`PROOF.md`](PROOF.md), [`CARDS.md`](CARDS.md), [`MAP.md`](MAP.md) and
[`MESSAGES.md`](MESSAGES.md) describe the parts, and [`games/assassin`](../games/assassin/README.md) is a
small game made of them, to copy.**

The aim is a set of parts that GPS Tag is made out of, so that a new wide game can use the
parts it wants and add only its own rules. A new game is its own small Rust project. It isn't
a mode inside GPS Tag.

The test for the whole plan: a part never mentions The Box, Hunters, the Hunted, challenges,
curses or power-ups. Only GPS Tag does.

---

## 1. The parts

| Part | What it holds | Where it is now |
|---|---|---|
| **UI kit** | Buttons, drawers, page layouts, base styles | `crates/ui-kit` |
| **Flow** | Games, teams, players, sign-in, lobby, start/pause/end, pause-aware timers, cash and score ledger, live updates, game log, spectators, the Gamemaster and player page frames | `crates/flow` |
| **Proof** | Camera, uploads, AI decisions, Gamemaster review, appeals | `crates/proof` |
| **Cards** | Pack format, Card Studio, the hand and table, animations, decks, shops, playing a card | `crates/card-studio` |
| **Map** | Map view, drawn sectors, place search, compass | `crates/map` |
| **Messages** | Message queue, delivery tracking, retries. How a message is sent (Box modem, webhook) plugs in | `crates/messages` |

**Stays in GPS Tag:** The Box, claiming and tag immunity, Hunter/Hunted, time held as the
score, *Projection* and *Decoy*, the road check, the three card types and the rules text.

Each part owns its server code, pages, styles, database tables and tests. `card-studio` and
`card-lab` already show this works: they're separate crates with their own server functions
and pages, and each runs without GPS Tag.

### Which part may use which

```text
        GPS Tag            your next game
           │                     │
           ▼                     ▼
        Cards ──► Proof     Map     Messages
           │        │        │         │
           └────────┴───┬────┴─────────┘
                        ▼
                      Flow ──► UI kit
```

Arrows only go down. A game can leave out Cards, Map or Messages, and Proof too if it has no cards.
Proof doesn't need Cards, so a game can ask for a photo without a card being involved.

---

## 2. What a part asks the game

A part that needs a rule asks the game for it. These are the questions, and GPS Tag's answers:

| Question | Asked by | GPS Tag's answer |
|---|---|---|
| Which card types exist? | Cards | Challenge, Curse, Power-up |
| Which roles are there, and who has each now? | Cards, Flow | Whoever holds The Box is Hunted; the rest are Hunters |
| Who does this card's target mean? | Cards | The Hunted, one Hunter, any team, every Hunter |
| Which extra effects and actions can cards have? | Cards | The Box curses, *Projection*, *Decoy*, *Stranded*… |
| Where does a location card point? | Cards, Proof | The Box, moved by *Projection* or *Decoy* |
| Can this team play, discard or be targeted now? | Cards | Tag immunity, the mandatory challenge |
| What happens when proof is approved? | Proof | The card pays out |
| What is the score, and who is winning? | Flow | Time held, longest first |
| What happens at start, pause and end? | Flow | Pick the Hunted, open a hold, deal the cards |
| What goes on the player's top bar and the Gamemaster's tabs? | Flow | Role, Box status, the Map tab |

An example with other answers is the Assassin game run by hand last year. The target is "the
team you were assigned", the score is catches, and approving a catch assigns the next target.

---

## 3. Card types that aren't hard-coded

`CardKind` was a fixed list of three, checked in about 170 places across 25 files, plus the
database's own rules. Almost none of those checks cared that a card *was* a curse. They wanted to
know something about it: is it bought blind, does it run out, is it played on someone?

So each type is a short definition that answers those questions, and the code reads the
answer. GPS Tag's three:

| | Challenge | Curse | Power-up |
|---|---|---|---|
| **How you get it** | Draw from a pile | Mystery buy: spend and rarity set the odds | Face-up shop |
| **Stock** | Limited, reshuffled | Limited, reshuffled | Never runs out |
| **How you use it** | Prove it for a reward | Play it | Play it |
| **Target** | Never | Always | Optional |
| **Can backfire** | No | Yes | No |
| **Uses channels and cooldowns** | No | Yes | No |
| **Can be in every hand all game** | No | Yes | No |
| **Can be passed to another team** | Yes | No | No |
| **Card says which role may use it** | No | No | Yes |
| **Who played it stays secret until it ends** | No | Yes | No |

A definition also holds the type's name, plural, colour and plain card art. They're in
[`card-game.toml`](../card-game.toml), and [`CARD_GAME.md`](CARD_GAME.md) explains each setting.

- **A new type is a new block in the file, with no code.** A new *way* of getting or using
  cards, such as an auction, is still code: one new option that every game can then use.
- **The game owns the types, and packs name them.** Cards keep `kind = "curse"`, so
  today's packs load unchanged. The same challenge pack can then work under different rules in
  another game. A pack that names a type the game doesn't have is refused with a clear message.
- **Hand limits, starting deal, discard fee and odds are set per type** on the Setup tab, and
  the database keeps them in a row per type instead of columns such as `curse_hand_limit`. The
  rest of a definition isn't copied into the database, because it's built into the server and
  the code that reads it.
- **The table draws whatever piles the types need,** not one challenge pile, one curse pile and
  one power-up shop.
- **Card Studio shows fields by property.** Rarity appears for any mystery-buy type, not "if
  curse".

### Effects and actions

Effects were a fixed list too, and it included The Box. Now the game lists them in its file, with
the fields a pack fills in. Card Studio builds its forms from that. The card engine runs the ones
that only move cards about, and the game has the code for its own:

- **Built into Cards:** swap hands, assign a card, block a type of card, fill a hand slot, pay
  or charge, draw cards.
- **Added by GPS Tag:** the Box curses, *Projection*, *Decoy*, *Stranded*, and the location
  cards that read The Box.

Effects that named a type take it as a setting. *Lethargy* is "block cards of this type", set to
power-ups. GPS Tag's answers to section 2 for cards, and the code for its effects, are in
[`src/server/gps_tag.rs`](../src/server/gps_tag.rs) and the folder beside it.

---

## 4. Steps

GPS Tag works and could go live after every step. Steps 1 and 2 change code where it is; from step
3, code moves out into parts.

| | Step | Size | What you get |
|---|---|---|---|
| 1 | Card types become data (done) | Large | New card types without code, in GPS Tag too |
| 2 | The game supplies roles, targets and effects (done) | Medium | Cards stops knowing about Hunters and The Box |
| 3 | Flow's core moves out (done) | Large | Games, teams, sign-in, timers and score for any game |
| 4 | Proof moves out (done) | Medium | Photo, video, GPS and AI checks for any game |
| 5 | The rest of Cards moves out (done) | Medium | The full card game as one part |
| 6 | Screens and styles move out (done) | Large | Lobby, hand, scoreboard and Gamemaster pages to reuse |
| 7 | Map and Messages move out (done) | Medium | Both become optional |
| 8 | Each part owns its tables; build a sample game (done) | Medium | Proof that a new game needs no GPS Tag code |

**1. Card types become data.** This comes first because nothing else has to move for it.
   1. Write the three definitions in code and replace each type check with the property it
      means. Nothing changes on screen or in the database.
   2. Make the type a name instead of a fixed list, load the definitions from the file, and
      rebuild the tables whose rules list the three types.
   3. Make the card table, Card Studio, Setup tab and wording follow the definitions. The starter
      pack, now built inside the card code, becomes GPS Tag's.

   *Done when* Card Lab plays a fourth type that exists only in its file, and a test fails if the
   card code names a GPS Tag type.

**2. The game supplies roles, targets and effects.** `TeamRole`, `TargetKind`, `Recipient` and the
effect list become names the game registers, with its code behind them. `signature()`, the one
place that says where location cards point, becomes the game's answer.
*Done when* the test from step 1 also covers The Box, Hunter and Hunted.

**3. Flow's core moves out.** It goes before Proof and Cards because nearly every table links to a
game, team or player. `src/models.rs` and `AppState` are shared by everything, so each part gets
its own types and state, and the app joins them. The live-update events split the same way.
*Done when* a game that isn't GPS Tag runs from start to end on Flow alone, and a test fails if Flow
names something of GPS Tag's.

**4. Proof moves out.** A submission points at "what it's for" instead of always at a card. Today
Proof calls seven functions in the card code; those become one "proof was decided" call to whoever
asked for it. Distances and bearings go to Flow, because Proof and Map both measure with them and
neither may use the other.
*Done when* a game with no cards takes and judges proof, and a test fails if Proof names a card or
something of GPS Tag's.

**5. The rest of Cards moves out.** The card engine, its server functions and the hand and play
screens join `card-studio`. What the hand draws with GPS Tag's map and compass stays behind, as the
game's answer to what the hand asks. The small pieces every page shares go to Flow, and the sheet a team
sends proof from goes to Proof.
*Done when* a game that isn't GPS Tag deals, plays and pays out cards on Cards, Proof and Flow alone.

**6. Screens and styles move out.** The page frames get slots that the game fills: top bar, tabs,
score rows. Each part takes its own styles, and `style/game-table.css`, which was a catch-all, gets
divided between them.
*Done when* a game that isn't GPS Tag opens every page on Flow alone, and its Gamemaster's page with
the cards added.

**7. Map and Messages move out.** A game without Messages shows its notices on screen only. The live map
gets a game's marks already drawn, so it doesn't have to know what they are.
*Done when* a game that isn't GPS Tag texts its players on Messages and Flow alone, and shows what it
likes on Map and Flow alone.

**8. Own tables, sample game.** Each part has its own migrations, which a game runs as it opens its
database. Three links pointed the wrong way: timers to cards, submissions to cards, and `game_sessions`
to GPS Tag's own settings. Steps 3 to 5 had turned them round already. A submission says who asked for
it and by what number, and whatever is above a table adds its own columns to it, so Flow and Proof don't
name any of them and no rows had to move. The sample is [Assassin](../games/assassin/README.md), a very
small game with its own card types and no Box, kept in the repo and tested with everything else.
*Done when* the sample is played from sign-up to the second target in a browser, with none of GPS Tag's
code.

A new game needs little more than its rules, its card file and the words on its pages.

---

## 5. Rules for every step

- **No change for players.** The existing Rust and browser tests pass as they are. A test is only
  edited where it names something that was renamed.
- **Both packs load, save and export the same** as before the step.
- **Real game data keeps working.** Each database change is rehearsed on a copy of the live
  database first. GPS Tag's 20 existing migrations stay as they are. When tables move to a part, its
  first migration is marked as already applied (SQLx has `Migrator::skip` for this), and a
  test checks that an old and a new database end up with the same tables.
- **No game rules get changed on the way.** Balance changes are separate work.
- **One commit per change,** so any of them can be dropped.

---

## 6. Decisions

1. **Everything lives in one repo, with games side by side** (decided). A change to a part and the
   games using it can then be made and tested together. The styles are also simpler, because
   Tailwind only includes classes from files it scans. A game can still move to its own repo later
   and use the parts as Git dependencies, as `gps-tag-box` does with `box-proto`.
2. **Card types are defined in a file.** A new type usually comes with a new game, so it's rare. An
   editor in Card Studio can be added later without redoing anything.

## 7. Not in this plan

A webhook replacement for The Box's messages, playing without a Gamemaster, balance changes, and any
particular new game. The parts make each of these easier, but none of them is needed for the split.
