---
layer: 3
type: procedure
summary: "policy.py installs an approved routing policy or restores an earlier one, and refuses without a named approver"
up: "[[Raphael Adaptation]]"
artifacts:
  - _attachments/skills/raphael/scripts/policy.py
artifact_tests:
  - _attachments/skills/raphael/tests/test_adaptation.py
---

## Content
**Run:** `policy.py promote <candidate.json> --approved-by NAME`, `policy.py rollback <version> --approved-by NAME`, `policy.py list`; `--policies DIR` for another folder.

The current policy is kept under `policies/history/` before any change, and every change is logged there. Without an approver both commands are refused. The approver is the owner, never the agent.

The policy is a sealed file: after a promotion or a rollback, seal it again so its note records the new hash.

## Evidence
`tests/test_adaptation.py`, class PolicyVersions.


## Connections
- depends_on:: [[Raphael Policy Comparison]] — a promotion starts from its proposal
- related:: [[Regenerate a Skill Artifact]] — how a changed file is sealed
