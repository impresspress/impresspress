#!/usr/bin/env bash
# usage: check-site-command.sh PROGRAM
#
# Fails unless PROGRAM, an `impresspress` as it is released, is both: with the
# word `site` a site of pages that has no accounts, no admin pages and no shop,
# and without it the whole program, which has no page of a site's owner.
#
# It is for the program itself. The tests in `crates/` build theirs with the
# features that other tests need.
set -euo pipefail

[ $# = 1 ] || { echo "usage: check-site-command.sh PROGRAM" >&2; exit 2; }
program=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
work=$(mktemp -d)
pid=
failed=0

stop() {
    [ -z "$pid" ] || { kill "$pid" 2>/dev/null; wait "$pid" 2>/dev/null; } || true
    pid=
}
trap 'stop; rm -rf "$work"' EXIT

free_port() {
    python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'
}

status() { curl -s -o /dev/null -w '%{http_code}' --max-time 20 "http://127.0.0.1:$port$1" || true; }

# Wait until the program that was just started answers.
answers() {
    for _ in $(seq 1 240); do
        [ "$(status /health)" = 200 ] && return
        kill -0 "$pid" 2>/dev/null || break
        sleep 0.5
    done
    echo "$1: the program does not answer. It said:"
    cat "$work/log"
    exit 1
}

# expect WHAT STATUS ADDRESS...
expect() {
    local what=$1 wanted=$2 address got
    shift 2
    for address in "$@"; do
        got=$(status "$address")
        [ "$got" = "$wanted" ] && continue
        echo "$what: $address answers $got and not $wanted"
        failed=1
    done
}

mkdir "$work/site" "$work/everything"

port=$(free_port)
"$program" site --folder "$work/site" --port "$port" >"$work/log" 2>&1 &
pid=$!
answers "impresspress site"
# A new site has its owner's page, and no page of its own yet.
expect "impresspress site" 200 /b/site
expect "impresspress site" 404 / /b/admin /b/auth/login /b/auth/bootstrap /b/products /b/dev
stop

port=$(free_port)
cd "$work/everything"
IMPRESSPRESS_LISTEN="127.0.0.1:$port" "$program" >"$work/log" 2>&1 &
pid=$!
answers "impresspress"
expect "impresspress" 200 /b/auth/login
expect "impresspress" 404 /b/site

[ "$failed" = 0 ] && echo "the program is a site with the word \`site\`, and is itself without it"
exit "$failed"
