---
layer: 2
type: concept
summary: "A pack is a skill shipped with the engine: notes and files that can be installed, checked and updated in a cortex"
up: "[[Skills]]"
---

## Idea
The engine's repository holds packs. Installing one writes its notes into the graph and its files into `_attachments/skills/`, and records in `_brain/packs.json` what it installed. A new cortex starts with the packs marked as starters.

## Why it matters
Updates are safe: a note nobody touched is replaced, one that was edited here is kept and the newer text waits in `_inbox` for the curator.


## Connections
- related:: [[Skill Artifacts]] — a pack brings the files as well as the notes
