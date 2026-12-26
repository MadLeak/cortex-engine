---
layer: 3
type: procedure
summary: "Each agent gets its own table of models and efforts: list what it offers, rate it, propose it, use it once approved"
up: "[[Raphael Appraisal]]"
artifacts:
  - _attachments/skills/raphael/scripts/models.py
  - _attachments/skills/raphael/schemas/model-map.schema.json
  - _attachments/skills/raphael/policies/models-claude-code.json
  - _attachments/skills/raphael/policies/models-antigravity.json
artifact_tests:
  - _attachments/skills/raphael/tests/test_models.py
---

## Content
A map gives `light`, `standard`, `strong` and optionally `top` their model, the efforts it accepts and its cost order. `categories` in it may move one category to another tier or effort in this agent only.

`models.py show` prints the table in use. A Claude Code copy starts with its shipped map. Any other copy has none: its workers run on the parent's model, and no work waits for a map.

**To make one,** when there is time for it or the owner asks:
1. List the models the owner can use, from the agent's own list or by asking. Never from memory.
2. Say what a worker can be given: any model, a few tiers, or an effort. With one model, vary only the effort; with no effort, leave `efforts` empty.
3. Rate them alike: the vendor's prices and measurements, users' reports, and the same three small tasks with known answers on each: a lookup, a synthesis, an isolated edit.
4. Write the map, run `models.py check`, show the owner the table and what is unproven.
5. After their yes: `models.py save <map> --approved-by <who>`. It serves this copy only and keeps the one before.

**Again only when the models change:** `models.py changed <model,model>` compares today's list with the rated one.

`models-antigravity.json` is a proposal, not in use until saved. There a definition file fixes a worker's model, so `worker` names the agent of each tier.

## Evidence
`tests/test_models.py`. The Antigravity proposal rests on published figures and one trial on 2026-12-25: `flash` and `inherit` both got a lookup, a synthesis and an isolated edit right. Three small tasks do not separate the two.

## Connections
- depends_on:: [[Raphael Routing Policy]] — the tiers it gives models to
