---
layer: 3
type: example
summary: "A small valid Blueprint with two parallel units, to copy the shape of the JSON from"
up: "[[Raphael Insight]]"
---

## Content
```json
{"protocol": "raphael.blueprint.v1", "run_id": "run-20270105-01",
 "intent": "Find why invoice totals differ between the API and the screen",
 "deliverable": "Both calculations located, with file references",
 "constraints": ["read-only"], "assumptions": [{"text": "both read the same database", "safe": true}],
 "ambiguities": [{"id": "Q1", "question": "Include refunds?", "material": false, "resolution": "none"}],
 "units": [
  {"id": "U1", "objective": "Trace the total in the API", "outcome": "function and line that computes it",
   "reads": ["backend/"], "writes": [], "depends_on": [], "needs_history": false,
   "returns_result": true, "risk": "low",
   "acceptance": [{"id": "AC1", "check": "function located", "evidence": "path:line"}]},
  {"id": "U2", "objective": "Trace the total on the screen", "outcome": "component and line that computes it",
   "reads": ["frontend/"], "writes": [], "depends_on": [], "needs_history": false,
   "returns_result": true, "risk": "low",
   "acceptance": [{"id": "AC2", "check": "component located", "evidence": "path:line"}]}],
 "parallel_groups": [ ["U1", "U2"] ], "route_hint": "full"}
```

## Evidence
`scripts/test_skills.py` in the engine's repository validates this example with `scripts/validate_blueprint.py`.
