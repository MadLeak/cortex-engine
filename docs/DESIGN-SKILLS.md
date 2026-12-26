# Skills as cortex knowledge: the Skills region, skill packs and the skill builder (2026-12)

Status (2026-12-18): **approved by the owner; phases 1 and 2 are built** (engines 2.39.0 and 2.40.0, decisions 29 and 30). Phases 3 to 5 are not. The Rust
engine checks skill notes in `lint` as Python does (decision 31). Defaults taken for the open questions below until the owner says
otherwise: the region is `Skills`, and RAPHAEL is in every new cortex's starter pack.

**What phase 1 built differently from the text below.** Where they disagree, this list is right:

- The keys are flat, because the front matter holds scalars and lists only: `skill`, `skill_version`, `skill_invocation` and
  `skill_description` on the L1; `skill_load` on an L2; `artifacts` and `artifact_tests` on an L3, one `path sha256` per line.
- A part is an ordinary title, unique in the vault, so RAPHAEL's are prefixed: *Raphael Insight*, not *Insight*.
- Packs are handled by `scripts/packs.py` (`list`, `install`, `status`, `update`, `seal`), not by `brain.py`. `seal` came
  forward from phase 2, since without it a changed script could never pass `lint` again.
- `pack.json` holds no hashes; the installer computes them and records them in the vault's `_brain/packs.json`. A pack is a
  starter when its own `pack.json` says so.
- RAPHAEL's pack has ten scripts and leaves out `feedback.py` and `deploy.py`.

**What phase 2 built differently:**

- The commands are `scripts/skills.py list`, `check`, `build` and `export`. `export` is new: it builds a shipped pack with no
  vault involved, to give a skill away.
- Codex gets a skill folder, since it reads the same standard; the `AGENTS.md` form is the `agents-md` target.
- `BUILD.json` holds the notes' and files' hashes, without the vault's commit, which changes with every unrelated note.
- The map from neutral worker names to a runtime's own is a note of the pack, *Raphael Launching Workers*.

Settled with the owner:

1. **A skill is knowledge in the cortex, not a folder of files.** Its purpose, rules, procedures and the specification of
   any code it needs are nodes of the graph. The files an agent installs (`SKILL.md`, references, scripts) are generated
   from those nodes.
2. **Option C for code.** A node holds a script's specification and its test cases; the script itself is a versioned
   attachment of the vault, referenced from the node by path and sha256. The builder copies it; when it is missing or its
   tests fail, an agent regenerates it from the specification and the engine seals the new hash.
3. **RAPHAEL is the first skill** and ships in the starter pack of every new cortex.

---

## Goal

Every cortex is born with a **Skills** region. An agent reads a skill the same way it reads any memory (`brief`, `ask`,
budgeted bodies), improves it the same way (`learn` under the skill's concepts, curated and confirmed by use), and any
agent connected to the cortex can install the current skill, generated deterministically from the graph, in its own
format (Claude Code, Codex, Hermes, a plain `AGENTS.md`).

## The Skills region

```
Skills/                                  L1 domain: what skills this cortex holds, how to build and install them
  Raphael/Raphael.md                     L1 subdomain: one skill. Synthesis = the gate and the pipeline (≤250 words)
  Raphael/Insight.md                     L2 concept: one part of the skill (a sub-skill)
  Raphael/Insight/Units and Acceptance.md   L3 procedure, rule or decision
  Raphael/Appraisal/Route Script.md      L3 type: procedure with an artifact (the script's spec)
```

- **One L1 subdomain per skill.** Its synthesis is the skill's always-loaded core (for RAPHAEL: the gate, the pipeline
  table, precedence). Its branches are the parts.
- **One L2 concept per part.** For RAPHAEL: Gate, Insight, Appraisal, Parallel, Validation, Adaptation, Resonance,
  Delegation Contract. Each part can be built as its own sub-skill.
- **L3 details** hold the procedure steps, rules, decisions and script specifications, within the 300-word limit; a
  long reference is split into several details.
- Everything stays English, has no secrets or personal data, and passes `lint` like any other node.

### Frontmatter added for skills

| Where | Key | Meaning |
|---|---|---|
| skill L1 | `skill: {name, description, invocation, version}` | `invocation`: `auto` (the model loads it), `hidden` (never listed to the user), `user` (slash command only) |
| part L2 | `part: {name, load}` | `load`: `core` (inside SKILL.md) or `on-demand` (a reference or a sub-skill) |
| L3 with code | `artifact: {path, sha256, tests}` | `path` and `tests` under `_attachments/skills/<skill>/`; `sha256` of the sealed file |
| any node from a pack | `pack: <name>@<version>` | provenance; lets an update tell pack text from local edits |

`lint` learns these keys: an `artifact` path must exist under `_attachments/skills/`, its sha256 must match, and a
`skill` block is allowed only on an L1 under `Skills`.

### What is built from the graph, and what is not

Only nodes with status `seed` or above enter a build. A `provisional` learning under a skill is read by agents like any
memory but is not shipped until use confirms it; this keeps an unverified lesson from reaching every installed copy.

## Skill packs

A pack is a skill as files in the engine repository, ready to be installed into any vault:

```
packs/raphael/
  pack.json            name, version, engine minimum, every file with its sha256
  nodes/Skills/...     the L1/L2/L3 notes, laid out as expected_path places them
  attachments/...      scripts, schemas, tests → _attachments/skills/raphael/
```

- **Starter pack.** `new_vault.py` installs the packs listed in `starter_packs` (default `["skills-core", "raphael"]`;
  `skills-core` is the `Skills` L1 and the procedures of this design: build, check, seal, regenerate).
- **Existing vaults.** `brain.py pack install <name>` (owner or curator only; the engine never touches a vault on its own,
  hard rule). `brain.py pack status` lists installed packs and drift.
- **Updates without losing local knowledge.** `pack update <name>` replaces a pack node only when its body still matches
  the hash the pack installed; a node changed locally gets the new text as an `_inbox` conflict for the curator. Learnings
  added under the skill are never touched.

## The skill builder

Deterministic, plain code (hard rule: no AI in machinery).

| Command | Does |
|---|---|
| `brain.py skill list` | skills in the region, version, parts, artifact state |
| `brain.py skill build <name> --target claude-code\|codex\|hermes\|antigravity\|agents-md --out DIR [--split]` | writes `SKILL.md` from the L1 (frontmatter from `skill:`, body from the synthesis and the `core` parts), one `references/<part>.md` per `on-demand` part from its L3 details, the artifacts after checking their sha256, and a `BUILD.json` (vault commit, node ids, hashes). `--split` writes each on-demand part as its own hidden sub-skill `<name>-<part>/SKILL.md` instead of a reference |
| `brain.py skill check <name>` | every artifact present, hash matching, its tests passing; prints `PASS` or the list of artifacts to regenerate |
| `brain.py skill seal <name> <artifact>` | after an agent rewrote an artifact from its specification and its tests pass, records the new sha256 in the node (an `artifact:` commit) |

**Regenerating code is an agent procedure, not engine code.** `skills-core` holds it as an L3 procedure: read the
specification node, write the script, run its tests, `skill seal`. The engine only checks and seals.

**Targets** differ only in the wrapper: Claude Code gets `SKILL.md` frontmatter (`user-invocable`, `description`),
Codex and generic agents an `AGENTS.md` section that points at the references, Hermes `$HERMES_HOME/skills/<slug>/`.
Agent-specific mechanisms (Claude's `Agent` tool with `fork`, worktree isolation) are named neutrally in the nodes (fork,
fresh worker, separate session) and mapped per target in the builder.

## Serving and installing

- **Over MCP.** The Skills extension today serves the curator skills of `skills/` to the curator only. It also serves
  each vault's built skills (`skill://raphael/...`), built on demand from the vault, to every role that can read that
  vault. A connected agent always sees the cortex's current skill.
- **Locally.** `wire_agent.py --skills` builds and installs the vault's skills into the agent's own skills folder, with
  the `BUILD.json` so a later run can tell whether the copy is stale.

## RAPHAEL as the first pack

Source: the RAPHAEL v1.0.0 skill (SKILL.md, six references, schemas, policies, eleven scripts, 95 tests), refactored on
the way in:

- **No vault writes from scripts.** `feedback.py` and `telemetry.py` wrote into `<vault>/_sources/RAPHAEL-OPS`; in the pack,
  RESONANCE preferences are `learn`ed as L3 details under *Resonance* in the serving agent's own cortex, telemetry stays
  in a machine-local buffer, and ADAPTATION proposals go to `_inbox` for the owner.
- **Memory through the cortex tools only** (`finish`/`learn`), never another agent's cortex, as before.
- **Nothing personal or host-specific.** The hand-written runtime inventory becomes a script that observes the runtime;
  private routes (an owner's Codex or Hermes workers) live as the owner's own nodes, not in the pack.
- **Deploy script dropped.** `scripts/deploy.py` and its manifest are replaced by `skill build` + `BUILD.json`.
- Policy and preference JSON files become artifacts with their own specification nodes.

## Engines

The Python engine (`brain_core.py`) gets `pack` and `skill` first; the Rust engine (`cortex-cli`, `cortex-index`,
`cortex-mcp`) follows to parity with golden fixtures, as for every command. `new_vault` output changes (the starter pack),
so `rust/fixtures/golden/hubjobs.json` is regenerated in the same change.

## Phases

1. **Format and pack.** Frontmatter keys and `lint`; `packs/skills-core` and `packs/raphael` (nodes, attachments, tests);
   `pack install/status/update`; `starter_packs` in `new_vault.py`. Done when a new vault holds the region, `lint` is
   clean, and RAPHAEL's tests pass from `_attachments`.
2. **Builder.** `skill list/build/check/seal`, targets, `--split`. Done when the built RAPHAEL for Claude Code is
   equivalent to v1.0.0 minus the removed Cortex writes, and the 95 tests pass on the built copy.
3. **Serving.** MCP Skills extension for every role, `wire_agent.py --skills`. Done when an agent connected to the hub
   lists and reads `skill://raphael/SKILL.md`.
4. **Rust parity.** Done for `lint` (decision 31); packs and the builder are Python scripts both images carry.
5. **Any skill.** `skill import <folder>` turns an existing skill folder into a draft subtree in `_inbox` for the curator.

Each phase ships with its `VERSION` bump, `whats-new` post, `DECISIONS.md` entry and tests, as RUNBOOK §8 requires.

## Open questions for the owner

1. Region name: `Skills` (proposed), or `Tools`.
2. Is RAPHAEL in the starter pack of **every** new cortex, or opt-in at install?
3. Installing the pack into the existing cortexes (Claude, Agents, Antigravity, Great Sage) after phase 1: owner's
   command, one vault at a time.
