---
layer: 3
type: procedure
summary: "telemetry.py appends one technical event per unit to a file on this machine, never text from the conversation"
up: "[[Raphael Adaptation]]"
artifacts:
  - _attachments/skills/raphael/scripts/telemetry.py
  - _attachments/skills/raphael/schemas/telemetry-event.schema.json
artifact_tests:
  - _attachments/skills/raphael/tests/test_adaptation.py
---

## Content
**Run** after Validation: `telemetry.py add '<event json>' [--buffer F]`. It fills the time, checks the event and appends one line to `~/.raphael/telemetry.jsonl`.

An event holds the category, size, mechanism, model, effort, first and final status, escalations, retries, tokens, duration and policy version. Tokens and duration the runtime did not report are null. Any other field is refused, so there is no place for conversation text, file content or personal data.

The file stays on the machine. Only a conclusion drawn from it belongs in the cortex, as a learning.

## Evidence
`schemas/telemetry-event.schema.json`; `tests/test_adaptation.py`, class Telemetry.


## Connections
- depends_on:: [[Raphael Blueprint Validator]] — checks each event's schema with it
