---
layer: 3
type: procedure
summary: "intake.py accepts a worker's reply only as one terse JSON object; anything else counts as inconclusive"
up: "[[Raphael Delegation Contract]]"
artifacts:
  - _attachments/skills/raphael/scripts/intake.py
  - _attachments/skills/raphael/schemas/worker-result.schema.json
artifact_tests:
  - _attachments/skills/raphael/tests/test_parallel.py
  - _attachments/skills/raphael/tests/test_blueprint.py
---

## Content
**The result:** `{"s": "PASS|FAIL|INCONCLUSIVE|BLOCKED|DONE", "r": "<point result>", "refs": ["path:line"]}`. At most 600 characters in `r` (the handoff asks for 400, as a margin) and 12 references. No narrative, no logs; ask for detail separately.

**Run:** `intake.py <unit> <reply.txt|-> [--tokens N] [--ms N] [--save DIR]`

It prints a record with the result, whether the format was accepted, and the usage the runtime reported. One code fence around the object is taken off. Prose, extra fields or oversize text become `INCONCLUSIVE`, never done. Exit 0 accepted, 1 not. Usage that was not reported stays unknown; it is never estimated.

A refused reply may hold good work: ask the same worker to send it again within the format, without redoing it. Only if that fails does the unit go back to the parent.

Save results as they came; never retype them.

## Evidence
`tests/test_parallel.py`, class Intake; `tests/test_blueprint.py`, class Result.


## Connections
- depends_on:: [[Raphael Blueprint Validator]] — checks the result's schema with it
