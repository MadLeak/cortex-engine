---
layer: 3
type: procedure
summary: "inventory.py records what this machine's runtime offers, so routing never assumes a fork or a model saving"
up: "[[Raphael Appraisal]]"
artifacts:
  - _attachments/skills/raphael/scripts/inventory.py
  - _attachments/skills/raphael/policies/runtime-inventory.json
artifact_tests:
  - _attachments/skills/raphael/tests/test_inventory.py
  - _attachments/skills/raphael/tests/test_route.py
---

## Content
**Run** once per machine, and after the agent's runtime is updated: `inventory.py --write [--fork|--no-fork] [--worktree]`.

It observes what a script can see in Claude Code (version, configured model, environment overrides) and saves it in `~/.raphael/runtime-inventory.json`. It cannot see the agent's tools, so the agent says whether it can fork its conversation and give a worker its own worktree.

With other runtimes, or before it has run, the shipped defaults apply: no fork, parent model unknown, so medium units stay in the parent.

It never writes inside the skill's folder: those files are sealed.

## Evidence
`tests/test_route.py` routes with the shipped defaults and with a recorded machine; `tests/test_inventory.py` covers the script.
