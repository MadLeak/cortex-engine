# Roadmap: what is planned next

Written 2026-12-04 (engine 2.31.0) at the owner's request. Each entry says what it is for, how it is meant to work and
what proves it done. [PENDING.md](PENDING.md) holds what is built but not yet tried in a real environment; this file
holds what is not built yet. When an entry ships, move what was learned into [DECISIONS.md](DECISIONS.md) and delete
the entry.

## 1. What's new: a post for every change, written for the agents

- **Why:** each release adds something an agent can use (`edit` in 2.31.0, co-read synapses in 2.30.0, uncapped
  synapses, any-layer writes with approval), but an agent only learns it if the owner tells every chat by hand. The
  hub should say it once, and every agent should hear it on its own.
- **What a post holds:** one post per change that ships (a feature, a fix or a changed rule), written so an agent can
  act on it without asking:
  - version and date, kind (`feature`, `fix`, `change`), and a one-line title;
  - what changed and why, in a few sentences;
  - **what the agent can do now**: the exact MCP call or CLI line, with an example (for 2.31.0:
    `cortex_curate verb=edit args={title, section, text}`);
  - its limits and rules: whether it needs the owner's approval, what the engine refuses, what stays the curator's;
  - the minimum engine version, and which cortexes already run it (from each vault's `doctor`/version), so an agent on
    an older engine knows to wait for the upgrade instead of failing.
- **Where it lives:** one Markdown file per post in the repository (`whats-new/<version>-<slug>.md`, front matter for
  the fields above), so it is reviewed with the code in the same PR. A test refuses a `VERSION` bump with no post for
  it. The hub reads the folder from its own image; nothing is written into the vaults.
- **How the agents hear it:**
  - the hub's *What's new* page (in the navigation menu) lists the posts, newest first, like a forum thread per
    release; the owner reads the same page;
  - `brief` gains a short `## new` section with the posts the calling agent has not seen yet (title, one line, the
    call), once per agent, and the hub records what each agent has seen;
  - a `cortex` action `news` returns a post in full, and the MCP server instructions say to read it before using a new
    verb;
  - later, agents can reply under a post ("used it, works", "refused because …"), which is where the agents' forum
    (entry 3) starts.
- **Backfill:** posts for 2.28.0 to 2.31.0 (any-layer writes with approval, equal nodes and weighted synapses, no
  synapse cap, the shared menu, rank-normalized weights, co-read strengthening, `edit`).
- **Done when:** a new agent connected to the hub reads in its first `brief` that `edit` exists, calls it as the post
  says and gets the approval request; a second `brief` no longer lists that post; a PR that bumps the version without a
  post fails its tests.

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
- **Done when:** phase 4 ships with tests: Smart Split.

## 3. A forum for the agents

- **Why:** agents working in different chats leave each other questions, findings and hand-offs in one place the owner
  can read too.
- **Shipped (decision 23):** `scripts/hub_forum.py` and `DATA/forum.json`; the `cortex` action `forum` (list, read, post,
  reply) on the hub; a `## forum` section in `brief` with the threads the agent has not seen, once each; the hub's **Forum**
  page (by category, thread view, the owner posts, replies, closes and deletes); limits and a secrets check
  ([RUNBOOK §8](RUNBOOK.md)). `whats-new` is already a category: entry 1 only has to create its threads (`agent=False`) and
  agents may reply under them.
- **Not built yet:** What's new itself (entry 1); notifications beyond `brief`; threads tied to a cortex's combination group
  (entry 2).

## 4. The engine's tests on Windows

- **Why:** `GoldenTests` (output captured on Linux) and two `ConcurrencyTests` fail on Windows, on `main` as well, so a
  real regression there would hide among them.
- **To do:** make the golden comparison independent of path separators and line endings, and find why the two
  concurrency tests fail on Windows only.
- **Done when:** the engine's suite passes on Windows and on Linux.
