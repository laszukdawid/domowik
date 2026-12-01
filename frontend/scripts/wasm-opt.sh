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
#   1. $WASM_OPT if set (must be executable or resolvable on PATH).
#   2. Pinned Binaryen cached under frontend/.tools/binaryen/<version>/<platform>.
#   3. Download and SHA-256-verify the pinned Binaryen release archive (unless
#      DOMOWIK_WASM_OPT_NO_DOWNLOAD=1).
#   4. Fallback to `wasm-opt` on PATH when offline or on an unsupported host.
set -euo pipefail

if [ -n "${WASM_OPT:-}" ]; then
  if [ -x "$WASM_OPT" ]; then
    echo "$WASM_OPT"
    exit 0
  fi
  resolved=$(command -v "$WASM_OPT" 2>/dev/null || true)
  if [ -n "$resolved" ] && [ -x "$resolved" ]; then
    echo "$resolved"
    exit 0
  fi
  echo "error: WASM_OPT=$WASM_OPT is not executable" >&2
  exit 1
fi

verify_sha256() {
  expected=$1
  file=$2
  if command -v shasum >/dev/null 2>&1; then
    printf '%s  %s\n' "$expected" "$file" | shasum -a 256 -c - >/dev/null
  elif command -v sha256sum >/dev/null 2>&1; then
    printf '%s  %s\n' "$expected" "$file" | sha256sum -c - >/dev/null
  else
    echo "error: neither shasum nor sha256sum is on PATH" >&2
    return 1
  fi
}

fallback_path() {
  found=$(command -v wasm-opt 2>/dev/null || true)
  if [ -n "$found" ] && [ -x "$found" ]; then
    echo "$found"
    return 0
  fi
  return 1
}

version=version_133
platform=""
sha=""
case "$(uname -s)-$(uname -m)" in
  Linux-x86_64)
    platform=x86_64-linux
    sha=2dc9c7813f5375db93d96ead4b78222fcc3e2677bbb832297af4797782a37489 ;;
  Linux-aarch64|Linux-arm64)
    platform=aarch64-linux
    sha=89c07ea56faf38d0fbecf36ca8ec0721756716185f265b568e133d427f299bf8 ;;
  Darwin-arm64)
    platform=arm64-macos
    sha=ad66da82ac13f163e424b1643f16c6dfcccc98b5966296b43e52d3cab04f84a8 ;;
  Darwin-x86_64)
    platform=x86_64-macos
    sha=13a9b90be775c6389ce3d1f879cb8627bea56708ba8c122983941d53a8199b95 ;;
esac

if [ -z "$platform" ]; then
  if fallback_path; then
    exit 0
  fi
  echo "error: no pinned Binaryen ($version) for $(uname -s)-$(uname -m); install wasm-opt or set WASM_OPT" >&2
  exit 1
fi

here=$(cd -P "$(dirname "$0")" && pwd -P)
dir="$here/../.tools/binaryen/$version/$platform"
exe="$dir/binaryen-$version/bin/wasm-opt"
if [ -x "$exe" ]; then
  echo "$exe"
  exit 0
fi

if [ "${DOMOWIK_WASM_OPT_NO_DOWNLOAD:-0}" = "1" ]; then
  if fallback_path; then
    exit 0
  fi
  echo "error: wasm-opt not cached and downloads disabled (DOMOWIK_WASM_OPT_NO_DOWNLOAD=1)" >&2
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
  echo "error: failed to download $url and no wasm-opt found on PATH" >&2
  exit 1
fi

verify_sha256 "$sha" "$archive" || {
  echo "error: checksum mismatch for $url" >&2
  exit 1
}

tar -xzf "$archive" -C "$stage"
if [ "$(uname -s)" = Darwin ]; then
  xattr -cr "$stage/binaryen-$version" 2>/dev/null || true
fi
rm -rf "$dir/binaryen-$version"
mv "$stage/binaryen-$version" "$dir/binaryen-$version"
if [ ! -x "$exe" ]; then
  echo "error: extracted archive did not contain $exe" >&2
  exit 1
fi
echo "$exe"
