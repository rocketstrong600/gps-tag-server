# Card Lab (Standalone UI Sandbox)

Isolated development sandbox for iterating on mobile card interactions (`CardFan`, `CardSlot`, `CardInspection`, deck deals, mystery curse wagers, power-up shop, and timed card overlays) using local fixtures and the illustrated sample pack in `../../artwork/gps-tag-art`.

This crate is completely separate from `gps-tag-server`; reusable card rendering and motion components live in `crates/card-studio`.

## Run

From the repository root, rebuild the shared stylesheet if `style/card-motion.css` changed:

```bash
npm run build
```

Then start the standalone Card Lab server (default `http://0.0.0.0:3004`):

```bash
cd crates/card-lab
cargo leptos watch
```

Set `ARTWORK_DIR=/abs/path/to/artwork` if launching the compiled binary from another working directory.

## Touch tests

While Card Lab is running on port `3004`:

```bash
NODE_PATH=end2end/node_modules end2end/node_modules/.bin/playwright test -c crates/card-lab/tests/playwright.config.cjs
```
