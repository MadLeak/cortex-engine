---
layer: 3
type: procedure
summary: "inventory.py records what this agent's runtime offers, so routing never assumes a fork or a model saving"
up: "[[Raphael Appraisal]]"
artifacts:
  - _attachments/skills/raphael/scripts/inventory.py
  - _attachments/skills/raphael/policies/runtime-inventory.json
artifact_tests:
  - _attachments/skills/raphael/tests/test_inventory.py
  - _attachments/skills/raphael/tests/test_route.py
---

## Content
**Run** once per installed copy, and after the agent's runtime is updated: `inventory.py --write [--fork|--no-fork] [--worktree] [--model NAME]`.

- **In Claude Code** (a copy under a `.claude` folder) it observes the version, the configured model and the environment overrides.
- **In any other agent** it observes nothing. Pass `--model` only when the parent's model is one of the routing policy's tiers.
- In both, the agent says whether it can fork its conversation and give a worker its own worktree: a script cannot see its tools.

Each copy has its own file in `~/.raphael`, so two agents on one machine never take each other's abilities for their own. Nothing is written inside the skill's folder: those files are sealed.

Before it has run, the shipped defaults apply: no fork, parent model unknown, so medium units stay in the parent.

## Evidence
`tests/test_route.py` routes with the shipped defaults and with a recorded machine; `tests/test_inventory.py` covers the script.
