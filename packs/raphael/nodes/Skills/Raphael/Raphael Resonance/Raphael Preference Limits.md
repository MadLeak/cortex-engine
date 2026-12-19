---
layer: 3
type: decision
summary: "A preference only breaks ties; it never weakens safety, authorization or an acceptance criterion"
up: "[[Raphael Resonance]]"
---

## Content
- A preference chooses between options the rules already allow. Risk, shared writes, authorization and acceptance always win.
- It belongs to this owner and this agent: it never enters the general policy by itself. Adaptation may test it as a hypothesis.
- It is never written to another agent's cortex.
- In a scripted run, pass the router `{"when.prefer_direct": 1}` when the owner prefers direct work. Zero or less leaves the rules as they are.

## Evidence
`tests/test_route.py`: a preference moves a medium unit and cannot move a high-risk one.


## Connections
- related:: [[Raphael Mechanism Rules]] — where a preference may break a tie
