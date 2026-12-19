---
layer: 2
type: concept
summary: "A skill's code is a file under _attachments/skills, specified by a detail and sealed there by its sha256"
up: "[[Skills]]"
---

## Idea
The detail says what the file does, what it takes, what it returns and which tests prove it. The file itself sits in `_attachments/skills/<skill>/`. Its hash in the detail tells whether the code is still the one that was tested.

## Why it matters
The specification survives the code: a lost or broken script can be written again from its note and proved by the same tests.


## Connections
- depends_on:: [[Skill Nodes]] — the detail that specifies a file is one of the skill's nodes
