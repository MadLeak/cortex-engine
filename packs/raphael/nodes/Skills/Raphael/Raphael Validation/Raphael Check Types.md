---
layer: 3
type: procedure
summary: "Prove each criterion with the cheapest check that can: references, a pattern, a command or a sibling worker"
up: "[[Raphael Validation]]"
---

## Content
- `refs_exist`: every file and line cited exists, inside the scope. Catches invented references.
- `grep`: a pattern appears in a file at least so many times, or not at all.
- `command`: a test or command ends with the expected exit code. Only commands the session may run.
- `verifier`: the result of another worker. It counts only when that worker did not do the work. Use it for medium and high risk, or when no deterministic check exists.

Choose tests relevant to the change; do not run costly unrelated suites for form.

## Evidence
`run_check` in `scripts/verify.py`.
