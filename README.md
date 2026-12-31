
# Leptos and Axum GPS based wide game system

This is wide game system powered by the [Leptos](https://github.com/leptos-rs/leptos) web framework and the [cargo-leptos](https://github.com/akesson/cargo-leptos) tool using [Axum](https://github.com/tokio-rs/axum).


## Tools

`flake.nix` has every tool the project needs, at versions that work together: Rust, cargo-leptos, wasm-bindgen, Tailwind, SQLx, Node and Playwright's browsers. Run `nix develop` to open a shell with them, or let direnv do it (`.envrc`).

The end-to-end tests also need `npm install` run once in `end2end`.

## Running the debug version

```bash
cargo leptos watch
```

cargo-leptos compiles the Tailwind styles itself. The standalone Card Studio and card lab use `style/output.css` instead, so run `npm run build` after changing any stylesheet. `style/input.css` lists them: each crate in `crates/` has its own in its `style/` folder.

## Compiling for Release
```bash
LEPTOS_HASH_FILES=true cargo leptos build --release --precompress
```

Will generate your server binary in target/release and your site package in target/site. `--precompress` writes `.br` and `.gz` copies of the site files, which the server sends to browsers that accept them; it cuts the WASM from about 6 MB to 1.5 MB. The release build runs `wasm-opt`, which the Nix dev shell provides through `binaryen`.

`LEPTOS_HASH_FILES=true` puts a content hash in the JS, WASM and CSS file names and lists them in `hash.txt` beside the server binary. Browsers then keep those files for good, and a new build can't be paired with an old cached client, which makes hydration panic. Without hashing, as under `cargo leptos watch`, the server tells browsers to check the files on every load, which costs a 304 when nothing changed.

## Testing

```bash
cargo test --features ssr                             # the server
(cd crates/flow && cargo test --features ssr)         # games, teams, sign-in, timers and score
(cd crates/proof && cargo test --features ssr)        # photos, videos and who judges them
(cd crates/map && cargo test --features ssr)          # the map, sectors and places
(cd crates/messages && cargo test --features ssr)     # texts and calls
(cd crates/card-studio && cargo test --features ssr)  # card rules and packs
(cd crates/box-logic && cargo test)                   # the Box's game logic
(cd games/assassin && cargo test --features ssr)      # the sample game's rules
cargo leptos build                                    # the site the next two use
python3 end2end/live_game.py && python3 end2end/media_upload.py
(cd end2end && npx playwright test)                   # players and the Gamemaster in real browsers
(cd games/assassin && cargo leptos build)             # the sample game's site, for its own browser test
NODE_PATH=end2end/node_modules end2end/node_modules/.bin/playwright test -c games/assassin/tests/playwright.config.cjs
```

The Python scripts and the Playwright tests each start a server of their own with an empty database, so they don't touch a running game. `end2end/live_box.py` does the same with a real Box client; it needs the sibling `gps-tag-box` checkout, and says at the top how to build it. The Nix dev shell sets `PLAYWRIGHT_BROWSERS_PATH` to the Chromium, Firefox and WebKit builds from nixpkgs, so `playwright install` isn't needed. Keep `@playwright/test` in `end2end/package.json` at the same version as nixpkgs' `playwright-driver`, because each Playwright release expects specific browser builds.

## Executing a Server on a Remote Machine Without the Toolchain
After running `LEPTOS_HASH_FILES=true cargo leptos build --release --precompress` the minimum files needed are:

1. The server binary and `hash.txt`, both in `target/release`
2. The `site` directory and all files within located in `target/site`

Copy these files to your remote server. The directory structure should be:
```text
gps-tag-server
hash.txt
site/
```
Set the following environment variables (updating for your project as needed):
```sh
export LEPTOS_OUTPUT_NAME="gps-tag-server"
export LEPTOS_SITE_ROOT="site"
export LEPTOS_SITE_PKG_DIR="pkg"
export LEPTOS_SITE_ADDR="127.0.0.1:3000"
export LEPTOS_RELOAD_PORT="3001"
export LEPTOS_HASH_FILES="true"
```
Finally, run the server binary.

## Licensing

This project is released under the MIT License.
