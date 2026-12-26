---
layer: 3
type: procedure
summary: "Launch each delegated unit with the plan's call and handoff; what the three kinds of worker are called in a runtime"
up: "[[Raphael Parallel]]"
---

## Content
For each delegated unit of a wave, start one worker with the fields of `call` and with `handoff` as its whole prompt. Start a wave's workers together, so they run side by side.

In Claude Code the tool is `Agent`:

| Worker | How |
|---|---|
| fork | `subagent_type: "fork"`; it keeps the parent's model, and a fork cannot fork |
| fresh, read-only | `subagent_type: "Explore"`, with `model` and `effort` |
| fresh, writer | `subagent_type: "general-purpose"`, with `isolation: "worktree"` when the plan says so |
| separate session | the application's own session tool, by its own rules |

In Antigravity the tool is `invoke_subagent`. A worker's model is fixed in its definition, `~/.gemini/config/agents/<name>.md`, with `name`, `description` and `model` (`inherit`, `flash` or `pro`); no effort can be set. List its `tools` (`read_file`, `edit_file`, `write_file`, `run_command`, `send_message`): without the list a worker could only read a file whose path it already had. Name the agent in `subagent_type`. For a worktree, set its workspace to `branch`.

In another runtime use its closest tool for a fresh worker, with the call's model and effort when it takes them. If it cannot limit a worker to reading, say so in the handoff's CONSTRAINTS. A runtime with no workers does every unit in the parent, in wave order.

Take usage from the runtime's completion notice; when it reports none, leave it out.

## Evidence
`call_for` in `scripts/plan.py` writes these names. Antigravity's missing tools were seen in a trial on 2026-12-25.


## Connections
- depends_on:: [[Raphael Planner]] — the plan it launches
