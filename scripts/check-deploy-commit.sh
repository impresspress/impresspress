#!/usr/bin/env bash
# Whether the commit somebody named may be put on an address by hand.
#
# Usage: COMMIT=<40 hex> [GO_BACK=true] scripts/check-deploy-commit.sh ADDRESS DIR
#
# Run in a clone with the whole history of `main`. DIR is the sandbox's
# directory, and ADDRESS/deployed-commit.txt names the commit that is there
# now; whoever deploys puts that file into the bundle.
#
# Refused is what is not a full commit on `main`, a commit whose
# DIR/wrangler.toml does not name ADDRESS, because a deploy takes an address away
# that the file does not name, and one that would take the address back to an
# older state, unless GO_BACK is `true`. An address that does not answer with a
# commit is refused as well: the first deploy makes a Worker and an address,
# and that is done by hand and not here. COMMIT is a stranger's text until the
# first check has passed, so it is not repeated before.
set -euo pipefail

die() {
  printf 'check-deploy-commit.sh: %s\n' "$*" >&2
  exit 1
}

[ $# -eq 2 ] || die "usage: COMMIT=<40 hex> $0 ADDRESS DIR"
ADDRESS="$1"
DIR="$2"
is_commit() { [[ "$1" =~ ^[0-9a-f]{40}$ ]]; }

is_commit "${COMMIT:-}" || die "the commit has to be its full name: 40 characters, 0 to 9 and a to f"
git merge-base --is-ancestor "$COMMIT" refs/remotes/origin/main 2>/dev/null || die "$COMMIT is not on main"
git show "$COMMIT:$DIR/wrangler.toml" 2>/dev/null | grep -F "\"${ADDRESS#*://}\"" >/dev/null ||
  die "$COMMIT is from before $DIR had the address $ADDRESS, and would take it away"

live="$(curl -fsS --max-time 30 "$ADDRESS/deployed-commit.txt" | head -c 100 | tr -d '\0')" ||
  die "$ADDRESS does not answer. If it was never deployed, the first time is by hand: see $DIR/README.md"
is_commit "$live" || die "$ADDRESS does not say which commit it is at. Deploy by hand once: see $DIR/README.md"

if git merge-base --is-ancestor "$live" "$COMMIT" 2>/dev/null; then
  echo "$ADDRESS goes from $live to $COMMIT"
elif [ "${GO_BACK:-}" = true ]; then
  echo "$ADDRESS goes BACK from $live to $COMMIT, as asked"
else
  die "$ADDRESS is at $live, which $COMMIT does not contain. To go back on purpose, say so with go_back"
fi
