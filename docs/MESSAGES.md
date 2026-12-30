# Messages

[`crates/messages`](../crates/messages) is the part that texts and calls players' phones. Messages wait
in a queue in the database, so a restart loses none, and go one at a time. It never asks what sends
them, so a game can use a modem, an SMS service or a webhook. It's built on [Flow](FLOW.md), and a game
that doesn't need it leaves it out: its players then see everything on screen only.

In GPS Tag the SIM in The Box sends them:
[`src/server/gps_tag/messages.rs`](../src/server/gps_tag/messages.rs).

## What it does

| Module | What's in it |
|---|---|
| `ui` | `QueuePanel`, for a text or call to any number and how the newest ones went, and `TeamForm`, which texts a whole team |
| `api` | The server functions those call |
| `model`, `events` | What those functions send, the message that the queue changed, and what it makes stale |
| `server` | `Messages`, which holds everything the server needs, and what the game's rules queue messages with |

What a team is waiting for goes first: a message about a timer, then a sign-up code, then other texts.
Calls hold the line for minutes, so they go last. One that fails is tried again after a wait. A call
nobody answers can be followed by a text.

A sign-up code is never copied into the queue. It's looked up as it's sent, so an old one can't go out
and the Gamemaster's list doesn't show it.

## What the game decides

What sends the messages is a `Carrier`.

| `Carrier` method | The question | GPS Tag's answer |
|---|---|---|
| `ready` | Can anything be sent now? | Yes, while a Box is connected |
| `text` | Send this text | The Box's SIM sends it |
| `code_text` | How does a sign-up code read? | "GPS Tag verification code: 123456" |
| `call` | Call this number and play this clip | The Box downloads the clip and calls |
| `clips`, `check_clip` | Which clips are there, and is this one of them? | The files in `audio_dir` |
| `delivered` | The message about this timer arrived. What happens? | The card's deadline starts |

`ready`, `text` and `code_text` have to be written. Without the rest, a game sends texts only. A call
then fails at once, and the text that would follow it goes instead.

**A timer that waits for its text needs `delivered`,** which has to start it. Without that, the text goes and
the timer waits for good. What `delivered` changes is saved together with the message being sent. If it
fails, the message still counts as sent, so it isn't sent twice, and the server's console says which timer
didn't start. What should only happen once that's saved goes in the `After` it returns.

## Making a game

```rust
struct OfficePhone;

#[async_trait]
impl Carrier for OfficePhone {
    fn ready(&self) -> bool { true }

    async fn text(&self, to: &str, text: &str) -> Result<(), String> { /* ask the SMS service */ }

    fn code_text(&self, code: &str) -> String { format!("Agent, your code is {code}") }
}

let worker = Worker::default(); // the game's `Rules` keep a copy, to queue messages of their own
let messages = Messages::new(flow.clone(), worker, OfficePhone);
messages.start();
```

Then, in the web server:

- Give Leptos the `Messages` as context, for this part's server functions.
- Add `messages::events::stale` to what `provide_live_events` is given.
- Put `QueuePanel` in a tab on the Gamemaster's home page, and `TeamForm` in the forms of a team's
  sheet. Both say what the messages come `from`.

And in the game's `Rules`:

- `send_code` calls `queue_code_tx`, `drop_code` calls `cancel_code_tx`, and `completed` calls
  `cancel_codes_tx`.
- For a text of the game's own to a team, call `queue_team_tx`. If a timer waits for it, pass that too
  and write `delivered`.
- After any of these, the `After` calls `Worker::changed`.

[`another_game.rs`](../crates/messages/tests/another_game.rs) texts targets in Assassin this way.

### The table

[`schema.sql`](../crates/messages/schema.sql) is the table Messages uses. A new game copies it into its
first migration, after Flow's. GPS Tag made it before Messages existed, so it keeps its own migrations,
and a test checks they still match.

## Keeping it that way

`another_game.rs` also fails if this part's code names a card, The Box, a role or anything else of GPS
Tag's.
