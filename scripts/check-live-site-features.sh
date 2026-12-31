#!/usr/bin/env bash
# Fails when a live site (`impresspress-server` with `site`) is built with the
# sandbox's editing, when `impresspress` is built without the site block, which
# its command `site` needs, or when it can be built with that editing, or when
# another program can be built with the site block.
#
# A cargo feature that one crate turns on is on for everything built with it,
# so a dependency added elsewhere can bring either about without a word.
set -euo pipefail

# The features of impresspress-core in the build that `$@` selects, one a line.
core_features() {
    cargo tree --locked -e normal --prefix none -f '{p}|{f}' "$@" |
        sed -n 's/^impresspress-core v[^|]*|//p' | tr ',' '\n' | sort -u
}

has() { grep -qxF "$2" <<<"$1"; }

failed=0

site=$(core_features -p impresspress-server --features site)
if ! has "$site" block-site; then
    echo "a live site is built without the site block, or this check reads the wrong lines"
    failed=1
fi
if ! has "$(core_features -p impresspress)" block-site; then
    echo "impresspress is built without the site block, which \`impresspress site\` needs"
    failed=1
fi
command=$(core_features -p impresspress --all-features)
for editing in block-dev site-runtime; do
    if has "$site" "$editing"; then
        echo "a live site is built with \`$editing\`"
        failed=1
    fi
    if has "$command" "$editing"; then
        echo "impresspress can be built with \`$editing\`"
        failed=1
    fi
done

for program in impresspress-cloudflare impresspress-web; do
    all=$(core_features -p "$program" --all-features)
    if ! has "$all" block-contact; then
        echo "$program: no \`block-contact\` found: this check reads the wrong lines"
        failed=1
    fi
    if has "$all" block-site; then
        echo "$program can be built with the site block"
        failed=1
    fi
done

[ "$failed" = 0 ] && echo "the site block and the sandbox's editing are in separate builds"
exit "$failed"
