---
layer: 3
type: procedure
summary: "validate_blueprint.py checks a Blueprint or a worker's result and prints every defect with its code"
up: "[[Raphael Insight]]"
artifacts:
  - _attachments/skills/raphael/scripts/validate_blueprint.py
  - _attachments/skills/raphael/schemas/task-blueprint.schema.json
artifact_tests:
  - _attachments/skills/raphael/tests/test_blueprint.py
---

## Content
**Run:** `validate_blueprint.py <file.json> [--result]`. Prints `{"ok", "errors": [{"code", "msg"}]}`; exit 0 valid, 1 invalid, 2 unreadable.

**Checks, in order:**
- The schema: types, required and unknown fields, lengths, allowed values. With `--result` it checks a worker's result and stops here.
- `DUPLICATE_ID`, `REDUNDANT_UNIT` (same objective twice), `UNKNOWN_DEPENDENCY`, `CYCLE`.
- `WEAK_EVIDENCE`: a criterion proven by the worker's own word.
- `UNRESOLVED_AMBIGUITY`, `UNSAFE_ASSUMPTION`.
- `PARALLEL_CONFLICT`: grouped units that depend on each other, write the same path or one inside the other, or sit in two groups.
- `ROUTE_MISMATCH`: `direct` with more than one unit.

The other scripts reuse its functions, so every one of them prints UTF-8, explains itself with `--help`, reads files a Windows shell saved as UTF-16, and answers a mistake with one `refused:` line and exit 2. Standard library only.

## Evidence
`tests/test_blueprint.py`: valid Blueprints pass and each defect class is caught.


## Connections
- example_of:: [[Skill Artifacts]] — a script specified by its note
