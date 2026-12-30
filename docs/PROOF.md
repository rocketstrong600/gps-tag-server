# Proof

[`crates/proof`](../crates/proof) is the part that checks a team did what it was asked. A team sends a
photo, a clip, a voice recording, a typed answer or its location. The Decision Model, GPS or the
Gamemaster judges it, and whoever asked for it is told what was decided. It never asks what the proof
is *for*, so it works in a game with no cards. It's built on [Flow](FLOW.md).

In GPS Tag only the cards ask for proof, and their side of it is in
[`crates/card-studio/src/server/asker.rs`](../crates/card-studio/src/server/asker.rs).

The review queue's page isn't in it yet. It moves in step 6 of [the plan](MODULES.md), so until then
a new game writes its own on top of the functions here.

## What it does

| Module | What's in it |
|---|---|
| `spec` | `Spec`: what to send, and how it's judged |
| `capture` | The camera settings, size and length limits, and file types for each kind of evidence |
| `camera` | The browser's side: opening the camera, recording, taking a photo, finding the phone and uploading |
| `sheet` | `ProofSheet`, which a team sends its proof from: the viewfinder, or a short form. The same camera takes team photos |
| `decision` | The questions for the Decision Model, and what its answers add up to |
| `gps` | Whether a location is close enough, given how sure the phone was |
| `api` | The server functions pages call: open the camera, and the Gamemaster's ruling |
| `model`, `events` | What those functions send, and the message that the review queue changed |
| `server` | `Proof`, which holds everything the server needs |
| `server::submissions` | Taking evidence, appeals, and who may see a recording |
| `server::worker` | Judges what's waiting, and tries again if the Decision Model doesn't answer |
| `server::review` | The Gamemaster's queue |
| `server::settle` | The one place a decision is made final |

## What the game decides

Whatever wants proof is an `Asker`. It has a name, and what it wants has a number and a step that
only it understands. Together they're a `Subject`: for GPS Tag, `card`, the card in the team's hand,
and the checkpoint on it.

| `Asker` method | The question | The cards' answer |
|---|---|---|
| `open` | What do you want, and may this team send it now? | What the card's `verify` says, if the team has the card and its deadline hasn't passed |
| `asked` | What did you want of something sent then? | The same, with the time it was sent filled in |
| `waiting` | Something waits for a decision. What changes? | The team's table shows it being checked |
| `decided` | It was approved or turned down. What happens? | The card pays out, or its deadline may run out |
| `locate` | Where is the thing they had to be near? | The Box's latest fix |
| `shown_to` | Has the game shown this recording to another team? | Yes, once a card such as *Scrying* shares it |

`open`, `asked` and `decided` have to be written. The rest have a plain answer already.

`waiting` and `decided` run inside the change they're about. If `decided` returns an error, nothing it
did is saved, and the attempt goes to the Gamemaster with the error as the reason. What should only
happen once the change is saved goes in the `After` it returns.

## Making a game

```rust
struct Catches;

#[async_trait]
impl Asker for Catches {
    async fn open(&self, conn: &mut SqliteConnection, ask: &Ask, _to: To) -> Result<Spec> {
        // Is `ask.subject.id` this team's hunt, and still on?…
        Ok(Spec {
            task: "Take a photo of the team you're hunting".into(),
            checks: vec![/* "Is there a team in the photo?" */],
            ..Spec::default()
        })
    }

    async fn asked(&self, conn: &mut SqliteConnection, ask: &Ask, _sent_at: i64) -> Result<Spec> { /* the same */ }

    async fn decided(&self, tx: &mut Tx, ask: &Ask, decision: Decision) -> Result<Outcome> {
        // Score the catch, and pick the next target…
        Ok(Outcome { note: Some("Next, catch Green".into()), after: nothing() })
    }
}

let worker = Worker::default(); // the game's `Rules` keep a copy, to wake it after a pause
let config = Config { uploads_dir, decision_model, decision_api_base, decision_api_key };
let proof = Proof::new(flow.clone(), config, worker)
    .asked_by("catch", Catches);
proof.start().await?; // before `flow.start()`, so no clock waits for an upload a restart cut off
```

Then, in the web server:

- Merge `media::routes()`. The app's state needs `FromRef` to `Proof`.
- Give Leptos the `Proof` as context, for Proof's server functions.
- In the browser, reload the review queue on `ProofEvent::ReviewQueueChanged`.
- On the page, open `ProofSheet` with what to send. It hands back a typed answer or a location for the
  game to send, and says when a recording has landed.
- Wrap `submissions::record_answer` and `record_appeal` in server functions of the game's own, so the
  reply can carry what its page shows next. Call `Proof::announce` with what they return.

And in the game's `Rules`:

- `resumed` calls `proof::server::resumed` with the time the game was paused, so a pause takes
  nothing from the time to appeal, then wakes the worker.
- `deleted` calls `media::remove_game_uploads`.

[`another_game.rs`](../crates/proof/tests/another_game.rs) proves catches in Assassin this way.

### The tables

[`schema.sql`](../crates/proof/schema.sql) is every table Proof uses. A new game copies it into its
first migration, after Flow's. GPS Tag made these tables before Proof existed, so it keeps its own
migrations, and a test checks they still match.

When a game stops wanting something, it calls `submissions::withdraw`, which also takes it out of the
Gamemaster's queue. GPS Tag's cards do the same with a trigger when a card leaves a hand.

### Clocks that wait for proof

Proof doesn't stop a game's clocks. A clock that should wait, as a card's deadline does, reads the
tables: `submissions.status` for something being decided, `appeal_until` for one that can still be
appealed, and `capture_tokens.sending_at` for a clip that's on its way, for up to
`UPLOAD_GRACE_SECS`.

## Keeping it that way

`another_game.rs` also fails if Proof's code names a card, The Box, a role or anything else of GPS
Tag's.

## Still in GPS Tag

- The review queue's page (step 6).
- The link from a submission to a card (step 8).
