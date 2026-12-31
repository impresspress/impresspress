#!/usr/bin/env bash
# usage: check-site-command.sh PROGRAM
#
# Fails unless PROGRAM, an `impresspress` as it is released, is both: with the
# word `site` a site of pages that has no accounts, no admin pages and no shop,
# and without it the whole program, which has no page of a site's owner.
#
# Where `sudo` asks for no password, as on GitHub's machines, it also fails
# unless root and the user a site belongs to are kept out of each other's way.
#
# It is for the program itself. The tests in `crates/` build theirs with the
# features that other tests need.
# shellcheck disable=SC2024 # What root says goes to a file of ours.
set -euo pipefail

[ $# = 1 ] || { echo "usage: check-site-command.sh PROGRAM" >&2; exit 2; }
program=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
work=$(cd "$(mktemp -d)" && pwd -P)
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
        ps -p "$pid" >/dev/null || break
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

stop

# run_as_root ARGUMENT...: the program, which `stop_root` stops.
run_as_root() {
    # shellcheck disable=SC2016 # The shell of root puts these in.
    sudo -n IMPRESSPRESS_LOG_FORMAT=text sh -c 'echo $$ >"$0"; exec "$@"' "$work/root" "$program" "$@" >"$work/log" 2>&1 &
    pid=$!
}
stop_root() {
    [ -s "$work/root" ] || return 0
    if ps -p "$pid" >/dev/null; then sudo -n kill "$(cat "$work/root")" || true; fi
    wait "$pid" 2>/dev/null || true
    pid=
    rm -f "$work/root"
}

# Whether the program that was just started ends by itself, and with an error.
refuses() {
    for _ in $(seq 1 120); do
        if ! ps -p "$pid" >/dev/null; then
            if wait "$pid"; then return 1; else return 0; fi
        fi
        sleep 0.5
    done
    return 1
}

# says WHAT TEXT: whether the program said so.
says() {
    grep -qF -- "$2" "$work/log" && return
    echo "$1: it does not say: $2"
    cat "$work/log"
    failed=1
}

root_and_the_owner() {
    local me before
    trap 'stop_root; stop; sudo -n rm -rf "$work"' EXIT
    me=$(id -un)
    echo "=== root starts the site of $me"
    before=$(ls -lnR "$work/site"; cksum "$work/site/data/impresspress.db")
    port=$(free_port)
    run_as_root site --folder "$work/site" --port "$port"
    refuses || { echo "root: the program starts the site of $me"; failed=1; }
    stop_root
    says root "$work/site/data/impresspress.db belongs to the user $me. Start the site as that user: sudo --preserve-env=IMPRESSPRESS_LOG_FORMAT -u $me $program site --folder $work/site"
    if [ "$before" != "$(ls -lnR "$work/site"; cksum "$work/site/data/impresspress.db")" ]; then
        echo "root: the program changed the site of $me"
        failed=1
    fi

    echo "=== root starts the whole program of $me as a site"
    before=$(ls -lnR "$work/everything")
    run_as_root site --folder "$work/everything" --port "$port"
    refuses || { echo "root: the program starts a site there"; failed=1; }
    stop_root
    says root "$work/everything/data/impresspress.db belongs to the user $me. Start the site as that user: "
    if [ "$before" != "$(ls -lnR "$work/everything")" ]; then
        echo "root: the program changed the folder of $me"
        failed=1
    fi

    echo "=== root starts a new site in a folder of $me"
    mkdir "$work/new"
    port=$(free_port)
    run_as_root site --folder "$work/new" --port "$port"
    answers "impresspress site, as root"
    says root "You started this as root, and the folder $work/new belongs to the user $me."
    stop_root

    echo "=== $me starts the site that root made"
    "$program" site --folder "$work/new" --port "$port" >"$work/log" 2>&1 &
    pid=$!
    refuses || { echo "$me: the program starts the site of root"; failed=1; }
    stop
    says "$me" "Files of this site belong to root, such as $work/new/data/impresspress.db, and $me cannot write them. Give all files of the site to $me, or choose another folder: $program site --port $port --folder "
    sudo -n chown -R "$me" "$work/new/data"
    "$program" site --folder "$work/new" --port "$port" >"$work/log" 2>&1 &
    pid=$!
    answers "the site that root gave back"
    expect "the site that root gave back" 200 /b/site
    stop

    echo "=== $me starts a site in the folder of the whole program, which is root's"
    # With its group, which can write there where the umask is 002.
    sudo -n chown -R "0:0" "$work/everything/data"
    "$program" site --folder "$work/everything" --port "$port" >"$work/log" 2>&1 &
    pid=$!
    refuses || { echo "$me: the program starts a site in a folder of root"; failed=1; }
    stop
    says "$me" "$work/everything/data/impresspress.db belongs to the user root, and $me cannot write there. Choose another folder: $program site --port $port --folder "
}

if [ "$(id -u)" != 0 ] && sudo -n true 2>/dev/null; then
    root_and_the_owner
elif [ -n "${GITHUB_ACTIONS:-}" ]; then
    echo "sudo asks for a password here, so nothing checks the program as root"
    failed=1
else
    echo "SKIPPED: the program as root. It needs a user for whom sudo asks for no password."
fi

[ "$failed" = 0 ] && echo "the program is a site with the word \`site\`, and is itself without it"
exit "$failed"
