# Cards

[`crates/card-studio`](../crates/card-studio) is the card game: packs, Card Studio, the player's hand,
decks, shops, playing a card, what cards do and what they pay. It never asks which game it's in. It's
built on [Proof](PROOF.md) and [Flow](FLOW.md).

A game tells it three things. The first has to be written, and the other two have plain answers already:

1. **What its cards are like**, in one file. [The Card Game File](CARD_GAME.md) covers that, and
   [Card Packs](CARD_PACKS.md) covers the cards themselves.
2. **Its rules**, in the `CardRules` trait. GPS Tag's are in
   [`src/server/gps_tag/cards.rs`](../src/server/gps_tag/cards.rs).
3. **What only it can draw**, in the `HandScreen` trait. GPS Tag's are in
   [`src/ui/hand.rs`](../src/ui/hand.rs).

## What it does

| Module | What's in it |
|---|---|
| `card_game`, `card_type`, `role`, `effect` | What the game's file says |
| `schema`, `registry`, `rules`, `storage` | The pack format, what a card can do, payouts and odds, and the packs folder |
| `studio`, `card_view` | Card Studio, and drawing a card |
| `card_table`, `card_motion`, `card_drawing` | The piles, fan and shops, how cards move, and what's drawn on them |
| `hand` | `PlayerHand`, the whole Hand pane: getting, playing, proving and throwing away cards, and what the team has learned |
| `gm` | The Gamemaster's side: proof to review, every team's hand, and a game's packs and settings |
| `proving` | What a card asks a team to prove, as Proof reads it |
| `api` | The server functions pages call. Each checks who's asking |
| `model`, `events` | What those functions send, the messages to open pages, and what each makes stale |
| `server` | `Cards`, which holds everything the server needs, and `Action`, everything that can be done with a card |
| `server::snapshot` | A game's own copy of its packs, made as it starts |
| `server::settings` | The numbers the Gamemaster can change for each card type |
| `server::log` | What each viewer may know of a card in the game's log |
| `server::asker` | `CardAsker`, which asks for proof and pays it out |

## What the game decides

Every question has a plain answer already, so a game only writes the ones it has a rule for.

| `CardRules` method | The question | GPS Tag's answer |
|---|---|---|
| `holder`, `last_taken` | Who has the thing one team holds, or had it at a given time, and who took it last? | Whoever has The Box |
| `thing_at` | Where is it? | The Box's latest fix |
| `immunity` | How long is its holder safe from cards that wait for that? | Tag immunity |
| `secs_played` | How long has play gone on since then? | The time The Box was held, which leaves out pauses |
| `areas` | Where on the map can a player pick a spot? Without this, anywhere | Inside the Echo sectors |
| `send` | How does a message get to a team's phones? | A text or a call from The Box |
| `lasts`, `start`, `press` | What does one of the game's own effects do? | The Box curses, *Projection*, *Dowsing*… |
| `look_up` | What does a card need from outside the database first? | The Box's fix, and the nearest place for *Take-Out* |
| `end_with_the_hold` | Which effects end when their team hands the thing over? | *Projection* and *Decoy* |
| `seal`, `in_play` | What does a card say, and what can its team do with it, while it works? | "Go back across the road", or the *Dowsing* compass |
| `finding` | What may a page see of what a card found out? | A bearing, a distance, a sector… |
| `changed` | A change was saved. Who else needs to know? | The Box, and the message queue |

`holder` to `immunity` are for a game with a role that `holds` something. `CardRules` adds to Flow's
`Rules`, so one type answers both.

An effect the file gives a `does` needs none of this.

### On the screen

| `HandScreen` method | What it draws | Without it |
|---|---|---|
| `before_play` | Something to ask as a card is swiped, such as the phone's leave to use its compass | Nothing is asked |
| `bearing` | Which way something is, while a card points at it | Nothing |
| `finding` | What a card found out | Its words |
| `places` | Where teams were when they sent proof | Their coordinates |
| `pick_place` | How a player picks a place for a card | A box to type coordinates in |

## Making a game

```rust
#[derive(Clone)]
struct Assassin { packs: String }

#[async_trait]
impl Rules for Assassin {
    async fn started(&self, tx: &mut Tx, game: &Game) -> Result<After> {
        snapshot::snapshot_game_packs_tx(tx, game.id, &self.packs).await.map_err(ServerFnError::new)?;
        deal_tx(self, tx, game.id, unix_now(), &mut StdRng::from_os_rng()).await?;
        Ok(nothing())
    }

    async fn expire(&self, tx: &mut Tx, game: i64, now: i64) -> Result<After> {
        let changes = expire_due(self, tx, &mut StdRng::from_os_rng(), game, now).await?;
        let rules = self.clone();
        Ok(Box::new(move |flow| publish_game(flow, &rules, game, &changes)))
    }

    // The Gamemaster ends a card's effect by hand. Without this, nothing the card
    // says about its end happens.
    async fn end_timer(&self, tx: &mut Tx, game: i64, timer: i64, status: TimerStatus, now: i64) -> Result<Option<After>> {
        let Some(changes) = end_by_hand(self, tx, game, timer, status, now).await? else { return Ok(None) };
        let rules = self.clone();
        Ok(Some(Box::new(move |flow| publish_game(flow, &rules, game, &changes))))
    }

    // Without this, the log tells everyone who played a card against whom.
    async fn log(&self, conn: &mut SqliteConnection, game: &Game, viewer: Viewer, log: &mut Log) -> Result<()> {
        card_studio::server::log::show(conn, game.id, viewer, log).await
    }

    // `games_due` and `next_due` pass on what `card_studio::server` says: a
    // card's deadline waits while its proof is being decided.
}

impl CardRules for Assassin {} // plus the game's own effects, if it has any

card_game::install(CardGame::parse(include_str!("card-game.toml"))?); // before anything reads a card
let flow = Flow::new(pool, EventBus::new(), config, rules.clone());
let proof = Proof::new(flow.clone(), proof_config, worker)
    .asked_by(CARD, CardAsker::new(Arc::new(rules.clone())));
let cards = Cards::new(flow.clone(), rules, packs_dir);
```

As it makes a game, it also calls `new_game_tx`, which stores each type's numbers and turns on packs.
When a team joins late, `team_added` can call `deal_standing_tx`. If one team holds something, the
game calls `claim_block` before the thing changes hands and `handoff_tx` as it does.

Then, in the web server:

- Merge `storage::routes()` for Card Studio and `snapshot::routes()` for the artwork of games being
  played. Card Studio also needs `Cards::studio()` as an Axum extension, which says who may edit.
- Give Leptos the `Cards` as context, beside the `Flow` and the `Proof`.
- Put `CardGameData` in every page, and call `card_game::install_from_page` in the browser before
  anything draws a card.

And on the page:

- Add `card_studio::events::stale` to what `provide_live_events` is given.
- Show `PlayerHand` with the team's `player_table`, its cash, the other teams and the game's
  `HandScreen`.
- Put what's in `gm` in the slots of [Flow's page](FLOW.md#on-the-pages) for one game: `hands_tab` in
  `play_tabs`, `AdminReviewPanel` in `above_scores`, `AdminGameSettingsPanel` and
  `AdminGamePacksPanel` in `before_teams`. `hand_address` is a link to one team's hand.
- Give Card Studio its page, `AdminPacksPage`, at `/admin/packs`. The packs panel links to it.
- Put the player's page in a `<div class="game-screen">`: `GameHud`, `PlayerHand` and any side drawers.
  It fills a phone's screen, upright or on its side.
- Include [`style/cards.css`](../crates/card-studio/style/cards.css), as [UI kit](UI_KIT.md#styles) says.

`ensure_starter_pack` gives a new installation its first pack. The pack can leave out its templates, and
gets a plain one for each card type, such as `trap_default`.

[`another_game.rs`](../crates/card-studio/tests/another_game.rs) plays Assassin this way: it deals,
proves a mission, buys a gadget with what that paid, plays two cards, and opens the Gamemaster's page.
The [sample game](../games/assassin/README.md) is a whole game with cards, to copy.

### The tables

A game runs `card_studio::server::tables()` after Flow's and Proof's ([how](FLOW.md#the-tables)). They
include columns on Flow's timers, for the card each came from.

Some names in there are GPS Tag's history, such as `game_curse_channels` and `team_challenge_locks`.
So is `curse` or `powerup` in `timed_effects.kind`, which means a card played against its team or for
it. Packs have some too: `reward_time_secs` is a reward in points, whatever a point is in the game.

## Keeping it that way

`card_game.rs` has a test that fails if this code names one of GPS Tag's types, roles or effects, or
The Box.

One piece of GPS Tag is still in here: the seal that sends a team back across a road
(`SealKind::GetBack`), for *Stranded*.
