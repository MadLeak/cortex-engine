---
layer: 3
type: procedure
summary: "Intent, facts read first, requirements, the fewest units with one outcome each, and evidence for every criterion"
up: "[[Raphael Insight]]"
---

## Content
1. **Intent**: one sentence with the outcome wanted, one line for the deliverable.
2. **Look before inferring**: read what the request points at. Only what could not be checked is an assumption.
3. **Separate** requirements, constraints and assumptions. An assumption is safe only if being wrong costs a cheap redo, never lost data, an outside effect or a decision that was the owner's.
4. **Units**: the fewest that each have one observable outcome. Never split coupled edits. For each one record what it reads and writes, what it depends on, whether it needs the conversation, whether the parent needs its output, and its risk.
5. **Acceptance**: at least one criterion per unit with the evidence that proves it: a test, a file and line, a command and its output. A worker's word is not evidence. A search also needs a criterion that nothing was missed, proven by a count or a second search: valid references do not show it is complete.
6. **Parallel groups**: units with no dependency between them and no shared writes.
7. **Route hint**: `direct` for a single unit, otherwise `full`.

Keep it short: the Blueprint is internal and costs tokens.

## Evidence
The fields are those of `schemas/task-blueprint.schema.json`.
