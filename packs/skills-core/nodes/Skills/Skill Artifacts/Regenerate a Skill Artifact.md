---
layer: 3
type: procedure
summary: "Rewrite a missing or failing script from its specification, prove it with its tests, then seal its new hash"
up: "[[Skill Artifacts]]"
---

## Content
1. Read the detail that names the file, and the details it links to.
2. Run the tests in its `artifact_tests`. If they pass and only the hash differs, find out who changed the file before going on.
3. Write the file again from the specification. Standard library only, no network, no credentials.
4. Never change a test to make the code pass. If a test contradicts the specification, stop and tell the owner.
5. From the engine's folder run `python scripts/packs.py seal <vault> <path>`. It runs the tests and records the new hash only when they pass.
6. Commit the file and its note together.

## Evidence
`scripts/packs.py seal` in the engine's repository; lint refuses a file whose hash differs.
