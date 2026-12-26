#!/usr/bin/env bash
# Fails when a workflow that starts by itself deploys anything but
# dev.impresspress.org or the browser demo, or when the pages sandbox's deploy
# can start in any way but by hand.
#
# Usage: scripts/check-deploy-triggers.sh [WORKFLOW...]   (default: all of them)
#
# A deploy is a step that uses an action made for it, or that runs a deploying
# command in the workflow itself, or that starts a workflow with
# `gh workflow run`. A command that takes what it does from an expression or a
# variable is refused as well, because it cannot be read here. `--dry-run` is
# no deploy.
#
# Not seen: what a script does that a step calls, an action of this repository,
# a workflow of another one, and a workflow started through the API.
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
# One command of a script, from the program's name to where the command ends.
# Options can stand before the word that says what it does.
COMMAND = re.compile(
    r"\bwrangler(?:@\S+)?[ \t][^\n;&|]*?(?:\b(?:deploy|publish|rollback|upload)\b|\$)[^\n;&|]*"
    # Also a package's name, before options that take variables: only a variable
    # right after it is a command that cannot be read.
    r"|\bimpresspress[ \t](?:[ \t\"']*\$|[^\n;&|]*?\bdeploy\b)[^\n;&|]*"
    r"|\bgh[ \t][^\n;&|]*?\bworkflow[ \t]+run\b[^\n;&|]*"
)
DRY_RUN = re.compile(r"(?<!\S)--dry-run(?!\S)")


def deploying_command(script):
    """The first command of `script` that deploys or may do so."""
    for found in COMMAND.finditer(script.replace("\\\n", " ")):
        if "$" in found.group(0) or not DRY_RUN.search(found.group(0)):
            return found.group(0).strip()
    return None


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
            command = deploying_command(str(step.get("run", "")))
            if action not in ACTIONS and not command:
                continue
            settings = step.get("with") or {}
            allowed = ALLOWED.get((name, action))
            if allowed and all(settings.get(key) == value for key, value in allowed.items()):
                seen.add(name)
                continue
            what = command or settings.get("command", action)
            problems.append(f"{path}: job `{job_id}`, step `{step.get('name', action)}` deploys by itself: {what}")

if len(sys.argv) > 2:  # all of them, and not one that was named
    for name in sorted({BY_HAND_ONLY, *(name for name, _ in ALLOWED)} - seen):
        if not any(name in problem for problem in problems):
            problems.append(f"{name}: not found, or it deploys nothing: this check is reading the wrong files")
if problems:
    sys.exit("\n".join(problems))
print("a merge deploys dev.impresspress.org and the browser demo, and nothing else")
PY
