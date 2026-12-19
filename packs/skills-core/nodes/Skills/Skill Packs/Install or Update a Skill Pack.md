---
layer: 3
type: procedure
summary: "The packs.py commands that list, install, check and update skill packs, and who may run them"
up: "[[Skill Packs]]"
---

## Content
From the engine's folder, for the owner or the curator:
- `python scripts/packs.py list` shows the packs the engine ships.
- `python scripts/packs.py install <vault> <pack>` writes it, with the packs it requires.
- `python scripts/packs.py status <vault>` says what is installed, edited here, missing or behind.
- `python scripts/packs.py update <vault>` brings installed packs up to date; `--dry-run` only says what it would do.

None of them commits: review the change and commit it. In the container the same commands are `./cortex.sh pack list`, `./cortex.sh pack install <vault> <pack>` and so on.

## Evidence
`scripts/packs.py` and its tests, `scripts/test_packs.py`, in the engine's repository.
