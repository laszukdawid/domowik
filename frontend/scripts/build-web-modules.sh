#!/usr/bin/env bash
# Builds the two WebAssembly modules the browser editor loads (issue 0088,
# ADR 0012) and copies them into each directory given as an argument:
#
# - domowik_bridge.wasm: the Rust core, the same bridge crate the native
#   builds link, for wasm32-wasip1.
#
# Both use the `web` profile (frontend/Cargo.toml): release, stripped, and
# post-optimized with Binaryen `wasm-opt` (scripts/wasm-opt.sh; default `-Oz`,
# configurable via DOMOWIK_WASM_OPT_FLAGS, skippable via DOMOWIK_SKIP_WASM_OPT=1,
# mandatory when DOMOWIK_REQUIRE_WASM_OPT=1).
# - domowik_renderer.js + domowik_renderer_bg.wasm: the shared 3D renderer on
#   WebGPU, for wasm32-unknown-unknown, with wasm-bindgen glue.
#
# It also places the browser editor's text font (ADR 0012 §6). Flutter's web
# engine loads Roboto from `fontFallbackBaseUrl` + the path below
# (web/flutter_bootstrap.js sets the base to the page-relative fallback-fonts/),
# so the bundled WOFF2-compressed Roboto 2.138 is copied to that path with its
# licence beside it. skwasm (--wasm) requests the same path under assets/,
# so it is copied there too; each renderer fetches only its own copy.
# test/editor_fonts_test.dart checks the WOFF2 header, glyph coverage, and path
# against the installed engine. Roboto is not a pubspec font, so native bundles,
# whose Linux theme names Roboto, keep the system font.
set -euo pipefail
here=$(cd -P "$(dirname "$0")" && pwd -P)
app=$(cd -P "$here/.." && pwd -P)
cd "$app"
roboto_dir=fallback-fonts/roboto/v32
roboto_file=KFOmCnqEu92Fr1Me4GZLCzYlKw.woff2

if [ "${DOMOWIK_REQUIRE_WASM_OPT:-0}" = "1" ] && [ "${DOMOWIK_SKIP_WASM_OPT:-0}" = "1" ]; then
  echo "error: DOMOWIK_REQUIRE_WASM_OPT=1 and DOMOWIK_SKIP_WASM_OPT=1 cannot both be set" >&2
  exit 1
fi

cargo build --profile web --locked -p domowik-frontend-bridge --target wasm32-wasip1
cargo build --profile web --locked -p domowik-web-renderer --target wasm32-unknown-unknown
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
cp target/wasm32-wasip1/web/domowik_bridge.wasm "$out/domowik_bridge.wasm"
"$here/wasm-bindgen.sh" --target web --no-typescript --out-name domowik_renderer \
  --out-dir "$out" target/wasm32-unknown-unknown/web/domowik_renderer.wasm

if [ "${DOMOWIK_SKIP_WASM_OPT:-0}" != "1" ]; then
  wasm_opt=""
  if wasm_opt=$("$here/wasm-opt.sh"); then
    read -r -a opt_flags <<<"${DOMOWIK_WASM_OPT_FLAGS:--Oz}"
    wasm_features=(
      --enable-bulk-memory
      --enable-nontrapping-float-to-int
      --enable-sign-ext
      --enable-mutable-globals
      --enable-reference-types
      --enable-multivalue
    )
    for mod in domowik_bridge.wasm domowik_renderer_bg.wasm; do
      "$wasm_opt" "${opt_flags[@]}" "${wasm_features[@]}" \
        "$out/$mod" -o "$out/$mod.opt"
      mv "$out/$mod.opt" "$out/$mod"
    done
  elif [ "${DOMOWIK_REQUIRE_WASM_OPT:-0}" = "1" ]; then
    echo "error: wasm-opt is required (DOMOWIK_REQUIRE_WASM_OPT=1) but unavailable" >&2
    exit 1
  else
    echo "warning: wasm-opt unavailable; skipping WebAssembly optimization" >&2
  fi
fi

for dest in "$@"; do
  mkdir -p "$dest"
  cp "$out/domowik_bridge.wasm" "$dest/"
  cp "$out/domowik_renderer.js" "$out/domowik_renderer_bg.wasm" "$dest/"
  for dir in "$roboto_dir" "assets/$roboto_dir"; do
    mkdir -p "$dest/$dir"
    cp assets/fonts/Roboto-Regular.woff2 "$dest/$dir/$roboto_file"
    cp assets/fonts/Roboto-LICENSE.txt "$dest/$dir/LICENSE.txt"
  done
done
