---
layer: 3
type: procedure
summary: "plan.py turns a Blueprint and its routing decisions into waves with a ready handoff for every worker"
up: "[[Raphael Parallel]]"
artifacts:
  - _attachments/skills/raphael/scripts/plan.py
  - _attachments/skills/raphael/schemas/execution-plan.schema.json
artifact_tests:
  - _attachments/skills/raphael/tests/test_parallel.py
---

## Content
**Run:** `plan.py <blueprint.json> <routing.json> [--max N]`

**Returns** `{"protocol", "run_id", "max_concurrent", "waves"}`. Each wave lists its units with their mechanism and, for delegated ones, `call` (the kind of worker, model, effort, isolation) and `handoff` (its full prompt). Direct units have neither.

`call` uses Claude Code's names: `fork`, `Explore` for a read-only worker, `general-purpose` for a writer, `worktree` isolation. Another runtime maps them to its own.

A handoff over 2,400 characters is refused with exit 1, never cut: cutting it would lose the return contract. Split the unit instead.

## Evidence
`tests/test_parallel.py`: waves, the cap, write conflicts, worktrees, handoff sections and the refusal.


## Connections
- depends_on:: [[Raphael Wave Rules]] — the rules this script applies
- depends_on:: [[Raphael Handoff Format]] — the text it writes for each worker
