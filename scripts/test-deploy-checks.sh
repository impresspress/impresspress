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
mkdir sandbox && echo 'routes = [{ pattern = "earlier.example" }]' >sandbox/wrangler.toml && git add sandbox
moved="$(commit "before it moved")"
echo "routes = [{ pattern = \"$TMP/live\" }, { pattern = \"earlier.example\" }]" >sandbox/wrangler.toml && git add sandbox
one="$(commit one)"
two="$(commit two)"
three="$(commit three)"
echo "routes = [{ pattern = \"$TMP/live\" }]" >sandbox/wrangler.toml && git add sandbox
lost="$(commit "without the earlier address")"
git update-ref refs/remotes/origin/main "$lost"
elsewhere="$(commit elsewhere)"
# git takes a tag of this name for the branch, unless it is told the whole name.
git tag origin/main "$elsewhere" 2>/dev/null
mkdir "$TMP/live"
check() { env COMMIT="$1" GO_BACK="${2:-false}" "$HERE/check-deploy-commit.sh" "file://$TMP/live" sandbox https://earlier.example; }

expect "an address that was never deployed" "does not answer" check "$two"
expect "an address that was added and is not made yet" "An address that is added" check "$two"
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
expect "a commit from before the address" "does not name" check "$before" true
expect "a commit that would take the address away" "does not name file://$TMP/live" check "$moved" true
expect "a newer commit that would take the other address away" "does not name https://earlier.example" check "$lost"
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
workflow deploy-dev-sandbox.yml push cloudflare/wrangler-action '{workingDirectory: examples/dev-sandbox, command: deploy, preCommands: x}'
expect "more commands before it" "deploys by itself" triggers deploy-dev-sandbox.yml
workflow deploy-dev-sandbox.yml push cloudflare/wrangler-action '{workingDirectory: examples/pages-sandbox, command: deploy}'
expect "another directory on a merge" "deploys by itself" triggers deploy-dev-sandbox.yml
workflow deploy-demo.yml push peaceiris/actions-gh-pages '{external_repository: impresspress/impresspress-demo}'
expect "the demo on a merge" pass triggers deploy-demo.yml
workflow deploy-demo.yml push peaceiris/actions-gh-pages '{external_repository: impresspress/site}'
expect "another repository's pages on a merge" "deploys by itself" triggers deploy-demo.yml
workflow other.yml push cloudflare/wrangler-action "$good"
expect "another workflow on a merge" "deploys by itself" triggers other.yml
workflow other.yml '{schedule: [{cron: "0 0 * * *"}]}' cloudflare/wrangler-action "$good"
expect "another workflow by the clock" "deploys by itself" triggers other.yml
workflow other.yml workflow_dispatch cloudflare/wrangler-action "$good"
expect "another workflow by hand" pass triggers other.yml
workflow other.yml workflow_call cloudflare/wrangler-action "$good"
expect "another workflow that others call" "deploys by itself" triggers other.yml
workflow other.yml '[workflow_dispatch, workflow_call]' cloudflare/wrangler-action "$good"
expect "another workflow by hand and called" "deploys by itself" triggers other.yml

command_on_push() { # COMMAND, as YAML text in double quotes
  printf 'on: push\njobs: {a: {steps: [{name: Run, run: "%s"}]}}\n' "$1" >other.yml
  triggers other.yml
}
for command in 'npx wrangler@4 deploy' 'wrangler -c x deploy' 'wrangler --env bootstrap deploy' \
  'wrangler ${{ inputs.what }}' 'wrangler $WHAT' 'wrangler \\\n  deploy' 'cd x && wrangler versions upload' \
  'wrangler deploy --dry-run=false' 'wrangler deploy --dry-run && wrangler deploy' \
  'impresspress --release deploy' 'impresspress $WHAT' 'gh workflow run deploy-pages-sandbox.yml' 'gh -R a/b workflow run x.yml'; do
  expect "on a merge: $command" "deploys by itself" command_on_push "$command"
done
for command in 'wrangler deploy --dry-run' 'wrangler --version; echo deploy' 'cargo build -p impresspress --target $TARGET' \
  'cargo build -p impresspress\ncargo test deploy' 'gh run list'; do
  expect "on a merge, and no deploy: $command" pass command_on_push "$command"
done
workflow deploy-pages-sandbox.yml workflow_dispatch cloudflare/wrangler-action '{command: deploy}'
expect "the pages sandbox by hand" pass triggers deploy-pages-sandbox.yml
workflow deploy-pages-sandbox.yml '[push, workflow_dispatch]' cloudflare/wrangler-action '{command: deploy}'
expect "the pages sandbox on a merge" "deployed by hand only" triggers deploy-pages-sandbox.yml
workflow deploy-pages-sandbox.yml workflow_dispatch cloudflare/wrangler-action '{command: deploy}'
workflow deploy-dev-sandbox.yml push cloudflare/wrangler-action "$good"
workflow deploy-demo.yml push peaceiris/actions-gh-pages '{external_repository: impresspress/impresspress-demo}'
expect "the three together" pass triggers deploy-pages-sandbox.yml deploy-dev-sandbox.yml deploy-demo.yml
expect "without the pages sandbox" "deploy-pages-sandbox.yml: not found" triggers deploy-dev-sandbox.yml deploy-demo.yml
expect "without the dev sandbox" "deploy-dev-sandbox.yml: not found" triggers deploy-pages-sandbox.yml deploy-demo.yml
expect "without the demo" "deploy-demo.yml: not found" triggers deploy-pages-sandbox.yml deploy-dev-sandbox.yml

[ "$failures" -eq 0 ] || { echo "test-deploy-checks.sh: $failures failure(s)" >&2; exit 1; }
echo "test-deploy-checks.sh: all cases pass"
