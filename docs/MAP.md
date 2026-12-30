# Map

[`crates/map`](../crates/map) is the part for a game played outdoors: a live street map, the sectors the
Gamemaster draws on it, the nearest place of a kind, and the phone's compass. It never asks what a game
puts on the map or what a sector is for. It's built on [Flow](FLOW.md), and a game that doesn't need it
leaves it out.

GPS Tag puts The Box, *Projection* and *Decoy*, and each team's card intel on it:
[`src/server/gps_tag/marks.rs`](../src/server/gps_tag/marks.rs).

## What it does

| Module | What's in it |
|---|---|
| `ui` | `PlayerMap` and `GmLiveMap`, the live maps; `SectorEditor`, to draw sectors; `SectorMap`, to show some; `LocationPicker`, to choose a spot |
| `ui::compass` | Which way the phone points, and asking to know |
| `api` | The server functions those call |
| `model`, `events` | What those functions send, the message that the sectors changed, and what it makes stale |
| `server` | `Map`, which holds everything the server needs |
| `server::sectors` | Reads a game's sectors, and says which one is on top at a point |
| `server::places` | The nearest place of a kind, such as a restaurant, from Google Maps or OpenStreetMap |
| `server::magnetic` | How far a compass is from true north |

A sector has a name and an outline. Where sectors overlap, the one on top counts.

A place's name from OpenStreetMap can be kept. One from Google Maps can't: keep its ID, ask
`places::google::place` for the name each time it's shown, and credit Google Maps beside it.

## What the game decides

| `MapRules` method | The question | GPS Tag's answer |
|---|---|---|
| `marks` | What may this viewer see on the map now? | A Hunter team sees its own intel. The Hunted see The Box too, and the Gamemaster sees everything |
| `near` | Where is the game being played? | Where The Box is |
| `places_to_save` | Which kinds of place may the game ask for? | Those in the active game's *Take-Out* cards |

Each has an answer already: a map with only sectors on it, which opens over the last game's.

**`marks` is where secrets are kept.** Whatever it returns goes to that viewer's phone, so leave out
what they mustn't know rather than hiding it on the page. Each mark is an `Indicator`: a point, a path or
an area, with its label, colour and size. `Indicator::new` makes a plain one.

## Making a game

```rust
struct Assassin;

#[async_trait]
impl MapRules for Assassin {
    async fn marks(&self, conn: &mut SqliteConnection, game: i64, viewer: Viewer, now: i64) -> Result<Marks> {
        let Viewer::Player { team_id: Some(team) } = viewer else { return Ok(Marks::default()) };
        let (name, at) = /* where this team's target was last seen */;
        let shape = IndicatorShape::Point { at, accuracy_m: at.accuracy_m };
        Ok(Marks { indicators: vec![Indicator::new("target", name, "#ef4444", shape)], live: true, missing: None })
    }
}

let map = Map::new(flow.clone(), Assassin);
```

Then, in the web server:

- Give Leptos the `Map` as context, for this part's server functions.
- Add `map::events::stale` to what `provide_live_events` is given.
- To look up places, fill in a `places::Services` from the game's settings and call
  `places::keep_saved` once. The free OpenStreetMap services are often busy, so this saves the places
  around the game ahead of time.

And on the pages:

- Put `PlayerMap` in the player's top bar, `GmLiveMap` in a tab of the Gamemaster's page and
  `SectorEditor` on the Setup tab. `SectorWords` says what sectors are for.
- `watch` lists what else the game reads its marks from, so an open map asks again when they change. It
  shows the old marks until the answer comes. For one that only a role may see, set `role_only` on the
  `Indicator` and give `PlayerMap` the feed that says who has which `role`. Then it goes at once when roles
  change.
- Import [`map.css`](../crates/map/style/map.css), as [`UI_KIT.md`](UI_KIT.md#styles) shows.
- Serve `public/vendor`, which holds the map libraries. `scripts/vendor-map.sh` fetches them. They load
  only when a map opens.

[`another_game.rs`](../crates/map/tests/another_game.rs) shows targets on the map in Assassin this way.

### The tables

[`schema.sql`](../crates/map/schema.sql) is the tables Map uses. A new game copies it into its first
migration, after Flow's. GPS Tag made them before Map existed, so it keeps its own migrations, and a test
checks they still match.

## Keeping it that way

`another_game.rs` also fails if this part's code names a card, The Box, a role or anything else of GPS
Tag's.
