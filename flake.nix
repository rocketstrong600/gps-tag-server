{
  description = "Standard Rust development environment with crane";
  
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    utils.url = "github:numtide/flake-utils";
    crane = {
      url = "github:ipetkov/crane";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { self, nixpkgs, utils, crane }:
    utils.lib.eachDefaultSystem (system:
      let
        pkgs = import nixpkgs { inherit system; };
        craneLib = crane.mkLib pkgs;
        
        # Only build dependencies if Cargo.lock or Cargo.toml change
        cargoArtifacts = craneLib.buildDepsOnly {
          src = craneLib.cleanCargoSource (craneLib.path ./.);
        };

        # Build the actual package
        my-crate = craneLib.buildPackage {
          src = craneLib.cleanCargoSource (craneLib.path ./.);
          inherit cargoArtifacts;
        };
      in {
        packages.default = my-crate;
        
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
