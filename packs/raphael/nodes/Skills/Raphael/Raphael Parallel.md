---
layer: 2
type: concept
summary: "Execution: units run in dependency waves, three workers at most, never two writers on one path"
up: "[[Raphael]]"
skill_load: on-demand
---

## Idea
Routing decisions become a plan of waves. The parent launches each wave, does the direct units itself, and takes results back before the next wave starts.

## Why it matters
It rules out two failures of parallel work: two writers on one file, and a dependant started on a result nobody checked.


## Connections
- depends_on:: [[Raphael Appraisal]] — plans the mechanisms it chose
- depends_on:: [[Raphael Delegation Contract]] — what each worker receives and returns
