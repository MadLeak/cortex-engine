---
layer: 2
type: concept
summary: "A worker receives one short, complete handoff and returns one terse JSON result, nothing more"
up: "[[Raphael]]"
skill_load: on-demand
---

## Idea
The handoff is the whole contract: no conversation, no background the unit does not need. The answer is a status, a point result and its references.

## Why it matters
A terse result keeps the parent's context small, and a fixed format lets a script refuse an answer that only sounds finished.


## Connections
- related:: [[Raphael Validation]] — judges the result against the criteria
