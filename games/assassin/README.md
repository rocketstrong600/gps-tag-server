# Assassin

A small wide game made of the parts in [`crates/`](../../crates), to copy when you start a new one.

Each team is secretly after another. They take a photo of them, the Gamemaster checks it, and it's a
point. Then they're given another team at random: not the one they just caught, unless it's the only
other one, and one that nobody is after, if there is one. Caught teams keep playing, and the most
catches wins. Missions pay cash, and cash buys gadgets.

It uses [Flow](../../docs/FLOW.md), [Proof](../../docs/PROOF.md), [Cards](../../docs/CARDS.md) and the
[UI kit](../../docs/UI_KIT.md). It leaves out Map and Messages, and nothing in it comes from GPS Tag.

## Running it

In the repo's `nix develop` shell:

```bash
cd games/assassin
ADMIN_PASSWORD=pick-one cargo leptos watch
```

Players go to http://127.0.0.1:3006 and the Gamemaster to `/admin`. The Gamemaster makes a game and sets
it active, players sign up and make teams, and then the Gamemaster starts it.

| Setting | What it is |
|---|---|
| `ADMIN_PASSWORD` | What the Gamemaster signs in with |
| `DATA_DIR` | Where the database, packs and photos are kept. `data` in this folder without it |
| `SECURE_COOKIES` | Set it to anything when the site is on HTTPS. Phones only open the camera there |

It can't send texts, so a player's number isn't checked.

## What's in it

| File | What it says |
|---|---|
| [`card-game.toml`](card-game.toml) | The card types, *Mission* and *Gadget*, and what gadgets can do |
| [`pack/`](pack/cards.toml) | The cards a new installation starts with |
| [`migrations/`](migrations/0001_hunts.sql) | Who each team is after |
| [`src/server.rs`](src/server.rs) | The rules, and the web server |
| [`src/api.rs`](src/api.rs) | What its own pages ask the server |
| [`src/app.rs`](src/app.rs) | What it adds to the parts' pages |

A new game replaces those and keeps `Cargo.toml`, `src/lib.rs`, `src/main.rs` and `style/input.css`
almost as they are. Without cards, leave out `card-game.toml`, `pack/` and whatever names `card_studio`.

## Testing

```bash
cargo test --features ssr      # the rules
cargo leptos build             # the site the next one uses
NODE_PATH=../../end2end/node_modules ../../end2end/node_modules/.bin/playwright test -c tests/playwright.config.cjs
```
