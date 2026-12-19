---
layer: 2
type: concept
summary: "Most requests are answered directly; the pipeline starts only when splitting or verifying pays for itself"
up: "[[Raphael]]"
skill_load: core
---

## Idea
The gate is the first decision and usually the last: orchestration has a cost, and a small or tightly coupled task never repays it.

## Why it matters
Skipping the pipeline on simple work is the largest saving this skill makes. Skipping it on risky work is its most expensive mistake.


## Connections
- related:: [[Raphael Insight]] — what comes next when the gate is not passed
