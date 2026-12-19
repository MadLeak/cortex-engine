---
layer: 3
type: decision
summary: "Ask only when an ambiguity is material and only the owner can settle it; otherwise assume safely and say so"
up: "[[Raphael Insight]]"
---

## Content
An ambiguity is material when it would change the deliverable or the risk. Resolve each one:
- `ask`: material, and only the owner can decide. Ask before planning: the planner refuses until the answer is recorded and the Blueprint routed again.
- `assume`: material, but a safe assumption exists. Record it and go on.
- `none`: immaterial. Note it and go on.

Never ask what a file or a command can answer.

## Evidence
The Blueprint validator refuses a material ambiguity left as `none`, and one assumed with no safe assumption recorded.
