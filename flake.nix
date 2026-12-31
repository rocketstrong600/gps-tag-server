{
  description = "GPS Tag: the server and its development shell";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    utils.url = "github:numtide/flake-utils";
  };

  outputs = { self, nixpkgs, utils }:
    utils.lib.eachDefaultSystem (system:
      let
        pkgs = import nixpkgs { inherit system; };
        inherit (pkgs) lib;

        # What a server needs to run the game: the program, its pages and nothing
        # they were built from. Its settings, database, packs and uploads are the
        # server's own, in the folder it's started in.
        gps-tag-server = pkgs.rustPlatform.buildRustPackage {
          pname = "gps-tag-server";
          version = "0.1.0";
          src = lib.fileset.toSource {
            root = ./.;
            # The guide to packs and the packs themselves are built into Card Studio.
            fileset = lib.fileset.unions [
              ./Cargo.toml ./Cargo.lock ./card-game.toml ./src ./crates ./migrations ./style ./public ./packs ./docs/CARD_PACKS.md
            ];
          };
          cargoLock.lockFile = ./Cargo.lock;
          nativeBuildInputs = with pkgs; [ cargo-leptos wasm-bindgen-cli binaryen lld tailwindcss_4 makeWrapper ];

          # Hashed names stop a phone from pairing a new page with an old cached client.
          buildPhase = ''
            runHook preBuild
            export HOME=$TMPDIR
            # Build in the SQLite that comes with SQLx, not the system's.
            export LIBSQLITE3_SYS_USE_PKG_CONFIG=0
            LEPTOS_HASH_FILES=true cargo leptos build --release --precompress
            runHook postBuild
          '';
          # The tests need more than the program does, so they're run in the shell.
          doCheck = false;

          # Leptos looks for hash.txt beside the program.
          installPhase = ''
            runHook preInstall
            app=$out/libexec/gps-tag-server
            mkdir -p $app $out/share
            cp target/release/gps-tag-server target/release/hash.txt $app/
            cp -r target/site $out/share/gps-tag-server
            makeWrapper $app/gps-tag-server $out/bin/gps-tag-server \
              --set LEPTOS_OUTPUT_NAME gps-tag-server \
              --set LEPTOS_SITE_ROOT $out/share/gps-tag-server \
              --set LEPTOS_SITE_PKG_DIR pkg \
              --set LEPTOS_HASH_FILES true \
              --set-default LEPTOS_ENV PROD \
              --set-default LEPTOS_SITE_ADDR 127.0.0.1:3000
            runHook postInstall
          '';
          meta.mainProgram = "gps-tag-server";
        };
      in {
        packages.default = gps-tag-server;

        devShells.default = with pkgs; mkShell {
          buildInputs = [ cargo rustc rustfmt pre-commit rustPackages.clippy rust-analyzer nodejs dart-sass cargo-leptos sqlx-cli pkg-config openssl lld wasm-bindgen-cli binaryen tailwindcss_4 ];
          RUST_SRC_PATH = rustPlatform.rustLibSrc;
          # Nix-built browsers for Playwright. Keep end2end/package.json's
          # @playwright/test at playwright-driver.version, or it looks for a
          # different browser revision.
          PLAYWRIGHT_BROWSERS_PATH = playwright-driver.browsers;
          PLAYWRIGHT_SKIP_VALIDATE_HOST_REQUIREMENTS = "true";
        };
      }
    );
}
