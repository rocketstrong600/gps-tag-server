#!/usr/bin/env bash
# Vendors the map libraries into public/vendor/<package>-<version>/, from the
# npm tarballs, each checked against the registry's integrity hash. Every
# directory is named for its version, so a URL never changes content and the
# server can let browsers keep it for good. To upgrade, change a version and
# its hash here, run this from the repository root, and point
# src/ui/map/ffi.rs at the new directories.
#
# Terra Draw's MapLibre adapter imports the bare specifier "terra-draw". With
# no bundler or import map, that import is rewritten to the vendored file, so
# the adapter's directory is named for both versions: a new Terra Draw alone
# changes what the adapter imports, and so its URL.
set -euo pipefail

MAPLIBRE=6.23.0
MAPLIBRE_SHA512=/kOeMwJjW2AcxMjN6N2ygvE2XtsesllucSF+SdWKwX6s4eqVKYWCvin4auSTckbzcUuJ4EqJjv/194duoxFtLw==
TERRA_DRAW=1.41.0
TERRA_DRAW_SHA512=HdL+yqMPMumcyNmaRAOwsjzrF+LTC4mxZ36YV4/5iEXXKVpp3aiQfAJpHbvSvQXDnZvG8a9EDkV4lUfAk2txSQ==
ADAPTER=1.5.0
ADAPTER_SHA512=wUv7WDIKln+cWkJOJZ68cOLwFhcBXlSN3GF56Dx8GLnmTTnQEZbIyzWRHjsxhn+TOXvxBOlCDl5JmCghIW3L4g==

out=public/vendor
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# fetch <package> <version> <sha512 base64> <dist file>...
fetch() {
    local name=$1 version=$2 sha=$3
    shift 3
    local tarball="$work/$name.tgz"
    curl -fsSL "https://registry.npmjs.org/$name/-/$name-$version.tgz" -o "$tarball"
    local want got
    want=$(printf '%s' "$sha" | base64 -d | od -An -tx1 -v | tr -d ' \n')
    got=$(sha512sum "$tarball" | cut -d' ' -f1)
    if [[ "$want" != "$got" ]]; then
        echo "$name $version: the tarball doesn't match its integrity hash" >&2
        exit 1
    fi
    mkdir -p "$work/$name"
    tar -xzf "$tarball" -C "$work/$name"
    local dir="$out/$name-$version"
    rm -rf "$dir"
    mkdir -p "$dir"
    for file in "$@"; do
        cp "$work/$name/package/dist/$file" "$dir/$file"
    done
    cp "$work/$name/package/LICENSE"* "$dir/" 2>/dev/null || true
}

fetch maplibre-gl "$MAPLIBRE" "$MAPLIBRE_SHA512" \
    maplibre-gl.mjs maplibre-gl-worker.mjs maplibre-gl.css
fetch terra-draw "$TERRA_DRAW" "$TERRA_DRAW_SHA512" terra-draw.modern.js
fetch terra-draw-maplibre-gl-adapter "$ADAPTER" "$ADAPTER_SHA512" terra-draw-maplibre-gl-adapter.modern.js

adapter_dir="$out/terra-draw-maplibre-gl-adapter-$ADAPTER-terra-draw-$TERRA_DRAW"
rm -rf "$adapter_dir"
mv "$out/terra-draw-maplibre-gl-adapter-$ADAPTER" "$adapter_dir"
adapter="$adapter_dir/terra-draw-maplibre-gl-adapter.modern.js"
sed -i "s#from\"terra-draw\"#from\"../terra-draw-$TERRA_DRAW/terra-draw.modern.js\"#g" "$adapter"
if grep -q 'from"terra-draw"' "$adapter" || ! grep -q "terra-draw-$TERRA_DRAW/terra-draw.modern.js" "$adapter"; then
    echo "Couldn't point the adapter at the vendored Terra Draw" >&2
    exit 1
fi

# The packages' source maps aren't vendored, so drop the comments that point at them.
find "$out" -type f \( -name '*.mjs' -o -name '*.js' -o -name '*.css' \) \
    -exec sed -i -E 's@(//|/\*)# sourceMappingURL=[^ ]*( \*/)?$@@' {} \;

# The server sends these precompressed when the browser accepts gzip.
find "$out" -type f \( -name '*.mjs' -o -name '*.js' -o -name '*.css' \) -exec gzip -9 -k -f -n {} \;
echo "Vendored into $out"
