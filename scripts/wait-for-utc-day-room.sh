#!/usr/bin/env bash
#
# wait-for-utc-day-room.sh — before a visual-baseline server starts, make
# sure the run that follows stays inside one UTC day.
#
# The admin dashboard capture (`crates/impresspress-web/tests/e2e/
# visual-baseline.spec.ts`) compares the new-user chart and "New today",
# which count by UTC day. The server creates the bootstrap admin when it
# starts, and the suite captures the dashboard minutes later: a run whose
# server started before midnight UTC and whose capture came after it plotted
# that signup on yesterday, and the comparison failed (CI, 2026-10-26 and
# 2026-11-05, both servers up at 23:59). A baseline rendered across midnight
# would be wrong the same way.
#
# Waits, when fewer than MINUTES are left in the UTC day, until the next one
# has begun. MINUTES must cover the time from the server's start to the
# dashboard capture; the whole `e2e:visual` run took 7-8 minutes in CI.
#
# Usage: scripts/wait-for-utc-day-room.sh MINUTES

set -euo pipefail

minutes="${1:?usage: $0 MINUTES}"
now=$(date -u +%s)
left=$(( (now / 86400 + 1) * 86400 - now ))
if (( left < minutes * 60 )); then
    # A few seconds past midnight, so the server's clock is past it too.
    wait=$(( left + 5 ))
    echo "${left}s left in the UTC day, under ${minutes} minutes: waiting ${wait}s for the next one"
    sleep "$wait"
fi
echo "UTC day room: $(( (86400 - $(date -u +%s) % 86400) / 60 )) minutes left in $(date -u +%F)"
