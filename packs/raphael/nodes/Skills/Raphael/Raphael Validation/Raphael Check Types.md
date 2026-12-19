---
layer: 3
type: procedure
summary: "Prove each criterion with the cheapest check that can: references, a pattern, a command or a sibling worker"
up: "[[Raphael Validation]]"
---

## Content
Use the cheapest check that proves the criterion:

| Check | Proves |
|---|---|
| `{"type": "refs_exist"}` | every file and line cited exists, inside the scope |
| `{"type": "grep", "path": "a.py", "pattern": "def total", "min": 1}` | the pattern appears that often; with `"absent": true`, never |
| `{"type": "command", "argv": ["python", "-m", "unittest"], "expect_exit": 0, "timeout": 120}` | a test ends as expected; only commands the session may run |
| `{"type": "verifier", "by": "W2", "result": {"s": "PASS", "r": "reproduced"}}` | another worker agrees; it must not be the one who did the work |

- `refs_exist` catches invented references, not wrong conclusions: for those, open the line cited or add a `grep`.
- Use a `verifier` for medium and high risk, or when no deterministic check exists.
- Choose tests relevant to the change; do not run costly unrelated suites for form.

## Evidence
`run_check` in `scripts/verify.py`.
