---
layer: 3
type: procedure
summary: "The skills.py commands that check a skill, build it for an agent, or export a pack with nothing this cortex learned"
up: "[[Skill Builds]]"
---

## Content
From the engine's folder, for the owner or the curator:
- `python scripts/skills.py check <vault> <skill>` checks its notes and hashes and runs its tests. Do it first.
- `python scripts/skills.py build <vault> <skill> --target <target> --out <folder>` writes `<folder>/<skill>/`.
- `python scripts/skills.py export <pack> --target <target> --out <folder>` writes the pack as it ships. Use it to give a skill to someone else: a build carries what this cortex added.

Targets and the folder each agent reads:
- `claude-code`: `~/.claude/skills`
- `codex`: `~/.agents/skills`
- `hermes`: `~/.hermes/skills`
- `antigravity`: `~/.gemini/config/skills`
- `agents-md`: any other agent; paste `AGENTS-section.md` into its instruction file.

`--split` writes each on-demand part as a hidden skill of its own. `--dry-run` only says what it would write.

Provisional notes are left out until use confirms them. A folder changed by hand is never overwritten: bring the change into the notes.

## Evidence
`scripts/skills.py` and its tests, `scripts/test_skills.py`, in the engine's repository.
