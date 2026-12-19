---
layer: 1
type: domain
summary: "Orchestrates complex work: decides when to answer directly, when to split and delegate, and how to prove it done"
up: "[[Skills]]"
skill: raphael
skill_version: 1.3.0
skill_invocation: hidden
skill_description: "Orchestrates complex work inside the current session: splits the request, decides whether to do each part directly or delegate it, runs bounded parallel work and verifies results against acceptance criteria. Load it unasked when a request has several independent parts, needs research that would flood the context, spans several files or systems, or is risky. Skip it for simple questions, small coupled edits and conversation."
---

## Synthesis
Quality is fixed by the request; cost is what is optimized inside it. First pass the gate: one deliverable or tightly coupled edits, low risk and context at hand mean answering directly, with nothing else from this skill.

Otherwise run the pipeline, reading each part only when the work reaches it:

1. **Insight** turns the request into a Blueprint: units, dependencies, acceptance criteria.
2. **Appraisal** picks, unit by unit, the cheapest way to run it that still meets the criteria.
3. **Parallel** orders the units in waves and hands them out under the Delegation Contract.
4. **Validation** checks every criterion against evidence.

Off the critical path, **Adaptation** proposes better routing from measured runs and **Resonance** keeps what the owner says about how to work.

Medium work runs these steps in the head. The scripts are for runs with several units, where a deterministic check pays for itself. Show the owner the work, not the machinery.

Workers come in three kinds: a *fork* inherits the conversation, a *fresh worker* sees only its handoff, a *separate session* owns a long deliverable. Use those the runtime offers; with none, do every unit in the parent, in order.
