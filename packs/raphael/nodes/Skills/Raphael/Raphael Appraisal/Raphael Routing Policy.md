---
layer: 3
type: decision
summary: "The provisional table of categories, tiers, efforts and limits that routing reads; not yet benchmarked"
up: "[[Raphael Appraisal]]"
artifacts:
  - _attachments/skills/raphael/policies/routing-policy.json
artifact_tests:
  - _attachments/skills/raphael/tests/test_route.py
---

## Content
`policies/routing-policy.json` holds, per category, whether it may be delegated, its model tier, its effort and its kind of verification:

| Category | Delegable | Tier | Effort |
|---|---|---|---|
| lookup, mechanical | yes | light | low |
| research_read: find and extract facts | yes | light | medium |
| research_synthesis: weigh sources and conclude | yes | standard | medium |
| edit_isolated, verify | yes | standard | medium |
| debug | yes | strong | medium |
| edit_coupled, debug_complex, high_risk | no | parent | the parent's |

**Model and effort go together.** The category sets both when the worker starts; the Escalation Ladder raises one of them. Set effort per worker: changing it in the middle of a session loses the prompt cache. Avoid low effort for debugging or verifying: it misses defects.

**On the owner's request only:** a hard plan or decision goes to the `top` tier at `high` effort (`on_owner_request`). The router never picks it.

**Claude Haiku workers** get short handoffs: Claude Haiku 5.5 bills a prompt over 100,000 tokens at five times the price.

It also sets 3 workers at once, and 1 automatic escalation. It names no model: the agent's model map says which model each tier is.

The values are hypotheses: never claim savings from them.

## Evidence
The file itself, version 0.3.0-provisional: chosen from Anthropic's published cost and effort measurements, mostly of the 5.5 models, and users' reports read on 2026-12-25. No baseline comparison has been run.


## Connections
- related:: [[Raphael Policy Versions]] — how a new version replaces this one
- related:: [[Raphael Model Maps]] — gives each tier its model in one agent
