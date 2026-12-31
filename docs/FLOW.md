# Flow

[`crates/flow`](../crates/flow) is the part that any wide game needs: games, teams, players, sign-in,
spectators, timers, cash and score, the game log, the pages that show them, and the live updates to
those pages. It never asks which game it's in. The game answers its questions through two traits:

- **`Rules`**, on the server. GPS Tag's answers are in
  [`src/server/gps_tag/rules.rs`](../src/server/gps_tag/rules.rs).
- **`Screens`**, on the pages. GPS Tag's are in [`src/ui/screens.rs`](../src/ui/screens.rs).

## What it does

| Module | What's in it |
|---|---|
| `api` | The server functions pages call. Each checks who's asking |
| `model` | What those functions send: `Game`, `Team`, `Player`, `SessionState`… |
| `events`, `live` | Messages to open pages, and the browser's side of listening to them |
| `ui` | The pages, made with the [UI kit](UI_KIT.md), and `Screens`, for what a game puts on them |
| `gps` | Places on the ground: distances, bearings, headings and outlines |
| `server` | `Flow`, which holds everything the server needs, and its methods for a game's life: `activate`, `start_game`, `pause_game`, `resume_game`, `complete_game`, `delete_game` |
| `server::teams`, `server::team_photos` | Who's on which team, the random draw, and a photo of each team |
| `server::invites` | The invite link a new player needs. Without it a visitor can only sign in, and isn't told which game is on |
| `server::timers` | Anything that runs out. Timers stop while the game is paused |
| `server::ledger` | Each team's cash and points |
| `server::scores`, `server::log` | The scoreboard, and what has happened |
| `server::view` | Who's looking at a game, so a page only gets what it may show |

## What the game decides

Every question has a plain answer already, so a game only writes the ones it has a rule for. Only
`Screens::new_game` has to be written.

### On the server

| `Rules` method | The question | GPS Tag's answer |
|---|---|---|
| `extra` | What else may everyone see of a game? | Who's Hunted, and how long tag immunity lasts |
| `private` | What else may only the Gamemaster see? | The claim code, and the settings |
| `not_ready` | What else should the Gamemaster fix before the start? | The Box isn't connected, or no card pack is on |
| `activated` | What happens when a game becomes the active one? | The Box's tag gets that game's claim code |
| `started` | How is play set up? | Pick the Hunted, freeze the packs, deal, open the first hold |
| `paused`, `resumed`, `completed` | What else stops and starts with the game? | The hold, The Box's curses, appeal windows |
| `deleted` | What did the game keep outside the database? | Uploaded photos and videos |
| `earned` | What points has play itself given a team? | One for each second it held The Box |
| `scores` | What else does the scoreboard show? | Who's Hunted, holds and curses |
| `points` | How are points said? | In minutes and seconds |
| `capped` | How does a penalty say the team had too little to lose? | The same way |
| `log` | What else happened, and what in the log isn't for everyone? | Handoffs, cards and proof. A curse keeps its secret until it ends |
| `expire` | What happens when a timer runs out? | Its card's penalty or cooldown |
| `games_due`, `next_due` | Can a timer be held past its time? | Yes, while proof is being checked |
| `check_timer`, `end_timer` | May the Gamemaster start this timer by hand, and what does ending one do? | Tag immunity only starts by itself. A broken curse takes its penalty |
| `check_teams` | Can the game go on with these teams? | Whoever holds The Box needs a verified player |
| `team_added` | What does a late team get? | The standing cards |
| `send_code`, `drop_code` | How does a player get their confirmation code? | A text from The Box |

The methods that get a transaction run inside the change they're about. If one returns an error,
nothing is saved and the Gamemaster sees its text. What should only happen once the change is saved,
such as telling a machine, goes in the `After` it returns.

### On the pages

| Page | What's on it | What a game can add with `Screens` |
|---|---|---|
| `HomePage` | A player signing up, picking a team, playing, and the final scores | `playing`, the whole page while the game runs, with `GameHud` for the top of it; `team_camera` |
| `SpectatorPage` | The scoreboard and the log | `watching`, between the two |
| `AdminHome` | The Gamemaster's games | `new_game`, the form that makes one; `gm_home`, more sections; `gm_links`, links to its other pages |
| `AdminGamePage` | One game: Live, Log and Setup tabs, and a sheet for each team | `gamemaster`, below |

The rest of `Screens` is about how things read: `words` and `gm_words` for names and examples,
`phone_hint` for why a new player is asked for a number, `score` and `read_score` for points,
`score_icon`, `score_row` for a team's line on the scoreboard, and `log_filters`.

`gamemaster` returns a `GmScreens`, which fills the slots of that last page:

| `GmScreens` method | What it adds | GPS Tag's |
|---|---|---|
| `play_tabs`, `more_tabs` | Tabs of its own | Map and Cards; Dev |
| `note`, `codes`, `failures` | To the top of the page | How long tag immunity lasts; the claim code |
| `above_scores` | What needs the Gamemaster during play | Proof to review |
| `setup_links`, `before_teams`, `after_teams` | Sections of the Setup tab | Settings and packs; Echo sectors |
| `sheet` | Marks, buttons and forms on a team's sheet | The Hunted badge, **Give them The Box**, a text message |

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

- Merge `events::routes()`, `invites::routes()` and `team_photos::routes()`. The app's state needs `FromRef` to `Flow`.
- Give Leptos the `Flow` as context, for Flow's server functions.

And in the app, which the server and the browser share:

```rust
#[component]
fn App() -> impl IntoView {
    provide_live_events(stale);         // which data each message of the game's own makes stale
    provide_screens(AssassinScreens);   // its `Screens`
    view! {
        <Router>
            <ConnectionWarning />
            <Routes fallback=NotFound>
                <Route path=path!("/") view=HomePage ssr=SsrMode::Async />
                <Route path=path!("/spectate") view=SpectatorPage ssr=SsrMode::Async />
                <Route path=path!("/spectate/:code") view=SpectatorPage ssr=SsrMode::Async />
                <Route path=path!("/admin") view=AdminHome ssr=SsrMode::Async />
                <Route path=path!("/admin/game/:id") view=AdminGamePage ssr=SsrMode::Async />
            </Routes>
        </Router>
    }
}
```

The pages link to each other, so they need these addresses. Their styles are in
[`style/flow.css`](../crates/flow/style/flow.css), and [UI kit](UI_KIT.md#styles) says how to
include them.

A game makes its own server function to create a game, because it has settings of its own. It calls
`games::create`, and its form can use `CreateGameFields` for what every game asks.

[`another_game.rs`](../crates/flow/tests/another_game.rs) runs a whole game of Assassin this way, and
opens each of its pages. The [sample game](../games/assassin/README.md) is that game with cards and a
web server of its own, to copy.

### The tables

Each part looks after its own tables, in the `migrations` folder of its crate. A game runs them as it
opens its database, Flow's first, and then its own:

```rust
for part in [flow::server::tables(), proof::server::tables(), card_studio::server::tables()] {
    part.run(&pool).await?;
}
sqlx::migrate!().run(&pool).await?;
```

So a part can change its tables later, and every game that uses it gets the change. Each part keeps its
own count of which have run. Two rules keep that safe:

- **Never edit a migration that a game has run.** Even a changed comment stops the server from starting.
  Add another instead.
- **A part's later migrations only add.** A game or a part above may have added columns to the same
  table, and making the table again would lose them.

Copy a part's `build.rs` beside your own `migrations` folder. Without it, Cargo doesn't notice a new
migration until some code changes too.

A game's own migrations can add tables that link to these, and columns:

- To fill in its own columns on `game_sessions`, it passes them to `games::create`.
- To show them to everyone, it returns them from `extra`. They're sent beside the game's other fields.
- To read them on the server, it wraps `Game` in a struct with its own fields, as GPS Tag's
  `GameSession` does.

GPS Tag is older than the parts, so its own migrations make each part's first tables. It counts those as
run, and only runs the later ones ([`src/server/tables.rs`](../src/server/tables.rs)). A test checks that
both ways make the same tables. Two names in there are GPS Tag's history: points are stored as
`time_secs`, and timers are in `timed_effects`.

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

`another_game.rs` also fails if Flow's code or styles, or the UI kit's, name The Box, a role, a card
type or anything else of GPS Tag's.
