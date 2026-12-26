---
layer: 3
type: procedure
summary: "Diagnose why a unit failed, apply the one fix that matches, escalate once at most, then decide in the parent"
up: "[[Raphael Appraisal]]"
---

## Content
1. Name the cause first; Validation gives its code.
2. Apply the matching fix:
   - a reply in the wrong format: ask the same worker to send it again;
   - missing context or a defective instruction: fix the handoff;
   - insufficient effort: raise the effort one step, or the model when it takes no more;
   - insufficient capability: move to the next tier of the model map that is another model;
   - a tool or environment failure: repair it; changing the model never helps.
3. One automatic escalation per unit. After that the parent decides, as it does at once with no map: do it directly, or tell the owner.
4. Never lower a criterion to make a cheaper path pass.

## Evidence
`next_step` in `scripts/verify.py`; `tests/test_verify.py`, class Escalation.


## Connections
- depends_on:: [[Raphael Status and Causes]] — the cause decides the fix
