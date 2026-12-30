# Card Lab (Standalone UI Sandbox)

Isolated development sandbox for iterating on mobile card interactions (`CardFan`, `CardSlot`, `CardInspection`, deck deals, mystery curse wagers, power-up shop, and timed card overlays) using local fixtures and the illustrated sample pack in `../../artwork/gps-tag-art`.

This crate runs independently of `gps-tag-server`. It supplies sample data, a simulated clock, test controls and local actions to the [shared card table](../card-studio/src/card_table.rs). The [table model](../card-studio/src/card_table/model.rs) and [motion components](../card-studio/src/card_motion.rs) live in Card Studio. See [Cards as the player interface](../../docs/CARD_MOTION.md) for the integration guide and test scenarios.

The lab has GPS Tag's [card types](../../docs/CARD_GAME.md#card-types) and one of its own, *Trap*. That type is only in [`src/card-game.toml`](src/card-game.toml), so it shows that a type needs no code.

## Run

From the repository root, rebuild the shared stylesheet if anything in `crates/card-studio/style` changed:

```bash
npm run build
```

Then start the standalone Card Lab server (default `http://0.0.0.0:3004`):

```bash
cd crates/card-lab
cargo leptos watch
```

Keep the lab's default `target/` directory separate from the main app's. Each build links Card Studio with its own Leptos features, and sharing the output directory can overwrite the other build's library.

Set `ARTWORK_DIR=/abs/path/to/artwork` if launching the compiled binary from another working directory.

## Touch tests

While Card Lab is running on port `3004`:

```bash
NODE_PATH=end2end/node_modules end2end/node_modules/.bin/playwright test -c crates/card-lab/tests/playwright.config.cjs
```
