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
          buildInputs = [ cargo rustc rustfmt pre-commit rustPackages.clippy rust-analyzer nodejs dart-sass cargo-leptos sqlx-cli pkg-config openssl lld wasm-bindgen-cli ];
          RUST_SRC_PATH = rustPlatform.rustLibSrc;
        };
      }
    );
}
