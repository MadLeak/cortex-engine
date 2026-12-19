---
layer: 3
type: procedure
summary: "The flat keys that mark a skill, its parts and its code files, and the note each key belongs on"
up: "[[Skill Nodes]]"
---

## Content
- On the skill's L1: `skill` (its name, lowercase), `skill_version`, `skill_invocation` (`auto`, `hidden` or `user`) and `skill_description` (when to load it).
- On a part, an L2: `skill_load`, either `core` or `on-demand`.
- On the L3 that specifies code: `artifacts`, one line per file with its path under `_attachments/skills/` and its sha256, and `artifact_tests`, the same for its tests.
- `pack`, on any note a pack installed: the pack's name and version.

Lint refuses a key on the wrong layer, a file that is missing and a hash that does not match.

## Evidence
The engine's lint, `skill_errors` in `_brain/scripts/brain_core.py`.
