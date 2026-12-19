---
layer: 3
type: decision
summary: "The provisional table of categories, models, efforts, limits and cost order that routing reads; not yet benchmarked"
up: "[[Raphael Appraisal]]"
artifacts:
  - _attachments/skills/raphael/policies/routing-policy.json
artifact_tests:
  - _attachments/skills/raphael/tests/test_route.py
---

## Content
`policies/routing-policy.json` holds, per category, whether it may be delegated, its model tier, its effort and its kind of verification:

| Category | Delegable | Tier |
|---|---|---|
| lookup, mechanical, research_read | yes | haiku |
| edit_isolated, debug, verify | yes | sonnet |
| edit_coupled, debug_complex, high_risk | no | parent |

It also sets 3 workers at once, 1 automatic escalation, and the cost order of the tiers. The tiers carry Claude's names; another runtime maps its own models to them.

The values are hypotheses: never claim savings from them.

## Evidence
The file itself, version 0.1.0-provisional; no baseline comparison has been run.


## Connections
- related:: [[Raphael Policy Versions]] — how a new version replaces this one
