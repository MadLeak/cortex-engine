---
layer: 3
type: procedure
summary: "The ordered rules that choose between doing a unit directly, forking the conversation or sending a fresh worker"
up: "[[Raphael Appraisal]]"
---

## Content
Size first: `small` is a few reads, `large` would put tens of thousands of tokens in the parent, `medium` is between. Then the first rule that applies:

1. High risk: direct, in the parent. An open question marked `ask` blocks it.
2. Writes shared with a sibling in flight: run after it, never beside it.
3. Needs the conversation: fork when it is large and the runtime can fork, otherwise direct. Never a fresh worker, which would lose the history.
4. The category is not delegable (coupled edits, complex debugging): direct.
5. Self-contained and large: fresh worker on the category's model; with no model map, on the parent's.
6. Self-contained and medium: fresh worker only when that model is known to be cheaper than the parent's and the owner does not prefer direct work.
7. Small: direct.

A preference only breaks ties: it never overrides risk, shared writes, authorization or a criterion.

## Evidence
`decide` in `scripts/route.py`; `tests/test_route.py` covers each rule.
