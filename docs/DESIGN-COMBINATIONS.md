# Combining N cortexes: federated memory, inter-cortex synapses, and smart split (2026-12)

Status (2026-12-04): **approved; all four phases shipped (2.32.0; phase 2 with decision 24, phase 3 with decision 26, phase 4 with decision 28).**

Three design decisions are settled with the owner:

1. **Groups of N cortexes.** Combinations model groups of two or more vaults (`[V1, V2, ..., VN]`), not rigid pairs.
2. **Maintain parity (Decision 20).** In `mode: maintain`, `learn` (provisional L3) writes directly under the authoring agent's name (subject to `max_provisional`, `_inbox`, and secrets/lint hooks), while `cortex_curate` (any L1–L5 graph mutation) always requires human approval in the Hub's `Review` view.
3. **Two-mode disconnect.** Disabling a combination offers **Quick Pause** (reversible, no node changes, telemetry kept) and **Smart Split** (deterministic synapse/weight affinity settlement with human preview, writing transfers to `_inbox/` so `lint` and vault hierarchy never break).

---

## Goal

Activating a combination group from the Hub lets any member agent (e.g., Antigravity, Claude, Codex) seamlessly query, cite, and optionally maintain partner cortexes in a fresh session with no manual setup or prompt priming. As agents work across vaults, real weighted inter-cortex synapses emerge and appear symmetrically in every member's panel (2D and 3D), giving each agent awareness of what peer agents are reading, crediting, or maintaining.

---

## What exists today and gaps (v2.30.0)

- **Sibling config and federated recall exist, but are inert and broken in `ask`:**
  - `_brain/config.json` has `siblings`, `template-vault/_brain/scripts/brain_core.py:2048-2060` implements `recall --all`, and `scripts/cortex_mcp.py:555-565` implements `vault=<sibling>`.
  - However, `all` defaults to `false`, `server_instructions()` (`scripts/cortex_mcp.py:1157-1176`) does not advertise combined vaults, and there is a parser mismatch: `brain_core.py:2057` emits `{Vault} [L2] ...`, whereas the `SIG` regex in `scripts/cortex_mcp.py:552` expects `[L2] Vault::...`, breaking automatic `read` follow-ups in `ask(all=true)`.
- **Sibling isolation gap (`R-0001`):**
  - `sibling()` in `scripts/cortex_mcp.py:555-565` resolves any adjacent vault folder without checking declared combinations in `_brain/config.json` or `mcp_allows()` LAN scope (see `reports/open/0001-cross-vault-sibling-isolation.md`).
- **No cross-vault writes:**
  - `SIBLING_OK` in `scripts/cortex_mcp.py:67` is read-only (`recall`, `read`, `credit`, `stats`, `session`, `ask`, `health`, `brief`); `learn`, `finish`, and `cortex_curate` accept no target `vault=`.
- **No weighted inter-cortex synapses:**
  - `brain_core.py:3149-3161` supports `external` (`obsidian://`) links and v2.30.0 added intra-vault co-read Hebbian strengthening (`CO_READ = 0.25`, `used = 1.0`), but neither models weighted synapses across vault boundaries.
- **Single-vault panel:**
  - `template-vault/_brain/scripts/panel.html` embeds single-vault `__BRAIN_DATA__` and polls a single `state/activity.js`.

---

## Invariants and hard rules

- **Zero pip dependencies:** Python 3.13 stdlib only inside the single Docker container (`docs/DECISIONS.md`).
- **Deterministic machinery:** No AI in bridging, affinity scoring, transfers, or upgrades.
- **Independent vaults:** Every vault remains an independent Obsidian vault and independent Git repository; never touch `~/Vaults` or vault remotes while developing the engine.
- **Neutral standalone output:** Offline standalone `Panel.html` and uncombined vaults remain byte-identical (golden tests green).
- **Security:** Explicit Hub opt-in only; the LAN listener enforces `mcp_allows()` on every peer vault.

---

## Architecture

### A. Hub Combination Groups (`scripts/hub_bridges.py`, `DATA/bridges.json`)

- **Store schema (`DATA/bridges.json`):**

  ```json
  {
    "id": "br-a1b2",
    "name": "Cortex Engine Work",
    "vaults": ["Claude Cortex", "Antigravity Cortex"],
    "mode": "maintain",
    "enabled": true,
    "created": "2026-12-03T12:00:00",
    "updated": "2026-12-03T12:00:00"
  }
  ```

- **Access control & sync:**
  - Managing groups requires hub admin (`is_owner()`) or `manage` right on all member vaults.
  - On enable/disable, the Hub deterministically syncs `siblings` in each member vault's `_brain/config.json`.
  - `cortex_mcp.sibling()` restricts `vault=` access strictly to peers sharing an enabled combination group and allowed by `mcp_allows()` on the active listener, resolving `R-0001`.

### B. Automatic Agent Discovery & Cross-Vault Operations (`scripts/cortex_mcp.py`)

- **Dynamic `server_instructions(st)`:** When a vault belongs to enabled groups, `initialize` and `server/discover` automatically advertise active peers, their mode (`read` or `maintain`), the cross-vault citation syntax (`[[Peer Vault::Title]]`), and `vault=` usage.
- **Federated-by-default `brief` and `ask`:**
  - When combined groups are active, `brief` and `ask` default `all=True` implicitly across active peers.
  - Fix the `SIG` regex in `cortex_mcp.py` to match sibling recall output so `ask` automatically reads peer bodies when ranked in top picks.
  - `brief` includes a compact `## combined` section summarizing peer `Hot` nodes and recent cross-agent activity/updates so a fresh chat immediately sees what peers worked on.
- **Cross-vault `finish(used=[...])`:** Accepts `Peer Vault::Title` entries in `used`, crediting the peer vault (`by: <agent>`) and recording inter-cortex Hebbian strengthening.
- **Cross-vault maintenance (`mode: maintain`):**
  - `learn` and `finish(learnings=[...])` accept optional `vault=<peer>`: writes directly as `provisional` L3 tagged `by: <agent>`, committed under owner identity, subject to `max_provisional` / `_inbox` and pre-commit hooks.
  - `cortex_curate` accepts optional `vault=<peer>`: every L1–L5 graph write on a peer vault routes through `hub_approvals.Store` (Hub `Review` queue, displayed as `<agent> -> <target vault>`).

### C. Inter-Cortex Hebbian Synapses & Mutual Awareness (`DATA/bridge_telemetry.jsonl`)

- **Cross-vault co-activation log:** Tracks pairs `(vault_a::key_a, vault_b::key_b)` using v2.30.0 rules:
  - `+0.25` (`CO_READ`) when nodes from two combined vaults are read within the same task session.
  - `+1.0` when credited together in `finish`.
  - Exponential decay governed by `half_life_days`.
- **Structural + emergent graph:** Merges emergent Hebbian bridges with explicit `external` (`obsidian://`) links; pairs exceeding `HEBB_THRESHOLD` (`2.9`) can be surfaced by `ideas` as candidate permanent `external` links.
- **Mutual awareness:** Cross-agent events (`by`, `from_vault`, `to_vault`, `e`, `title`) are projected into member activity streams so each agent and panel sees when a peer uses or updates its nodes.

### D. Multi-Cortex Panel Visualization (2D & 3D) (`panel.html` + Hub endpoints)

- **Hub endpoints:**
  - `GET /v/<vault>/combined.json` returns peer vault graphs, weighted inter-cortex synapses (Hebbian + `external`), and cross-agent usage metadata.
  - Combined live activity feed (`GET /v/<vault>/combined-activity.js` or multi-feed polling across member vaults).
- **Offline safety:** `panel.html` activates combined mode only when served from the Hub with an active combination group; standalone offline `Panel.html` stays unchanged.
- **Geometry:**
  - **2 vaults:** Coupled side-by-side hemispheres (current vault on the left, peer on the right).
  - **3+ vaults:** Regular-polygon constellation in 2D SVG and ringed spheres in 3D Canvas.
- **Visual language (Decision 19):**
  - Corpus-callosum Bezier arcs styled with `synRank` / `synLook` (`SYN_WEAK` gray to `SYN_STRONG` amber).
  - Live cross-hemisphere lightning and pulses on cross-vault recall, read, and credit with agent labels.
  - Node drawer sections for **Cross-cortex synapses** and **Used by other agents**.
  - `Display` toolbar toggle for `Combined / Solo` and per-member visibility filters.

### E. Deterministic Disconnect & Smart Split (`scripts/hub_bridges.py`)

Disconnecting or dissolving a group offers two explicit modes:

1. **Mode A — Quick Pause:** Disables the group immediately. Vaults are untouched and `DATA/bridge_telemetry.jsonl` is preserved in pause for future re-enabling.
2. **Mode B — Smart Split (Settlement):** Runs a read-only deterministic affinity pass over every node `n` in each vault `V` with cross-vault activity against each peer `U`:
   - `W_local(n, V)` = local node weight in `V` + sum of internal synapse weights in `V`.
   - `W_ext(n, U)` = sum of inter-cortex synapse weights between `n` and `U` (Hebbian + `external`) + cross-agent usage weight from `U`.
   - **Classification rules:**
     - `keep`: `W_ext < HEBB_THRESHOLD` or `W_ext / (W_local + W_ext) < 0.25` -> stays in `V`.
     - `copy`: high affinity in both `V` and `U` -> stays intact in `V`, writes a transfer note into `U/_inbox/` carrying `origin: V::title`, top synapses into `U`, and a deterministically inferred candidate L2 `up:` from the strongest synapse target in `U`.
     - `migrate`: `W_ext(n, U) > 2 * W_local(n, V)` and `n` is a leaf with no children in `V` -> proposes copy to `U/_inbox/` plus an archive/obsolete proposal in `V/_brain/proposals.md` (never silently deleted).
   - **Human confirmation:** Hub presents an interactive preview table (weights, strongest synapses, per-item checkbox). On confirmation, it writes `_inbox/` transfers, commits as the owner (`commit_paths`), optionally cleans broken `external` links, and disables the group.

---

## Phased delivery plan

1. **Phase 1 — Hub N-cortex groups, isolation (`R-0001`), and federated MCP reads:**
   `scripts/hub_bridges.py`, `DATA/bridges.json`, Hub UI controls, `R-0001` sibling isolation fix, `SIG` regex fix, dynamic `server_instructions`, default-federated `brief`/`ask`, and container tests.
2. **Phase 2 — Cross-vault maintenance and Hebbian inter-cortex telemetry (shipped, decision 24):**
   `vault=` in `learn`/`finish` (provisional) and `cortex_curate` (via `Review` approvals), `DATA/bridge_telemetry.jsonl`, cross-agent summary in `brief`, and tests.
3. **Phase 3 — Multi-cortex panel (2D & 3D) (shipped, decision 26):**
   `/v/<vault>/combined.json` and combined activity stream, coupled hemispheres (2) and constellation (3+), weighted bridge arcs, cross-hemisphere live lightning, `Display` toggle, and UI/golden tests.
4. **Phase 4 — Deterministic Disconnect & Smart Split (shipped, decision 28):**
   Affinity calculator, Hub preview dialog, `_inbox/` settlement with owner commits, and tests.

**Verification gate (every phase):** `docker compose --profile tools build test` and `docker compose --profile tools run --rm test` must pass completely, and uncombined vaults must preserve golden-output neutrality.
