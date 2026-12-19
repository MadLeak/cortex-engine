---
layer: 3
type: procedure
summary: "The sections of a handoff in order: ROOT, GOAL, APPLY, SCOPE, CONSTRAINTS, ACCEPT, RETURN and STOP"
up: "[[Raphael Delegation Contract]]"
---

## Content
- `ROOT`: the folder every path is relative to.
- `GOAL`: the objective and its observable outcome.
- `APPLY`: the role and category.
- `SCOPE`: what to read, what may be written.
- `CONSTRAINTS`: limits, always with: start no workers, touch nothing outside SCOPE.
- `ACCEPT`: each criterion with its evidence.
- `RETURN`: the exact result format.
- `STOP`: when ACCEPT is met, or return BLOCKED with the reason. Work left unchecked makes the result INCONCLUSIVE.

A fresh worker sees nothing else, so it also gets `CONTEXT` (the intent) and `ASSUME` (the safe assumptions) after ROOT. A writer with its own worktree gets `WORKTREE`, and a unit that builds on others gets their results as `INPUT`, last. A fork already has the history: do not repeat it.

## Evidence
`handoff` in `scripts/plan.py`; `tests/test_parallel.py`, class Handoff.
