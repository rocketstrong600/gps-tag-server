# Flow

[`crates/flow`](../crates/flow) is the part of the server that any wide game needs: games, teams,
players, sign-in, spectators, timers, cash and score, and the live updates to open pages. It never
asks which game it's in. The game answers its questions through one trait, and GPS Tag's answers are
in [`src/server/gps_tag/rules.rs`](../src/server/gps_tag/rules.rs).

Screens aren't in it yet. They move in step 6 of [the plan](MODULES.md), so until then a new game
writes its own pages on top of the functions here.

## What it does

| Module | What's in it |
|---|---|
| `api` | The server functions pages call. Each checks who's asking |
| `model` | What those functions send: `Game`, `Team`, `Player`, `SessionState`… |
| `events`, `live` | Messages to open pages, and the browser's side of listening to them |
| `ui` | Small pieces of page that every screen uses: how an error reads, a photo that opens full screen, a team's picture |
| `gps` | Places on the ground: distances, bearings, headings and outlines |
| `server` | `Flow`, which holds everything the server needs, and its methods for a game's life: `activate`, `start_game`, `pause_game`, `resume_game`, `complete_game`, `delete_game` |
| `server::teams`, `server::team_photos` | Who's on which team, the random draw, and a photo of each team |
| `server::timers` | Anything that runs out. Timers stop while the game is paused |
| `server::ledger` | Each team's cash and points |
| `server::view` | Who's looking at a game, so a page only gets what it may show |

## What the game decides

Every question has a plain answer already, so a game only writes the ones it has a rule for.

| `Rules` method | The question | GPS Tag's answer |
|---|---|---|
| `extra` | What else may everyone see of a game? | Who's Hunted, and how long tag immunity lasts |
| `not_ready` | What else should the Gamemaster fix before the start? | The Box isn't connected, or no card pack is on |
| `activated` | What happens when a game becomes the active one? | The Box's tag gets that game's claim code |
| `started` | How is play set up? | Pick the Hunted, freeze the packs, deal, open the first hold |
| `paused`, `resumed`, `completed` | What else stops and starts with the game? | The hold, The Box's curses, appeal windows |
| `deleted` | What did the game keep outside the database? | Uploaded photos and videos |
| `earned` | What points has play itself given a team? | One for each second it held The Box |
| `capped` | How does a penalty say the team had too little to lose? | In minutes and seconds |
| `expire` | What happens when a timer runs out? | Its card's penalty or cooldown |
| `games_due`, `next_due` | Can a timer be held past its time? | Yes, while proof is being checked |
| `check_teams` | Can the game go on with these teams? | Whoever holds The Box needs a verified player |
| `team_added` | What does a late team get? | The standing cards |
| `send_code`, `drop_code` | How does a player get their confirmation code? | A text from The Box |

The methods that get a transaction run inside the change they're about. If one returns an error,
nothing is saved and the Gamemaster sees its text. What should only happen once the change is saved,
such as telling a machine, goes in the `After` it returns.

## Making a game

```rust
struct Assassin;

#[async_trait]
impl Rules for Assassin {
    async fn started(&self, tx: &mut Tx, game: &Game) -> Result<After> {
        // Give each team another to catch…
        Ok(nothing())
    }
}

let flow = Flow::new(pool, EventBus::new(), Config { admin_password, ..Config::default() }, Assassin);
flow.start(); // the timers, and clearing old sign-ins
```

Then, in the web server:

- Merge `events::routes()` and `team_photos::routes()`. The app's state needs `FromRef` to `Flow`.
- Give Leptos the `Flow` as context, for Flow's server functions.
- In the browser, call `provide_live_events` with a function that says which data each message of the
  game's own makes stale.

[`another_game.rs`](../crates/flow/tests/another_game.rs) runs a whole game of Assassin this way.

### The tables

[`schema.sql`](../crates/flow/schema.sql) is every table Flow uses. A new game copies it into its
first migration, and can add tables that link to these and columns of its own.

- To fill in its own columns on `game_sessions`, it passes them to `games::create`.
- To show them to everyone, it returns them from `extra`. They're sent beside the game's other fields.
- To read them on the server, it wraps `Game` in a struct with its own fields, as GPS Tag's
  `GameSession` does.

GPS Tag made these tables before Flow existed, so it keeps its own migrations, and a test checks they
still match `schema.sql`. Two names in there are GPS Tag's history: points are stored as `time_secs`,
and timers are in `timed_effects`.

### Points

Points go in the ledger, with a reason the Gamemaster sees. Use `ledger::record` to add some and
`ledger::record_score` for a penalty, which never takes more than the team has. A game whose score
grows by itself, as GPS Tag's does while a team holds The Box, answers `earned` too.

### Timers

`timers::add` starts one inside a transaction, on a team or on everyone. After saving, call
`Flow::timers_changed` so the scheduler and pages know. When it runs out, Flow calls `expire`. A game that does something then
calls `timers::expire_due` there and goes through what it returns.

### Live updates

Flow sends `FlowEvent`s. A game defines its own beside them, and turns each into a `LiveEvent` to
send. Every message goes to a chosen audience: everyone, the Gamemasters, one game or one team.

## Keeping it that way

`another_game.rs` also fails if Flow's code names The Box, a role, a card type or anything else of
GPS Tag's.

## Still in GPS Tag

- The pages, the game log and the scoreboard (step 6).
- Creating a game, because GPS Tag's also sets up its cards.
- Links from timers to cards, and GPS Tag's columns on `game_sessions` (step 8).
