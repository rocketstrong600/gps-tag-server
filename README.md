
# Leptos and Axum GPS based wide game system

This is wide game system powered by the [Leptos](https://github.com/leptos-rs/leptos) web framework and the [cargo-leptos](https://github.com/akesson/cargo-leptos) tool using [Axum](https://github.com/tokio-rs/axum).


## Running Debug version

```bash
npm run watch
cargo leptos watch
```

## Installing Additional Tools

1. `rustup toolchain install nightly --allow-downgrade` - make sure you have Rust nightly
2. `rustup target add wasm32-unknown-unknown` - add the ability to compile Rust to WebAssembly
3. `cargo install cargo-generate` - install `cargo-generate` binary (should be installed automatically in future)
5. Run `npm install` in end2end subdirectory before test

## Compiling for Release
```bash
cargo leptos build --release --precompress
```

Will generate your server binary in target/release and your site package in target/site. `--precompress` writes `.br` and `.gz` copies of the site files, which the server sends to browsers that accept them; it cuts the WASM from about 6 MB to 1.5 MB. The release build runs `wasm-opt`, which the Nix dev shell provides through `binaryen`.

## Testing Your Project
```bash
npm run build
cargo leptos end-to-end
```

```bash
npm run build
cargo leptos end-to-end --release
```

Cargo-leptos uses Playwright as the end-to-end test tool.
Tests are located in end2end/tests directory. Run `npm install` in `end2end` once. The Nix dev shell sets `PLAYWRIGHT_BROWSERS_PATH` to the Chromium, Firefox and WebKit builds from nixpkgs, so `playwright install` isn't needed. Keep `@playwright/test` in `end2end/package.json` at the same version as nixpkgs' `playwright-driver`, because each Playwright release expects specific browser builds.

## Executing a Server on a Remote Machine Without the Toolchain
After running a `cargo leptos build --release --precompress` the minimum files needed are:

1. The server binary located in `target/server/release`
2. The `site` directory and all files within located in `target/site`

Copy these files to your remote server. The directory structure should be:
```text
gps-tag-server
site/
```
Set the following environment variables (updating for your project as needed):
```sh
export LEPTOS_OUTPUT_NAME="gps-tag-server"
export LEPTOS_SITE_ROOT="site"
export LEPTOS_SITE_PKG_DIR="pkg"
export LEPTOS_SITE_ADDR="127.0.0.1:3000"
export LEPTOS_RELOAD_PORT="3001"
```
Finally, run the server binary.

## Licensing

This project is released under the MIT License.
