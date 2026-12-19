---
layer: 1
type: domain
summary: "The skills this cortex holds as nodes: their rules, their procedures and the specification of their code"
up: "[[MAP]]"
---

## Synthesis
A skill is knowledge kept here, not a folder of files. Each skill is a subdomain of this one: its synthesis is the part an agent always needs, its concepts are the parts it loads when the work reaches them, and their details hold the steps, the rules and the specification of any code.

To use a skill, read its subdomain note, then only the part the task needs. Code lives beside the notes, in `_attachments/skills/<skill>/`; the note that specifies a file names it and records its hash.

An agent that loads skills from folders gets a copy built from these notes; the notes stay the source.

A skill improves like any other memory: learn the lesson under the part it concerns, and use confirms it. Text that came from a pack stays recognizable, so a newer pack never overwrites what was changed here.
