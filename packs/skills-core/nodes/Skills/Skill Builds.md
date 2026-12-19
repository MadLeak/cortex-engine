---
layer: 2
type: concept
summary: "A skill's notes are written as the folder an agent installs; the folder is a copy, the notes are the source"
up: "[[Skills]]"
---

## Idea
The engine writes a skill as `SKILL.md`, one reference for each on-demand part and the sealed files, in the form each agent reads. The same notes always give the same bytes, and `BUILD.json` in the folder says which notes and files it came from.

## Why it matters
One source serves every agent. A change goes into the notes and the folder is built again, so no agent is left with a hand-edited copy.


## Connections
- depends_on:: [[Skill Nodes]] — the notes it is built from
- depends_on:: [[Skill Artifacts]] — the files it copies
