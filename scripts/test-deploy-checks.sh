#!/usr/bin/env bash
# Tests check-deploy-commit.sh and check-deploy-triggers.sh on a repository and
# workflows made here. Needs no network: the address is a directory.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
failures=0

# expect NAME pass|WORDS COMMAND...: WORDS have to be in what a refusal says.
expect() {
  local name="$1" wanted="$2" status=0
  shift 2
  "$@" >"$TMP/out" 2>&1 || status=$?
  if { [ "$wanted" = pass ] && [ "$status" -eq 0 ]; } ||
    { [ "$wanted" != pass ] && [ "$status" -ne 0 ] && grep -qF -- "$wanted" "$TMP/out"; }; then
    echo "  ok: $name"
  else
    echo "  FAIL: $name (exit $status)"
    sed 's/^/    | /' "$TMP/out"
    failures=$((failures + 1))
  fi
}

# --- the commit ---
repo="$TMP/repo"
git init -q "$repo"
cd "$repo"
commit() {
  git -c user.name=t -c user.email=t@example.com -c core.hooksPath=/dev/null commit -q --allow-empty -m "$1"
  git rev-parse HEAD
}
before="$(commit before)"
mkdir sandbox && touch sandbox/wrangler.toml && git add sandbox
one="$(commit one)"
two="$(commit two)"
three="$(commit three)"
git update-ref refs/remotes/origin/main "$three"
elsewhere="$(commit elsewhere)"
mkdir "$TMP/live"
check() { env COMMIT="$1" GO_BACK="${2:-false}" "$HERE/check-deploy-commit.sh" "file://$TMP/live" sandbox; }

expect "an address that was never deployed" "does not answer" check "$two"
echo '<!doctype html>' >"$TMP/live/deployed-commit.txt"
expect "an address that does not say its commit" "does not say which commit" check "$two" true
echo "$two" >"$TMP/live/deployed-commit.txt"
expect "a newer commit" pass check "$three"
expect "the commit that is there" pass check "$two"
expect "an older commit" "go back on purpose" check "$one"
expect "an older commit, on purpose" pass check "$one" true
expect "a word that is not true" "go back on purpose" check "$one" yes
expect "a commit that is not on main" "is not on main" check "$elsewhere" true
expect "a commit nobody has" "is not on main" check 0123456789012345678901234567890123456789
expect "a commit from before the address" "from before" check "$before" true
for text in "" main "${two:0:12}" "${two^^}" " $two" "$two " "$two"$'\n' "$two"$'\n'"deploy" $'x\n'"$two" "$two;id" '$(touch '"$TMP"'/ran)'; do
  expect "$(printf 'not a commit: %q' "$text")" "has to be its full name" check "$text" true
done
[ ! -e "$TMP/ran" ] || { echo "  FAIL: a value was run"; failures=$((failures + 1)); }

# --- the triggers ---
cd "$TMP"
workflow() { # NAME TRIGGERS ACTION SETTINGS
  printf 'on: %s\njobs: {deploy: {steps: [{name: Deploy, uses: "%s@0", with: %s}]}}\n' "$2" "$3" "$4" >"$TMP/$1"
}
triggers() { "$HERE/check-deploy-triggers.sh" "$@"; }
good='{workingDirectory: examples/dev-sandbox, command: deploy, apiToken: x}'
workflow deploy-dev-sandbox.yml '{push: {branches: [main]}, workflow_dispatch: }' cloudflare/wrangler-action "$good"
expect "the dev sandbox on a merge" pass triggers deploy-dev-sandbox.yml
workflow deploy-dev-sandbox.yml push cloudflare/wrangler-action '{workingDirectory: examples/dev-sandbox, command: deploy --env bootstrap}'
expect "another environment on a merge" "deploy --env bootstrap" triggers deploy-dev-sandbox.yml
workflow deploy-dev-sandbox.yml push cloudflare/wrangler-action '{workingDirectory: examples/dev-sandbox, command: deploy, environment: bootstrap}'
expect "another environment by the action's setting" "deploys by itself" triggers deploy-dev-sandbox.yml
workflow deploy-dev-sandbox.yml push cloudflare/wrangler-action '{workingDirectory: examples/dev-sandbox, command: deploy, postCommands: x}'
expect "more commands after it" "deploys by itself" triggers deploy-dev-sandbox.yml
workflow other.yml push cloudflare/wrangler-action "$good"
expect "another workflow on a merge" "deploys by itself" triggers other.yml
workflow other.yml '{schedule: [{cron: "0 0 * * *"}]}' cloudflare/wrangler-action "$good"
expect "another workflow by the clock" "deploys by itself" triggers other.yml
workflow other.yml workflow_dispatch cloudflare/wrangler-action "$good"
expect "another workflow by hand" pass triggers other.yml
printf 'on: push\njobs: {a: {steps: [{run: "npx wrangler@4 deploy"}]}}\n' >other.yml
expect "a command on a merge" "wrangler@4 deploy" triggers other.yml
workflow deploy-pages-sandbox.yml workflow_dispatch cloudflare/wrangler-action '{command: deploy}'
expect "the pages sandbox by hand" pass triggers deploy-pages-sandbox.yml
workflow deploy-pages-sandbox.yml '[push, workflow_dispatch]' cloudflare/wrangler-action '{command: deploy}'
expect "the pages sandbox on a merge" "deployed by hand only" triggers deploy-pages-sandbox.yml

[ "$failures" -eq 0 ] || { echo "test-deploy-checks.sh: $failures failure(s)" >&2; exit 1; }
echo "test-deploy-checks.sh: all cases pass"
