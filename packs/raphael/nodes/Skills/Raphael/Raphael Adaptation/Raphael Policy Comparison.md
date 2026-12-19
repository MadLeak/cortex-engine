---
layer: 3
type: procedure
summary: "metrics.py summarizes telemetry and propose.py compares a candidate with the baseline under limits fixed beforehand"
up: "[[Raphael Adaptation]]"
artifacts:
  - _attachments/skills/raphael/scripts/metrics.py
  - _attachments/skills/raphael/scripts/propose.py
artifact_tests:
  - _attachments/skills/raphael/tests/test_adaptation.py
---

## Content
**Summarize:** `metrics.py <events.jsonl> [--by category|mechanism|model]` gives pass, escalation and retry rates, tokens per verified unit, and latency. Token and correction figures over unknown values are unknown.

**Compare:** `propose.py <baseline.jsonl> <candidate.jsonl> --category C --tolerance T --min-n N --hypothesis "..."`

Fix the tolerance and the minimum sample before looking at results. The decision is:
- `insufficient_evidence` when either side has too few events, or its tokens are unknown;
- `reject` when the candidate's quality (the lower bound of its 95% Wilson interval) is under the baseline's rate minus the tolerance, or nothing is saved;
- `promote_candidate` otherwise.

It prints a proposal and changes nothing.

## Evidence
`tests/test_adaptation.py`, classes Metrics and Proposals.


## Connections
- depends_on:: [[Raphael Telemetry]] — reads its events
