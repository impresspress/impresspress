#!/usr/bin/env bash
#
# Build the sandbox with the example site of plain pages, and print the
# directory to serve.
#
# Usage:
#   examples/pages-sandbox/build.sh                # build dist/
#   examples/pages-sandbox/build.sh --out DIR      # move the finished bundle to DIR
#   examples/pages-sandbox/build.sh --pkg-dir DIR  # assemble from DIR instead of compiling the wasm
#   examples/pages-sandbox/build.sh --check        # check the seed against its manifest, build nothing
#
# DIR of `--out` must not exist yet or be empty. DIR of `--pkg-dir` is a
# wasm-pack output of `impresspress-web` with `--features browser-devtools`:
# `crates/impresspress-web/pkg-dev/`, as `scripts/build-sandbox-runtime.sh
# pkg-dev` leaves it. Both are relative to where the script is run from.
#
# It runs the program the dev sandbox runs, and needs neither a compiler tree
# nor an export shell: nothing is compiled in a sandbox of pages, and what it
# downloads is the site's own files.
#
# `IMPRESSPRESS=/path/to/impresspress` names the CLI that assembles the bundle.
# The default is the one on `PATH`; `just build-debug` builds a current one,
# `target/debug/impresspress`.
#
# The last line of stdout is the absolute path of the finished bundle.

set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
REPO="$(cd "$HERE/../.." && pwd -P)"
SEED_TOOLS="$REPO/examples/dev-sandbox/seeds"
SEED="bakery"

log() { printf '==> %s\n' "$*" >&2; }
die() {
  printf 'build.sh: %s\n' "$*" >&2
  exit 1
}

CHECK_ONLY=0
OUT=""
PKG_DIR=""
while [ $# -gt 0 ]; do
  case "$1" in
    --check) CHECK_ONLY=1 ;;
    --out) OUT="${2:-}"; [ -n "$OUT" ] || die "--out needs a directory"; shift ;;
    --pkg-dir) PKG_DIR="${2:-}"; [ -n "$PKG_DIR" ] || die "--pkg-dir needs a directory"; shift ;;
    *) die "unknown argument '$1' (usage: build.sh [--check] [--out DIR] [--pkg-dir DIR])" ;;
  esac
  shift
done

log "checking seeds/$SEED against its manifest"
python3 -B "$SEED_TOOLS/check-seeds.py" --seeds-dir "$HERE/seeds"
[ "$CHECK_ONLY" = 0 ] || exit 0

# The caller's paths, resolved before the `cd` below and checked before
# anything is built.
absolute() { python3 -c 'import os, sys; print(os.path.realpath(sys.argv[1]))' "$1"; }
if [ -n "$OUT" ]; then
  OUT="$(absolute "$OUT")"
  if [ -e "$OUT" ] && { [ ! -d "$OUT" ] || [ -n "$(ls -A "$OUT")" ]; }; then
    die "--out '$OUT' is there already and is not an empty directory"
  fi
  case "$OUT/" in
    "$HERE"/*) die "--out must be outside $HERE" ;;
  esac
fi
IMPRESSPRESS_BIN="$(command -v "${IMPRESSPRESS:-impresspress}" || true)"
[ -n "$IMPRESSPRESS_BIN" ] || die "no impresspress on PATH; build one with 'just build-debug' in $REPO and run IMPRESSPRESS='$REPO/target/debug/impresspress' examples/pages-sandbox/build.sh"
IMPRESSPRESS_BIN="$(absolute "$IMPRESSPRESS_BIN")"

if [ -n "$PKG_DIR" ]; then
  PKG_DIR="$(absolute "$PKG_DIR")"
  [ -f "$PKG_DIR/impresspress_web_bg.wasm" ] || die "--pkg-dir '$PKG_DIR' has no impresspress_web_bg.wasm"
else
  PKG_DIR="$REPO/crates/impresspress-web/pkg-dev"
  log "compiling the runtime into $PKG_DIR"
  "$REPO/scripts/build-sandbox-runtime.sh" pkg-dev
fi

log "staging seeds/$SEED into seed/"
python3 -B "$SEED_TOOLS/stage-seed.py" --seeds-dir "$HERE/seeds" "$SEED" "$HERE"

log "assembling the bundle with $IMPRESSPRESS_BIN"
cd "$HERE"
DIST="$HERE/dist"
rm -rf "$DIST"
IMPRESSPRESS_WEB_PKG_DIR="$PKG_DIR" "$IMPRESSPRESS_BIN" build --target web --release >&2

# What makes this bundle a sandbox of pages. A CLI older than one of these
# settings would leave it out without a word.
declares() { grep -qF "$1" "$DIST/sw.js" || die "$DIST/sw.js does not declare \"$1\"; is $IMPRESSPRESS_BIN current?"; }
declares "const SANDBOX = 'workspace';"
declares "const SANDBOX_OFFER = 'pages';"
cmp "$HERE/seed/manifest.json" "$DIST/seed/manifest.json" || die "$DIST does not carry the seed"
grep -qF 'href="/llms.txt"' "$DIST/index.html" || die "$DIST/index.html does not say where the instructions are; check [app] boot_about, and is $IMPRESSPRESS_BIN current?"
cmp "$HERE/seed/llms.txt" "$DIST/llms.txt" || die "$DIST/llms.txt is not the seed's"
[ ! -e "$DIST/__impresspress_dev" ] || die "$DIST carries __impresspress_dev/, which is for a sandbox that compiles"

if [ -n "$OUT" ]; then
  mkdir -p "$(dirname "$OUT")"
  [ ! -d "$OUT" ] || rmdir "$OUT"
  mv "$DIST" "$OUT"
  DIST="$OUT"
fi
log "dist ready: $(du -sh "$DIST" | cut -f1)"
echo "$DIST"
