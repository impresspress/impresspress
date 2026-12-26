#!/usr/bin/env bash
# Fails when a workflow that starts by itself deploys anything but
# dev.impresspress.org or the browser demo, or when the pages sandbox's deploy
# can start in any way but by hand.
#
# Usage: scripts/check-deploy-triggers.sh [WORKFLOW...]   (default: all of them)
#
# A deploy is a step that uses an action made for it, or that runs a deploying
# command in the workflow itself. One inside a script that a step calls is not
# seen. A step whose command is an expression is refused as well: what it
# deploys cannot be read here.
set -euo pipefail

if [ "$#" -eq 0 ]; then
  cd "$(dirname "${BASH_SOURCE[0]}")/.."
  shopt -s nullglob
  set -- .github/workflows/*.yml .github/workflows/*.yaml
fi

python3 - "$@" <<'PY'
import os
import re
import sys
import yaml

BY_HAND_ONLY = "deploy-pages-sandbox.yml"
# What may be deployed by a merge: the workflow, the action, and the settings
# of the step that say where it goes.
ALLOWED = {
    ("deploy-dev-sandbox.yml", "cloudflare/wrangler-action"): {
        "workingDirectory": "examples/dev-sandbox",
        "command": "deploy",
        "environment": None,
        "preCommands": None,
        "postCommands": None,
    },
    ("deploy-demo.yml", "peaceiris/actions-gh-pages"): {
        "external_repository": "impresspress/impresspress-demo",
    },
}
ACTIONS = {
    "cloudflare/wrangler-action",
    "cloudflare/pages-action",
    "peaceiris/actions-gh-pages",
    "actions/deploy-pages",
}
COMMAND = re.compile(
    r"\bwrangler(?:@\S+)?\s+(?:deploy|publish|rollback|versions\s+(?:deploy|upload)|pages\s+deploy)\b"
    r"|\bimpresspress\s+deploy\b"
)

problems = []
seen = set()
for path in sys.argv[1:]:
    name = os.path.basename(path)
    with open(path) as f:
        workflow = yaml.safe_load(f)
    # YAML 1.1 reads the key `on` as true.
    triggers = workflow.get("on", workflow.get(True))
    triggers = {triggers} if isinstance(triggers, str) else set(triggers)
    if name == BY_HAND_ONLY:
        seen.add(name)
        for trigger in sorted(triggers - {"workflow_dispatch"}):
            problems.append(f"{path}: starts on `{trigger}`; this address is deployed by hand only")
        continue
    # A called workflow runs for whatever its caller runs for.
    if triggers == {"workflow_dispatch"}:
        continue
    for job_id, job in workflow.get("jobs", {}).items():
        for step in job.get("steps", []):
            action = str(step.get("uses", "")).split("@")[0].lower()
            command = COMMAND.search(str(step.get("run", "")))
            if action not in ACTIONS and not command:
                continue
            settings = step.get("with") or {}
            allowed = ALLOWED.get((name, action))
            if allowed and all(settings.get(key) == value for key, value in allowed.items()):
                seen.add(name)
                continue
            what = command.group(0) if command else settings.get("command", action)
            problems.append(f"{path}: job `{job_id}`, step `{step.get('name', action)}` deploys by itself: {what}")

if len(sys.argv) > 2:  # all of them, and not one that was named
    for name in sorted({BY_HAND_ONLY, *(name for name, _ in ALLOWED)} - seen):
        if not any(name in problem for problem in problems):
            problems.append(f"{name}: not found, or it deploys nothing: this check is reading the wrong files")
if problems:
    sys.exit("\n".join(problems))
print("a merge deploys dev.impresspress.org and the browser demo, and nothing else")
PY
