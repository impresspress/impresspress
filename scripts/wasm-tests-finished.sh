#!/usr/bin/env bash
#
# wasm-tests-finished.sh — run a command that runs wasm tests, and fail unless
# its tests ran to the end.
#
# Usage:
#   scripts/wasm-tests-finished.sh COMMAND [ARGS...]
#
#   scripts/wasm-tests-finished.sh cargo test --locked \
#     -p impresspress-cloudflare --target wasm32-unknown-unknown --lib
#   scripts/wasm-tests-finished.sh scripts/wasm-pack-locked.sh \
#     crates/impresspress-browser test --node
#
# Why this exists: `cargo test` and `wasm-pack test` both run a crate's wasm
# tests with `wasm-bindgen-test-runner`, which passes Node's exit status on.
# When a test waits for something that never comes, Node has nothing left to do
# and ends with status 0. The command then succeeds, although that test and
# every test after it have no result, and even when one before it failed.
# Checked with wasm-bindgen 0.2.129 on Node 22.
#
# The runner writes `running N tests` when it starts a test binary and
# `test result: ok. N passed; …` when the last test has passed. So once the
# command has succeeded, its output must have the second line for every first
# one, and at least one test that passed: a binary whose tests are all compiled
# out or filtered away succeeds too.
set -euo pipefail

if [ "$#" -eq 0 ]; then
  echo "usage: $0 COMMAND [ARGS...]" >&2
  exit 2
fi

log="$(mktemp)"
trap 'rm -f "$log"' EXIT
"$@" 2>&1 | tee "$log"

started="$(grep -cE '^running [0-9]+ tests?$' "$log" || true)"
finished="$(grep -cE '^test result: ok\. ' "$log" || true)"
if [ "$started" -ne "$finished" ]; then
  echo "wasm-tests-finished.sh: $started test run(s) started and $finished finished." >&2
  echo "  A test that waits for something that never comes ends the run; it is one of those" >&2
  echo "  without a result above." >&2
  exit 1
fi
if ! grep -qE '^test result: ok\. [1-9][0-9]* passed' "$log"; then
  echo "wasm-tests-finished.sh: no test ran." >&2
  exit 1
fi
