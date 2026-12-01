#!/usr/bin/env bash
# Prints the path of a pinned Binaryen `wasm-opt` executable, downloading and
# verifying it on first use.
#
# Binaryen is a dev-only build tool (Apache-2.0, recorded in
# docs/third-party/tools.json) and is never distributed. It post-optimizes the
# browser editor's WebAssembly modules after `cargo build --profile web` and
# `wasm-bindgen`.
#
# Resolution order:
#   1. $WASM_OPT if explicitly set by the caller (must be executable; under
#      DOMOWIK_REQUIRE_WASM_OPT=1 it must also match the host's pinned SHA-256
#      digest, plus macOS libbinaryen.dylib when applicable).
#   2. Pinned Binaryen cached under frontend/.tools/binaryen/<version>/<platform>,
#      verified against the pinned binary (and macOS dylib) SHA-256 on every run.
#   3. Download and SHA-256-verify the pinned Binaryen release archive and
#      extracted binary (unless DOMOWIK_WASM_OPT_NO_DOWNLOAD=1).
#   4. Non-strict fallback to `wasm-opt` on PATH when offline or on an
#      unsupported host (DISABLED when DOMOWIK_REQUIRE_WASM_OPT=1, which fails
#      closed on any verification or download error).
set -euo pipefail

strict=${DOMOWIK_REQUIRE_WASM_OPT:-0}

verify_sha256() {
  expected=$1
  file=$2
  if [ ! -f "$file" ]; then
    return 1
  fi
  if command -v shasum >/dev/null 2>&1; then
    printf '%s  %s\n' "$expected" "$file" | shasum -a 256 -c - >/dev/null 2>&1
  elif command -v sha256sum >/dev/null 2>&1; then
    printf '%s  %s\n' "$expected" "$file" | sha256sum -c - >/dev/null 2>&1
  else
    echo "error: neither shasum nor sha256sum is on PATH" >&2
    return 1
  fi
}

fallback_path() {
  if [ "$strict" = "1" ]; then
    return 1
  fi
  found=$(command -v wasm-opt 2>/dev/null || true)
  if [ -n "$found" ] && [ -x "$found" ]; then
    echo "$found"
    return 0
  fi
  return 1
}

version=version_133
platform=""
archive_sha=""
bin_sha=""
lib_rel=""
lib_sha=""
case "$(uname -s)-$(uname -m)" in
  Linux-x86_64)
    platform=x86_64-linux
    archive_sha=2dc9c7813f5375db93d96ead4b78222fcc3e2677bbb832297af4797782a37489
    bin_sha=8f25e9fd5db0fc5f210003aaa432922feb2e52d309e430def2f929e34da9466b ;;
  Linux-aarch64|Linux-arm64)
    platform=aarch64-linux
    archive_sha=89c07ea56faf38d0fbecf36ca8ec0721756716185f265b568e133d427f299bf8
    bin_sha=e5a823487bb83ed522625cc5d9c383e94e0479bfdb1ba387a387505df27daa6a ;;
  Darwin-arm64)
    platform=arm64-macos
    archive_sha=ad66da82ac13f163e424b1643f16c6dfcccc98b5966296b43e52d3cab04f84a8
    bin_sha=81041e09f332df94db1c2009a64d8f3b85f0431a2c920ccd014d3ceebb343402
    lib_rel=lib/libbinaryen.dylib
    lib_sha=61055e190d84d5db6d1dec63456e0c24dad324ecfd4d2e23740dca217ed89e5a ;;
  Darwin-x86_64)
    platform=x86_64-macos
    archive_sha=13a9b90be775c6389ce3d1f879cb8627bea56708ba8c122983941d53a8199b95
    bin_sha=e26344b1d0d0986ac4a1090f58e478470eb2a52ba0625ae9a0f880511bb31d51
    lib_rel=lib/libbinaryen.dylib
    lib_sha=26388343133e968f58c18807552b83c43944d11cf512e3920798890adc554f38 ;;
esac

verify_installed() {
  root=$1
  [ -x "$root/bin/wasm-opt" ] || return 1
  verify_sha256 "$bin_sha" "$root/bin/wasm-opt" || return 1
  if [ -n "$lib_rel" ]; then
    verify_sha256 "$lib_sha" "$root/$lib_rel" || return 1
  fi
  return 0
}

if [ -n "${WASM_OPT:-}" ]; then
  candidate=""
  if [ -x "$WASM_OPT" ]; then
    candidate="$WASM_OPT"
  else
    resolved=$(command -v "$WASM_OPT" 2>/dev/null || true)
    if [ -n "$resolved" ] && [ -x "$resolved" ]; then
      candidate="$resolved"
    fi
  fi
  if [ -z "$candidate" ]; then
    echo "error: WASM_OPT=$WASM_OPT is not executable" >&2
    exit 1
  fi
  if [ "$strict" = "1" ]; then
    if [ -z "$bin_sha" ]; then
      echo "error: cannot verify WASM_OPT=$candidate under DOMOWIK_REQUIRE_WASM_OPT=1 on unsupported host $(uname -s)-$(uname -m)" >&2
      exit 1
    fi
    if ! verify_sha256 "$bin_sha" "$candidate"; then
      echo "error: WASM_OPT=$candidate failed pinned SHA-256 verification under DOMOWIK_REQUIRE_WASM_OPT=1" >&2
      exit 1
    fi
    if [ -n "$lib_rel" ]; then
      override_root=$(cd -P "$(dirname "$candidate")/.." && pwd -P)
      if ! verify_sha256 "$lib_sha" "$override_root/$lib_rel"; then
        echo "error: sibling $override_root/$lib_rel failed pinned SHA-256 verification under DOMOWIK_REQUIRE_WASM_OPT=1" >&2
        exit 1
      fi
    fi
  fi
  echo "$candidate"
  exit 0
fi

if [ -z "$platform" ]; then
  if fallback_path; then
    exit 0
  fi
  echo "error: no pinned Binaryen ($version) for $(uname -s)-$(uname -m); install wasm-opt or set WASM_OPT" >&2
  exit 1
fi

here=$(cd -P "$(dirname "$0")" && pwd -P)
dir="$here/../.tools/binaryen/$version/$platform"
install_dir="$dir/binaryen-$version"
exe="$install_dir/bin/wasm-opt"
if [ -e "$install_dir" ]; then
  if verify_installed "$install_dir"; then
    echo "$exe"
    exit 0
  fi
  if [ "$strict" = "1" ]; then
    echo "error: cached Binaryen at $install_dir failed SHA-256 verification" >&2
    exit 1
  fi
  echo "warning: cached Binaryen at $install_dir failed SHA-256 verification; re-downloading" >&2
  rm -rf "$install_dir"
fi

if [ "${DOMOWIK_WASM_OPT_NO_DOWNLOAD:-0}" = "1" ]; then
  if fallback_path; then
    exit 0
  fi
  echo "error: pinned Binaryen ($version) not cached and downloads disabled (DOMOWIK_WASM_OPT_NO_DOWNLOAD=1)" >&2
  exit 1
fi

if ! command -v curl >/dev/null 2>&1 || ! command -v tar >/dev/null 2>&1; then
  if fallback_path; then
    exit 0
  fi
  echo "error: curl and tar are required to download pinned Binaryen ($version)" >&2
  exit 1
fi

mkdir -p "$dir"
stage=$(mktemp -d "$dir/.download.XXXXXX")
cleanup() { rm -rf "$stage"; }
trap cleanup EXIT

archive="$stage/binaryen-$version-$platform.tar.gz"
url="https://github.com/WebAssembly/binaryen/releases/download/$version/binaryen-$version-$platform.tar.gz"
echo "downloading Binaryen $version ($platform)" >&2
if ! curl -sSfL "$url" -o "$archive"; then
  if fallback_path; then
    echo "warning: failed to download Binaryen $version; falling back to wasm-opt on PATH" >&2
    exit 0
  fi
  echo "error: failed to download pinned Binaryen ($url)" >&2
  exit 1
fi

verify_sha256 "$archive_sha" "$archive" || {
  echo "error: checksum mismatch for $url" >&2
  exit 1
}

tar -xzf "$archive" -C "$stage"
if [ "$(uname -s)" = Darwin ]; then
  xattr -cr "$stage/binaryen-$version" 2>/dev/null || true
fi
verify_installed "$stage/binaryen-$version" || {
  echo "error: extracted Binaryen binary failed SHA-256 verification" >&2
  exit 1
}
rm -rf "$install_dir"
mv "$stage/binaryen-$version" "$install_dir"
echo "$exe"
