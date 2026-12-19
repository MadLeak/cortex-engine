---
layer: 3
type: decision
summary: "What PASS, FAIL, INCONCLUSIVE and BLOCKED mean, and the cause codes that decide the next step"
up: "[[Raphael Validation]]"
---

## Content
- `PASS`: every check passed, with evidence.
- `FAIL`: a check demonstrably failed.
- `INCONCLUSIVE`: no check, the result broke its format, or the worker was not sure. Evidence is missing, not negative.
- `BLOCKED`: a check could not run: permission, missing file, environment.

A unit takes its worst status, in the order FAIL, BLOCKED, INCONCLUSIVE, PASS. The parent builds only on PASS, or tells the owner what is unverified.

Causes: `REQUIREMENT_AMBIGUITY`, `CONTEXT_INSUFFICIENT`, `INSTRUCTION_DEFECT`, `CAPABILITY_INSUFFICIENT`, `EFFORT_INSUFFICIENT`, `TOOL_OR_ENVIRONMENT_FAILURE`, `IMPLEMENTATION_DEFECT`, `MISSING_EVIDENCE`, `SCOPE_VIOLATION`, `PERMISSION_BLOCKED`.

## Evidence
`verify` and `worst` in `scripts/verify.py`.
