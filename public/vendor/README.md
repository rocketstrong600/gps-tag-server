# Vendored map libraries

Fetched from npm by [`scripts/vendor-map.sh`](../../scripts/vendor-map.sh), which checks each tarball against the registry's integrity hash. Only the dist files the app loads are kept, with a `.gz` copy of each for the server to send precompressed. Each directory is named for its version, so the server lets browsers cache it for good. The adapter's is named for Terra Draw's version too, since its rewritten import names that copy.

| Directory | Package | Licence |
|---|---|---|
| `maplibre-gl-6.23.0` | [maplibre-gl](https://github.com/maplibre/maplibre-gl-js) | BSD-3-Clause (`LICENSE.txt`) |
| `terra-draw-1.41.0` | [terra-draw](https://github.com/JamesLMilner/terra-draw) | MIT, © James Milner |
| `terra-draw-maplibre-gl-adapter-1.5.0-terra-draw-1.41.0` | [terra-draw-maplibre-gl-adapter](https://github.com/JamesLMilner/terra-draw) | MIT, © James Milner |

The adapter's `import … from "terra-draw"` is rewritten to the vendored Terra Draw, since the app has no bundler or import map. The page imports these only when a map first opens (`src/ui/map/ffi.rs`).
