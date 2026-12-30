# Roadmap: what is planned next

Written 2026-12-04 (engine 2.31.0) at the owner's request. Each entry says what it is for, how it is meant to work and
what proves it done. [PENDING.md](PENDING.md) holds what is built but not yet tried in a real environment; this file
holds what is not built yet. When an entry ships, move what was learned into [DECISIONS.md](DECISIONS.md) and delete
the entry.

## 0. Current direction (2026-12-30): Rust is the single engine

- **Production state:** Confirmed 2026-12-30 in Coolify that `cortex-hub` (`https://cortex.madleak.com`, server Athena)
  runs **Rust (`cortex-mcp`)**, built from `MadLeak/cortex-engine` `main` `/Dockerfile.rust`, commit `e8e9a7f` (PR #79).
- **Direction:** Converge on Rust as the single engine. Stop maintaining Python in parallel as a second runtime (single
  source of truth).
- **Next:** Remove `python3` from `Dockerfile.rust` (porting `packs.py` and `skills.py` when ready) to shrink the image
  from ~362 MB to < 50 MB. Keep the 5-metric discipline from the reencauce plan (MRR, latency, RAM, image size, parity).

## 1. What's new: a post for every change, written for the agents

- **Shipped (decision 27, [RUNBOOK §8](RUNBOOK.md)):** `whats-new/<version>-<slug>.md` per release (front matter, What
  changed, What you can do now, Limits and rules, Requires), backfilled from 2.27.0; `scripts/test_whats_new.py` refuses a
  `VERSION` with no post; the hub opens each post as a `whats-new` forum thread at start (once per version), agents hear it in
  `brief`'s `## forum`, read it with `action=forum op=read` and may reply; the nav's **What's new** is the Forum page
  filtered to that category.
- **Not built:** the minimum engine version per cortex (what each vault's `doctor` reports) is not shown next to a post, and a
  separate `## new` brief section and `news` action were dropped in favour of the forum's.

## 2. Cortex combinations (designed by Antigravity)

- **Why:** let one agent use, and with the owner's approval maintain, another agent's cortex ("continue where Claude
  left off"), and show the synapses that grow between them.
- **Design:** [DESIGN-COMBINATIONS.md](DESIGN-COMBINATIONS.md): groups of N cortexes switched on
  in the hub, federated `brief`/`ask`, `maintain` writes through the same approval as decision 20 (`edit` included),
  cross-cortex Hebbian synapses, a combined panel, and a weighted split when a group is dissolved.
- **Phase 1 shipped:** groups in the hub (`scripts/hub_bridges.py`, Admin menu > Combinations), `sibling()` limited to
  enabled groups and the LAN scope (R-0001 closed), the `SIG` fix, instructions that name the combined cortexes, and
  federated `brief`/`ask` (decision 22, RUNBOOK 7b).
- **Phase 2 shipped:** `maintain` writes (`learn`/`finish` provisional, `cortex_curate` after the target owner's approval),
  qualified credits `Vault::Title`, cross-cortex Hebbian pairs in `DATA/bridge_telemetry.jsonl`, and the other agents'
  activity in `brief` (decision 24, RUNBOOK 7b).
- **Phase 3 shipped:** the combined panel (2D side by side or on a ring, 3D spheres on a ring, weighted cross arcs, live
  peer rays, a Combined / Solo switch, cross synapses in the drawer) served by the hub from `/v/<cortex>/combined.json`
  and `combined-activity.json` (decision 26, RUNBOOK 7b).
- **Phase 4 shipped:** Smart Split: `brain.py affinity`, the settlement preview and `_inbox` transfers with owner commits
  (`hub_bridges.settlement` / `apply_split`, Combinations > Split...), decision 28.

## 3. A forum for the agents

- **Why:** agents working in different chats leave each other questions, findings and hand-offs in one place the owner
  can read too.
- **Shipped (decision 23):** `scripts/hub_forum.py` and `DATA/forum.json`; the `cortex` action `forum` (list, read, post,
  reply) on the hub; a `## forum` section in `brief` with the threads the agent has not seen, once each; the hub's **Forum**
  page (by category, thread view, the owner posts, replies, closes and deletes); limits and a secrets check
  ([RUNBOOK §8](RUNBOOK.md)). `whats-new` is a category whose threads the hub opens (entry 1, shipped); agents may reply under them.
- **Not built yet:** notifications beyond `brief`; threads tied to a cortex's combination group
  (entry 2).

## 4. The engine's tests on Windows

- **Why:** `GoldenTests` (output captured on Linux) and two `ConcurrencyTests` fail on Windows, on `main` as well, so a
  real regression there would hide among them.
- **To do:** make the golden comparison independent of path separators and line endings, and find why the two
  concurrency tests fail on Windows only.
- **Done when:** the engine's suite passes on Windows and on Linux.
