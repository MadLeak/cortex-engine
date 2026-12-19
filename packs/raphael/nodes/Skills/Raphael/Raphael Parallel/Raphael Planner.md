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
**Run:** `plan.py <blueprint.json> <routing.json> [--max N] [--results DIR]`

**Returns** `{"protocol", "run_id", "max_concurrent", "waves"}`. Each wave lists its units with their mechanism and, for delegated ones, `call` (the kind of worker, model, effort, isolation) and `handoff` (its full prompt). Direct units have neither.

**Dependants.** A delegated unit that needs another's result has no handoff yet: `waits_for` names those units. Once they pass Validation, run it again with `--results` and the folder where intake saved them: the results go into the handoff as `INPUT`. Record a direct unit's result through intake too when another unit needs it.

`call` uses Claude Code's names: `fork`, `Explore` for a read-only worker, `general-purpose` for a writer, `worktree` isolation. Another runtime maps them to its own.

A handoff over 2,400 characters is refused with exit 1, never cut: cutting it would lose the return contract. Split the unit instead. A plan with an open question for the owner is refused as well.

## Evidence
`tests/test_parallel.py`: waves, the cap, write conflicts, worktrees, dependants, handoff sections and the refusals.


## Connections
- depends_on:: [[Raphael Wave Rules]] — the rules this script applies
- depends_on:: [[Raphael Handoff Format]] — the text it writes for each worker
