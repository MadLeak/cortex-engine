---
layer: 3
type: procedure
summary: "route.py applies the mechanism rules to a Blueprint and prints one routing decision per unit"
up: "[[Raphael Appraisal]]"
artifacts:
  - _attachments/skills/raphael/scripts/route.py
  - _attachments/skills/raphael/schemas/routing-decision.schema.json
artifact_tests:
  - _attachments/skills/raphael/tests/test_route.py
---

## Content
**Run:** `route.py <blueprint.json> <estimates.json> [--policy F] [--inventory F] [--prefs F] [--models F]`

- Estimates: `{"U1": {"category": "research_read", "size": "large"}}`, one entry per unit. The category is one of the routing policy's; the size is `small`, `medium` or `large`.
- Preferences: `{"when.prefer_direct": -1..1}`, optional.
- Inventory: the file given, else the one this copy of the skill recorded, else the shipped defaults, which assume no fork and an unknown parent model.
- Models: the map given, else this copy's own. With none, large self-contained units still get a fresh worker, on the parent's model.

**Returns** a JSON array: unit, category, size, mechanism (`direct`, `fork`, `fresh`, `serialize`), tier, model, effort, the rule applied and why, how to verify, what blocks it, policy version. `confidence` stays null: nothing has calibrated it.

A configured model name is read as its tier by the map. An unknown cost, on either side, is never counted as a saving.

## Evidence
`tests/test_route.py`.


## Connections
- depends_on:: [[Raphael Mechanism Rules]] — the rules this script applies
- depends_on:: [[Raphael Routing Policy]] — categories, tiers and efforts come from it
- depends_on:: [[Raphael Model Maps]] — models and costs come from it
