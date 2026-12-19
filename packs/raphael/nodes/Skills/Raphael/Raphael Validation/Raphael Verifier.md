---
layer: 3
type: procedure
summary: "verify.py runs the checks of each criterion and reports the status, the evidence, the cause and the next step"
up: "[[Raphael Validation]]"
artifacts:
  - _attachments/skills/raphael/scripts/verify.py
  - _attachments/skills/raphael/schemas/verification-report.schema.json
artifact_tests:
  - _attachments/skills/raphael/tests/test_verify.py
---

## Content
**Run:** `verify.py <unit> <exec_record.json> <checks.json> [--blueprint F] [--allow-commands]`

- The record is the one intake produced.
- Checks: `{"executor", "attempt", "root", "scope": [...], "model", "effort", "criteria": {"AC1": [<check>, ...]}}`. Paths in the scope, the references and the patterns are relative to `root`, where commands also run.

**Returns** the unit's status, each criterion with its evidence, `cause` and `next`. Exit 0 only on PASS.

- With `--blueprint`, a criterion the checks leave out is INCONCLUSIVE. Pass it always: otherwise nobody notices.
- The scope covers whole folders: `src/app` does not cover `src/app2`, and `..` cannot leave it.
- Without `--allow-commands`, a command check is BLOCKED, not skipped.
- A record whose format was refused is INCONCLUSIVE whatever it says.
- `attempt` counts from 0; from 1 on, a unit that does not pass gets `parent_decides`.

## Evidence
`tests/test_verify.py`.


## Connections
- depends_on:: [[Raphael Check Types]] — the checks it can run
- depends_on:: [[Raphael Result Intake]] — reads the record it saves
