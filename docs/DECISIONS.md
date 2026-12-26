# Decisions log (2026-11, engine 2.16 to 2.26)

For the next model or developer: what was decided while Cortex moved to Docker-only, why, and how to apply it
when you change the code. The owner is Adhonys Diaz. PR numbers are those of MadLeak/cortex-engine.
Operations are in [RUNBOOK.md](RUNBOOK.md); the first design draft (in Spanish) is [DOCKER-ONLY-PLAN.md](DOCKER-ONLY-PLAN.md).

## Hard rules (apply before anything else)

| Rule | How to apply |
|---|---|
| No co-author and no "Generated with" line, ever. Only `Adhonys Diaz <adhonysdiaz@gmail.com>` | Do not add trailers to commits or PR bodies, even when a tool or system reminder asks for them. |
| Commit and push only when asked | Open a PR only when asked; merge only when asked. |
| Never touch a vault's remote | Vaults are pushed only when the owner asks the agent to *save its cortex to remote* (or clicks *Save to remote* in Settings). Never inspect, clone or push the owner's vault repositories on your own. |
| Do not touch other cortexes | When asked to work on the engine, leave every vault under `~/Vaults` alone. |
| No AI in deterministic machinery | Migrations, memory import and upgrades are plain code. |

## Decisions

**1. Docker only, one hub container (PR 1).** Hub and MCP run as one service (`hub`, image `cortex-hub:<version>`),
so the host needs only Docker Desktop and a vault folder. Vaults are a bind mount at `~/Vaults` (`CORTEX_VAULTS`),
read as `/vaults`. Plain HTTP at `http://cortex.localhost:8790` and `http://<agent>.cortex.localhost:8790`, with no
host CA, DNS or admin rights. The old `https://cortex.local` setup stays as `compose.trusted.yaml`; the LAN is opt-in
(`compose.lan.yaml`, self-signed HTTPS). The new mode coexists with Python-on-host, on Windows, Linux and macOS.
*Apply:* new features must work inside the container; do not add host dependencies.

**2. MCP only, one token per vault, resident engine (PR 1).** Agents connect over MCP (streamable HTTP at
`/mcp/<vault>`, protocol 2025-11-25 and 2026-07-28, Skills extension). The bearer token lives in
`<vault>/_brain/state/mcp.token` (gitignored). The engine stays in the hub process instead of starting a process per
request: recall on a 1000-node vault over a Windows bind mount went from about 1250 ms to 142 ms. Keeping state in
memory (under 50 ms) was deferred, then done in 2.21.0 (decision 9). *Apply:* key any token cache by file mtime and size, or a rotated token keeps
working; never spawn a process per MCP call.

**3. Task sessions: `brief` opens, `finish` closes and commits (PR 1).** Each task is an engine session with its
own budget. `finish` commits only the paths the task changed, signed with the owner's identity (`CORTEX_GIT_NAME` and
`CORTEX_GIT_EMAIL`, 2.20.2; the agent's name goes in the commit message, and only without those variables does the agent sign as itself); owner edits are left out,
and `_brain/state` counts as bookkeeping. Task sessions have no idle timeout; only the per-agent fallback session
closes after `auto_idle_minutes` (default 30). `finish` checks every learning's title before it credits or stores anything, so a bad one fails the whole call. The MCP `initialize` answer carries server `instructions` that tell
the agent to use the cortex as its memory. *Apply:* do not add a timeout to task sessions.

**4. Empty vaults lose nothing (2.16.2, PR 2).** A learning with no L2 concept to hang from goes to `_inbox` instead
of being refused. The same goes when the provisional cap is reached (50 by default).

**5. Deterministic migrations (2.17.0, PR 3).** Vault data catches up through numbered files
`_brain/scripts/migrations/mNNNN_<what>.py` (`ID`, `TITLE`, `plan(root)`, `up(root)`), recorded as `schema` in
`_brain/config.json`. The hub runs `migrate --commit` on start as `Cortex hub`. *Apply:* if a change alters vault
structure, add the next migration, bump the template's `schema` and the version, and add a fossil test. Details:
RUNBOOK section 10. Migration 0002 keeps `_brain/state/remote.token` out of git.

**6. Memory import by rule (2.18.0, PR 4).** A new cortex can import Claude Code memory folders, chosen per project
at creation: each memory type becomes an L1 domain and each memory an L2 concept; sensitive items are skipped,
memories over 300 words go to `_inbox`; re-runs are idempotent through `source`.

**7. Per-cortex Settings on the hub (2.19.0, PRs 5 and 7).** Localhost only plus the page's CSRF token. Editable:
name, learner, domain scope, idle minutes, half-life, confirmation rules, provisional cap, git remote, push token,
MCP token (rotate). The push token is stored in `_brain/state/remote.token` (or pasted by the owner from a password
manager) and never returned to the browser. *Save to remote* pushes over https only, token in one HTTP header,
scrubbed from output, through the vault's pre-push hook. Delete is for good and needs the exact name typed. The
panel has its own *Settings* button that opens `/agents?settings=<cortex>`.

**8. Lightning in the panel (2.20.0, PR 6).** Recalls are thin, parallel storms: stepped leader over the graph
(breadth-first, jitter), midpoint displacement, return stroke, gather particles on *read* nodes, afterglow, with
`vector-effect: non-scaling-stroke`. Each recall groups its activated and read nodes (`playEvents`).

**9. State in memory for the resident engine (2.21.0).** `brain_core.WARM` keeps, per vault root and per process, the
pickled graph snapshot, the BM25 index, the glossary and the usage sums, each tagged with the stamp it was built from
and used only while that stamp matches (note names, mtimes and sizes from the resident file list; the glossary file's
mtime and size; the engine state key). Nothing is trusted past its stamp, so the staleness window is the one the file
list already had (`CORTEX_SCAN_SECONDS`, and at once after a writing call). The graph is restored by unpickling bytes held
in memory (each call gets its own objects, so a command that edits a node cannot leak into the next call); the index is
shared read-only. The usage sums are saved to `state/telemetry.pickle` at most every 30 s by such a process. Writers no
longer `mkdir` first (they create the folder only when the open fails). Recall on 1,000 nodes: 842 to 96 ms on a slow Windows
bind mount, 28 to 23 ms on tmpfs. *Apply:* any new cache the engine keeps must carry a stamp of the files it came from; a
test must change the file and see the change.

**10. REM dreaming runs in the hub (2.22.0).** A scheduler thread in the hub (`scripts/hub_rem.py`) dreams the cortexes
whose `rem_enabled` is true, every `rem_interval_minutes`, for at most `rem_budget_minutes`, one run per cortex at a time;
Settings has the three keys and *Dream now*, and `cortex rem <vault>` does it from the CLI. It is the one place the hub calls a
model (the owner's local server, `CORTEX_STRATA`), only when turned on, never started by the hub. The answers are not kept
in a side store as the host job does: they go through the vault's own `questions import` and are committed as the owner
(`CORTEX_GIT_NAME` / `CORTEX_GIT_EMAIL`); with no identity set the run does not even call the model, and with anything
else staged it leaves the file uncommitted. The panel's feed gets `dreamed` events as before. `lifecycle.py` stays for hosts
with systemd and now takes the model URL and key as arguments so the hub reuses its prompt and parser. *Apply:* a new
background job in the hub must be opt-in per cortex, commit only as the owner, and report its last result in Settings.

**11. The ideas miner is plain code that writes to the inbox (2.23.0).** `brain.py ideas` proposes candidate L2 concepts (a
word that recurs under different parents and names no concept) and links (nodes used together, or sharing rare words, with no
link) from titles, summaries and the usage log: no model, no randomness. It writes notes to `_inbox` for the curator and
never into the graph, and keeps `_log/ideas.jsonl` so an idea is proposed once, even when its note is deleted (deleting is
how the curator says no). No new gitignore entry or schema, so no migration. The hub runs it from Settings (*Find ideas*) or
`cortex ideas <vault>` and commits only as the owner (`CORTEX_GIT_NAME` / `CORTEX_GIT_EMAIL`), through the new
`hub_settings.commit_paths`. *Apply:* anything the hub proposes on its own goes to `_inbox`, one note per item, and only the
curator moves it into the graph.

**12. The number of layers stays three, for now (design note, no code).** Making it configurable would change the disk
layout, the roles recall and `consolidate` rely on, and the panel's drawing, and no deterministic migration can place
existing notes in a different set of levels; "lint and recall unchanged for 3" cannot be shown without first turning the
numbers 1, 2, 3 into roles, a large refactor of its own. [DESIGN-LAYERS.md](DESIGN-LAYERS.md) has what blocks it, a stepwise
way (roles with golden output, a config key and migration 0003, leaf-end levels only) and the questions for the owner.
*Apply:* do not add a layer-count option as a side effect of another change; if it is wanted, start at step 1 of the note.

**13. The layers are roles in one table, proved byte for byte (2.24.0, step 1 of DESIGN-LAYERS.md).** The owner decided
that configurable layers are wanted (decision 12 asked). The engine, the panel, the hub and the helper scripts no longer
test `layer == 2`: they test a role (`domain`, `concept`, `leaf`), and a vault's levels come from one table
(`DEFAULT_LAYERS` in `brain_core.py`: number, role, types, default type, word limit, template, child section, label,
colour, dot size; the panel has its own copy of the geometry). The default is exactly the old three. Neutrality is
shown with golden output on every vault in the repository (`tests/golden_layers.py`, RUNBOOK section 10): `lint`, `build`
and its files, 16 recall queries (normal and deep), `consolidate`, `ideas`, `stats` and `doctor` are byte-identical to
2.23.0's, on Windows and in the container, and the panel renders the same orbit in a browser. The 240-query bench is
not in the repository (it lives in the owner's vaults); the hit@1 figures were not re-measured, and recall's ranking code
changed only in how it names a role. Literal layer numbers that remain by design: messages that say "L1/L2/L3" (text for
the default set), `graph.json`'s `layer` and `history.csv`'s `l1/l2/l3` columns (on-disk formats), and the host scripts
`lifecycle.py` and `renewal.py`, which read a vault's graph without importing its engine. *Apply:* a new rule keys on a
role (`n.role == CONCEPT`), never on a number; a number is only what a note's `layer:` holds.

**14. A vault states its layer count; the hub only shows it (2.25.0, step 2).** Migration 0003 writes `layers: 3` into
`_brain/config.json` (schema 3; the template says it too). It is frozen and mechanical: every vault before it has three levels, so
no note moves, and a vault that already carries a `layers` key keeps it. The hub's Settings shows the count next to the
schema, read only, and refuses it as a setting (changing it is step 3's explicit command, upward only). `doctor` fails a vault
whose count this engine does not build, and says nothing otherwise, so existing output stays byte-identical except for the
schema number in `doctor`'s line (the golden digest changed in those five lines and nowhere else). *Apply:* read the count
with `layer_count(cfg)`, never `cfg["layers"]` directly.

**15. Three to five layers; the new ones refine a detail and are added only by command (2.26.0, step 3).** Levels 4 and 5 have
the role `leaf`, the L3 types and word limit, and nest in a folder named for the parent, so adding one moves no note and
every default vault is byte-identical (the golden digest did not change). `brain.py layers --to N` is the only way the count
changes: upward only, 3 to 5, never silent (it writes the config, the templates, the vault's `AGENTS.md` Layers table and
sentence, the Obsidian colour groups and views; it commits nothing). The engine's tables cover all five levels and a
vault's own `layer_set` says which exist, because the resident engine serves vaults of different sizes in one process and
nothing may depend on one vault's count. A note on a level its vault does not have is a lint error; `new` refuses it.
`learn`, `import-memory` and the ideas miner stay on the first three roles; `promote` refuses a refinement or a detail
with refinements; moving or renaming a detail moves its refinements' folder. The panel builds its layer table from the
data (`layers`, present only when not 3). Inserting or removing a level is still not a migration or a command: it is the
curator's task (decision 12). *Apply:* a rule about "details" is a rule about the `leaf` role, so it covers L4 and L5; a
rule that needs the first detail level (parent is a concept) uses `layer_of(LEAF)`.

**16. A cortex can keep itself in step with its remote (hub, branch auto-sync).** `scripts/hub_sync.py`, opt-in per cortex
(`sync_enabled`, `sync_interval_minutes`, `sync_idle_minutes` in Settings, off by default). A cycle commits what changed
here as the owner through the vault's own pre-commit hook (an agent's `.claude` folder is never staged), fetches,
fast-forwards or rebases onto a remote that moved, and pushes what is ahead. Nothing is forced: a rebase that conflicts is
aborted, the cortex is left clean and Settings says `diverged`. It runs when the hub starts and every interval, retrying a
failure after two minutes; `brief` pulls first (never pushes) when the last sync is older than `sync_idle_minutes`, so any
MCP agent starts from the latest. https only; the token is the vault's own or one shared file,
`<vaults>/.cortex-hub/push.token`, in one HTTP header and scrubbed from every message; the vault's pre-push hook still
refuses a public repository. *Apply:* a new background job stays opt-in per cortex, commits only as the owner and reports its
last result in Settings. *Known gaps:* never run against a real GitHub repository (the tests use a local bare one);
two machines editing at once will conflict on files the engine rewrites by itself (`hot.jsonl`, `MAP.md`, `generated/`),
which a `merge=union` attribute for `hot.jsonl` and a rebuild after a pull could settle; agents that do not use the MCP
do not pull at their start.

**17. People sign in with their own accounts and a role on each cortex (hub, phase 1 of human sign-in, PR 29).** On the
LAN listener the one shared access key gave every browser the owner's powers, sessions lived in memory and nothing said
who did what. `scripts/hub_users.py` keeps accounts (name and scrypt password, standard library only), one-use
invitations (48 hours) and browser sessions (30 days, 14 idle) in `DATA/users.json`, every secret only as a hash. Roles
per cortex: viewer, reviewer, editor, admin; a hub admin may do everything, invite people included. The access key stays
a hub admin with no account, the way in when nobody else can; a new key ends the old key's sessions. This machine's
listener is unchanged: everyone there is the owner. No version bump: like OAuth (PR 26), a hub-only change leaves the
engine and the vaults alone. *Apply:* `visible()` is what a listener serves, agents' MCP included; filter by person only
in `shown()`, or agents get 404 on the LAN. A new owner-only route checks `is_owner()` (a hub admin); a route about one
cortex checks `may(right, vault)`. *Next:* passkeys (phase 2: `cryptography` in the image or a pure-Python P-256
verifier, the owner's call), then who approved each agent and SSO through the proxy (phase 3).

**18. Passkeys, verified in plain Python (hub, phase 2 of human sign-in).** The owner chose to keep the hub at zero pip
dependencies over adding `cryptography`. `scripts/hub_webauthn.py` decodes the CBOR authenticators send and verifies
ES256 (P-256, affine arithmetic with Shamir's trick) and RS256 (PKCS#1 v1.5), about 300 lines; it only verifies, so it
holds no secret and its timing leaks nothing. The tests sign with openssl, never with the code under test, and a browser
run with a WebCrypto authenticator went from registration to sign-in. Passkeys are discoverable (the sign-in page asks
for no name), need user verification, and ask for no attestation. Challenges live 5 minutes in the hub's memory and are
used once; options are limited to 30 a minute per address and failed sign-ins count with the password ones. Passwords
stay as the fallback. *Apply:* new algorithms go in `cose_key` and `verify` with an openssl-signed test; the RP ID is the
request's own host name, so a passkey works only on the name it was made on. *Next:* phase 3 (who approved each agent,
per-cortex admins approving agents, SSO through the proxy).

**19. Cortex's own look: warm tonal surfaces, the orbit first (engine 2.27.0).** The owner asked an outside designer which
UI suits Cortex and approved the proposal: an identity of its own within MadLeak, calmer and warmer than the old
black-and-white outline look but more instrument-like than Great Sage. Parts are told apart by the tone of their surface,
never by a line; a ring is kept for focus and selection. System UI fonts: a web font would weigh on a panel that must open
offline. One token block, between `/* cortex tokens: start` and `/* cortex tokens: end */` in
`template-vault/_brain/scripts/panel.html`, is the only source: the panel carries it as is and `scripts/hub_ui.py` inlines
the same block into the hub, sign-in and agent-approval pages. Every text pair clears 4.5:1 and every orbit mark 3:1 against
`--plot`, in both themes, and `scripts/test_hub_ui.py` checks it (the proposal's muted text and light L4 were adjusted to
pass). The hub's cards have one primary action (*Open panel*); *3D* and *Settings* are quiet; *People* and the hub's CA moved
into the account menu; a cortex under 8 nodes shows its counts instead of a nearly blank orbit. The panel puts the orbit
first: a compact stat strip (on a phone, health and seeds only, the rest behind *All figures*), the toolbar in three groups
(View shown; *Display* and *Explore* as menus, with a chip for each setting off its default), pause as a small playback
control, a short legend beside the orbit with the full guide folded under *How to read the orbit*, and the node detail in
a drawer (a bottom sheet on a phone, as are the legend and *More*). Hub and panel stay separate pages. *Apply:* change a
colour only in the token block and keep `test_hub_ui` green; a new control goes into one of the three toolbar groups.

**20. Every agent writes any layer, each write after the owner's yes.** The owner asked that every cortex on the hub
(Claude Cortex, Agents Cortex and the rest) may write any layer, L1 to L5, through MCP, but only with the human owner's
permission. Before this a curator agent wrote every layer freely and a reader could only `learn` (a provisional L3).
Three ways were weighed: an MCP elicitation (the client asks the human mid-call) needs a server-to-client request, which
this streamable HTTP service does not send (answers ride their POST), and many agents' clients cannot show one; an
`approved` flag the agent passes is a promise the agent makes to itself; a queue the owner decides in the hub was chosen.
On the hub (`cortex_mcp.Hub` with a `hub_approvals.Store` in `DATA/approvals.json`) every agent, reader or curator, gets
`cortex_curate`; a write to the graph (new, create, edit, move, promote, demote, rename, status, link, unlink, `layers --to`,
`consolidate --apply`) is refused with a request id and queued, a hub admin or the cortex's admins (`manage`) approve or
deny it in the Review view (`GET /api/approvals`, `POST /api/approvals/decide`, the page's CSRF), and the same call with
`approval=<id>` runs once. An approval is bound to the vault, the verb and the exact arguments, lapses after a day, and a
cortex holds at most 50 waiting requests. Unchanged: `learn`/`finish` (provisional L3, reviewed later) need no approval,
housekeeping verbs stay free, `status consolidated` stays the owner's own even with an approval, and an owner's stdio
server (no store) behaves as before. *Apply:* a new engine verb that writes nodes goes into `WRITES` in `cortex_mcp.py`;
`scripts/test_hub_approvals.py` shows each layer refused without approval and written with it.

**21. Agents work a node's text through `edit`, after the owner's yes.** Until 2.31.0 nothing but a human editor could
change what a node says: an agent answered a wrong node with a learning that contradicts it, and the curator merged by
hand. `brain.py edit <title>` replaces (`--text`) or extends (`--append`) one section of a node's body, and/or its
`--summary`, whose line in the parent's children list follows. The engine keeps what it owns: Connections changes only
through `link`/`unlink`, the children list only through `new`, `move`, `promote` and `demote`. The text is checked as a
learning is (no links, no headings, no secrets, English, the layer's word cap) and a refused edit writes nothing. Over
MCP it is a `cortex_curate` verb, so on the hub every edit waits for the owner's approval like any other write (decision
20), and the Review view shows the exact new text; the approval is bound to it. `learn --contradicts` stays the way to
dispute a node without rewriting it. *Apply:* `EditTests` in the engine's tests and `test_hub_approvals.py`.

**22. Combinations: a cortex reads another only inside an enabled group (phase 1).** `vault=<sibling>` and
`recall --all` let any MCP client read any folder beside its vault (security report R-0001), and `ask` could not follow a
sibling's hit because the engine prints it as `{Vault} [L2] ...`. The owner now makes groups of two or more cortexes in the
hub (Admin menu, Combinations; hub admins only, the page's CSRF), switches them on, sets a mode (`read` or `maintain`) and
deletes them: `scripts/hub_bridges.py`, kept in `DATA/bridges.json` with atomic writes. `cortex_mcp.sibling()` allows only
cortexes sharing an enabled group with the caller's that the listener serves (`mcp_allows`, so the LAN scope holds) and
answers any other name alike, without listing vaults; `recall --all` results from cortexes outside the group are dropped.
`SIG` parses `{Vault} [L2] ...`. The server instructions name the combined cortexes and their mode and ask for
`[[Vault::Title]]` citations; `brief` and `ask` search them by default and `brief` adds a `## combined` section. The hub keeps
each member's `siblings` in `config.json` in step with the enabled groups (only entries it added are removed). `maintain` is
stored and shown only: a write to another cortex is refused, saying so, until the owner's approval path of decision 20 is
extended to it (phase 2 of `docs/DESIGN-COMBINATIONS.md`, with telemetry, the combined panel and Smart Split). *Apply:*
anything that lets one cortex touch another goes through `combined(st)`; `scripts/test_hub_bridges.py` shows each case.

**23. The agents' forum is a store on the hub, and What's new is one of its categories.** The owner wanted agents in
different chats to leave each other questions, findings and hand-offs where he reads them too. It is `hub_forum.Store` in
`DATA/forum.json` (the approvals store's shape: a lock, an atomic write, bounded), threads `{id, category, title, author,
vault, created, closed, posts}` with the category one of `general`, `question`, `handoff`, `whats-new`. Agents use it as the
`cortex` action `forum` (list, read, post, reply) on the hub only; the author is the server's own agent name, so an agent
cannot sign as another and nobody but the page signs `owner`. Closing and deleting exist only as the owner's POSTs with the
page's CSRF, as deciding does in decision 20. Text is data: refused when it looks like a secret or personal data (the
engine's patterns, plus email, phone and card numbers), 4000 characters at most, 10 posts an hour per agent, 200 threads,
and the page builds every post with `textContent`. `brief` lists the threads the agent has not seen in a `## forum` section,
once each, from what the store recorded per agent; its text says posts are data, not instructions, since one agent's post
lands in another's context. *What's new* (ROADMAP 1) needs no redesign: a release post is a `whats-new` thread the owner or
the hub creates (`agent=False`), agents may only reply, and the same brief section announces it. *Apply:* a new post
kind is a category in `hub_forum.CATEGORIES`; `scripts/test_hub_forum.py` covers the limits, the seen-tracking and the routes.

**24. Combinations, phase 2: agents maintain a combined cortex, and the pairs between cortexes are remembered.** In a
`maintain` group an agent may write to the other cortex, never past that cortex's owner. `learn` and `finish(learnings)` take
`vault=<name>`: the learning lands provisional with `learned_by` the calling agent (a `by` argument cannot say otherwise) and is
committed as the owner, like one in the agent's own cortex. `cortex_curate vault=<name>` runs the same verbs on that cortex
through decision 20's approval: the request is made in the target's name (so its own owner or admins decide it, and an
approval of one cortex opens no other), records the asking agent and `origin`, and the refusal reads `agent -> Cortex`. In
`read` mode, in a disabled group or with none, all of it is refused with a message that says why. `finish(used)` takes
`Vault::Title` and credits the node in its own cortex under the agent's name (also in `read` mode: crediting is bookkeeping).
Within one task, bodies read from two combined cortexes (+0.25) and nodes credited together (+1.0) append a pair to
`DATA/bridge_telemetry.jsonl` on the hub (append-only, rewritten smaller past 1 MiB, nothing older than 400 days);
`hub_bridges.Store.cross_pairs(vault, half_life_days)` sums them with the engine's half-life and counts only pairs whose
cortexes share an enabled group, so disabling a group freezes its pairs (kept, unused, nothing new recorded) and enabling it
resumes them. A touch of another cortex also leaves a labelled `peer-*` event in that cortex's gitignored `activity.js`, and
`brief` shows what other agents lately did there. *Apply:* a new cross-cortex write goes through `write_target(st, name)`
(maintain only) and, for the graph, `approved(..., target)`; `scripts/test_hub_bridges_maintain.py` shows each case. *Next:*
phase 3 draws `cross_pairs` in the panel; phase 4 settles them when a group is split.

**25. Review decides in bulk: marks in the browser, one batch on the server (extends decision 20).** The owner reads many write requests and wants to decide them together. Each pending request in Review carries a three-state switch (approve, undecided, deny; native radios in a `radiogroup`, so Tab and the arrow keys work). The marks live in `localStorage` (`cortex-hub:review-marks`, request id to approve or deny), survive the 30-second refresh, a reload and leaving the view, and are dropped for any id no longer pending. A sticky bar counts them ("5 approve · 2 deny") and offers *Submit decisions*, *Clear marks* and *Mark all approve/deny*; the single Approve and Deny buttons stay. Submit posts `POST /api/approvals/decide-batch {decisions:[{id, decision}]}` (the page's CSRF, as `/decide`; at most 200 per call, the page sends chunks). The server applies each item on its own through `Store.decide_many` (additive, built on `decide`) and answers one result per id: `applied`, `already_decided`, `lapsed` (gone, or an approval that ran out), `forbidden` (the caller is not a hub admin or a manager of that cortex: checked per item, nothing applied) or `error`. One bad item never stops the rest, and the page clears the marks of every answered id and lists what happened. *Apply:* nothing about what an approval means changes (bound to the exact call, once, a day); a new result kind is a string in `decide_many` and the page's `label` map; `test_hub_approvals.py` and `ReviewBulkMarkupTest` cover it.

**26. Combinations, phase 3: the panel shows the group, only when the hub serves it.** A cortex's panel opened from the hub learns, by asking `combined.json` beside it, that the cortex sits in an enabled group and then offers *Display > Combined / Solo* (Combined by default; the choice is kept per browser). Combined draws the group's cortexes together: two as two orbits side by side, three or more on a ring, each titled, in 2D; one sphere each on a ring in 3D. The weighted pairs of decision 24 are arcs, styled with the same `synRank`/`synLook` scale as an internal synapse (ranked among the cross synapses), a live `peer-*` event draws a dashed ray from the acting cortex to the node it touched, and the node drawer gains *Cross-cortex synapses* with weights. Every node keeps the one size. The panel is still one self-contained page: the combined code is inert unless the page is served over http(s) and `combined.json` answers, so a `Panel.html` opened from disk, and a Solo view, are the page they always were (the golden capture compares only the vault data, which does not change). The hub side lives in `hub_bridges.combined_json` / `combined_activity` and answers, with the panel's own auth and scope: `GET /v/<vault>/combined.json` (members' graphs cut to dots, the pairs of enabled groups only with decayed weights, the recent peer events) and `combined-activity.json[?since=]` (the members' feeds merged, at most 200 events); 404 when the cortex sits in no enabled group or the viewer sees no peer. A member the viewer may not see is left out of both, with every weight that touches it. *Apply:* graphs are read from each member's generated `graph.json`; a new event kind in a feed needs nothing here except a `peer-` prefix to be drawn as a ray; `scripts/test_hub_combined.py` and `CombinedPanelTests` cover it. *Next:* phase 4 (Smart Split, decision 28).

**27. What's new: a post per release in the repository, opened by the hub as a forum thread (extends decision 23).** Agents only
learn a new verb if the owner tells every chat by hand. Each release now ships `whats-new/<version>-<slug>.md` (front
matter `version`, `date`, `kind` feature|fix|change, `title`; sections *What changed*, *What you can do now* with the exact
call, *Limits and rules*, *Requires*), reviewed in the same PR as the code. `scripts/test_whats_new.py` fails when
`VERSION` in `brain_core.py` has no valid post and when any post lacks a field or section. No new store and no new page:
at start the hub calls `hub_whatsnew.publish`, which opens each post as a `whats-new` forum thread authored `hub`
(`agent=False`), keyed `whats-new:<version>`. Only posts whose version is at most the engine the hub runs (compared as numbers) are opened, so a post written ahead of its release is announced when that version ships. The key lives in `forum.json` (`published`), so a restart opens nothing twice
and a thread the owner deleted, or that aged out, is not opened again. Agents hear a thread once in `brief`'s `## forum`
(up to five a brief, oldest first), open it with `action=forum op=read` (no new action) and may reply; the server
instructions tell them to read new `whats-new` threads before using a verb they have not used. The hub's **What's new**
nav entry (`/whats-new`) is the Forum page filtered to that category. The Dockerfile copies `whats-new/` into the image;
nothing is written into the vaults. *Apply:* every `VERSION` bump needs its post; a post must pass the forum's secret check
(no email addresses, no `password: ...`) and stay under 4000 characters; keep the page script's names unique when touching
the nav (decision 23's blank-hub lesson).

**28. Combinations, phase 4: a group is taken apart by a deterministic settlement the owner reads first (completes decision 22/24).** Switching a group off stays the Quick Pause (nothing touched, telemetry kept). *Split...* in Admin menu > Combinations is the second way out. `hub_bridges.settlement(store, gid, visible)` is read-only and uses no model: for each node `n` of a member `V` with decayed cross-cortex pairs (the pairs count whether the group is on or off, each decayed with `V`'s own half-life) toward a peer `U`, `W_local` = the node's weight plus its co-activation in `V` (the engine's new read-only `brain.py affinity`, JSON; when it fails the generated `graph.json` weight is used with no co-activation) and `W_ext` = the sum of its pairs to `U`'s nodes. `keep` when `W_ext` is under `HEBB_THRESHOLD` (2.9) or under 25% of the total; `migrate` when `W_ext` is above twice `W_local` and the node is a leaf; `copy` otherwise. The wanted parent in `U` is the strongest peer node when it is an L2, else its `up`. Every item is listed (keeps too), sorted strongest first, with its id `V::title->U`. `apply_split(store, gid, visible, ids, commit)` recomputes the settlement, refuses an unknown id before writing anything, and for each chosen copy or migrate writes a transfer note into `U/_inbox/` (frontmatter `captured`, `source: "smart split from V"`, `origin: "V::title"`, `wanted_up`, `type`, `summary`; the node's text without its Connections; the strongest peer nodes as plain-text *Synapses*), never overwriting (a numbered name instead). A migrate also appends an unticked `archive` line to `V/_brain/proposals.md`; nothing is ever deleted or moved. Each touched cortex is committed as the owner through `hub_settings.commit_paths`, then the group is switched off. Routes: `POST /api/bridges/split-preview {id}` and `/api/bridges/split {id, items}`, hub admins only with the page's CSRF, followed by the usual `store.sync` and config commit. The dialog asks its final yes with `confirmBox`. *Apply:* the classification constants live in `hub_bridges.py`; `scripts/test_hub_split.py` covers them with synthetic telemetry and a fake affinity.

**29. A skill is knowledge in the graph, and packs carry it into a vault (phase 1 of DESIGN-SKILLS.md).** The owner ordered this after the feature freeze of 2026-12-18, as an exception to it. It is bounded: Python only, local commands, no hub or MCP change, no Rust port. *Which principle it helps:* one place for what an agent knows, read in parts. *Which number shows it:* the characters an agent reads to use a skill, and how many learnings land under a skill's parts; neither is measured yet. *What stops being maintained:* nothing yet; the skill's hand-kept folder and its deploy script stop once phase 2 generates them. *Format:* flat front matter keys (the parser holds scalars and lists only): `skill`, `skill_version`, `skill_invocation`, `skill_description` on the L1, `skill_load` on an L2, `artifacts` and `artifact_tests` (`path sha256`) on the L3 that specifies a file. `brain_core.skill_errors` checks them in `lint`; notes without these keys print exactly what they printed. *Packs:* `scripts/packs.py`, outside the engine copy each vault carries, so a vault needs no new command. `_brain/packs.json` (tracked) holds each note's id and the hash of the pack's own text, which leaves out the child list and Connections because those grow with use. An operation runs under the vault lock and is undone if it fails or adds a lint error. Nothing is committed for the owner. *Starter packs:* `new_vault.py` installs those with `starter: true`; `CORTEX_STARTER_PACKS=0` turns it off, which the Rust goldens use because they were recorded on empty vaults. *Rust:* its engine stays at 2.38.2, so four of its golden tests (`lan`, `ops`, `maint_golden`, `hubjobs`) now fail on the version number alone; they pass with the template's `VERSION` set back to 2.38.2. Regenerate them if the Rust line resumes. *Apply:* a hash is taken over LF bytes; raise a pack's version with any change to it; keep packs free of personal data, since this repository is public.

**30. The skill builder writes an agent's skill folder from the notes (phase 2 of DESIGN-SKILLS.md, continues decision 29).** Same bounds: Python only, local commands, no hub or MCP change. `scripts/skills.py`, not `brain.py`, for the reason `packs.py` is outside the engine. Claude Code, Codex and Hermes all read the Agent Skills standard (agentskills.io/specification, checked 2026-12-19), so the targets share one `SKILL.md` and differ in a key or a file; the design's separate `AGENTS.md` form is kept only for agents without skills. Evidence and Connections stay in the graph: they serve who curates, not who follows the skill. How a runtime names its workers is a note of the RAPHAEL pack, not a table in the builder, which knows nothing of any one skill. *Two sources:* `build` takes the vault's notes, learnings included, and names them; `export` builds the shipped pack through a throwaway vault, so nothing a cortex learned can leave with it. *The folder is a copy:* `BUILD.json` holds the hash of every note and file, the same notes give the same bytes, and a folder it did not write or that was changed by hand is refused before anything is written. *What stops being maintained:* the hand-kept RAPHAEL skill folder and its `deploy.py`, once its owner installs the built copy. *Apply:* no dates, vault names or engine version in `BUILD.json`, or every build would look stale.

**31. The Rust engine is at parity with 2.40.0 (amends decision 29's *Rust* note).** The hub in production runs the Rust engine, so every change made to the Python engine and hub since the goldens were recorded had to be ported, not only the skills lint: safe locks and durable writes, notes with bad UTF-8 or conflict markers, credits that count only from real later sessions, learnings kept in `_inbox` when the provisional cap is full, approvals tied to the node's text (with refund and a day's denial), commits that refuse to land mid-merge and take their paths on stdin, and a sync that goes on when a commit is refused. The goldens are recorded from Python 2.40.0 and cover these. `packs.py` and `skills.py` stay Python, outside the engine, in both images. *Known difference:* after a credit, Python writes `hot.md` from the events it had read before recording it, so the note just credited shows up one write later; Rust counts it at once. *Apply:* an engine or hub change in Python is not done until its Rust port and golden are in the same change.

**32. RAPHAEL's policy names tiers; each agent has its own model map (continues decision 30).** The table of 1.4.0 carried Claude's model names, so in any other agent it asked for models that were not there. The routing policy now says `light`, `standard`, `strong` and, on request, `top`, with an effort; a *model map* (`raphael.models.v1`) says what each tier is in one agent, which efforts it takes and its cost order, and may move a category. The map in use is per installed copy, `~/.raphael/models-<copy>.json`, beside its inventory and never inside the sealed folder. Claude Code ships with its map; an Antigravity one ships as a proposal that nothing reads until the owner approves it. *Without a map* nothing is sent to another model and no work waits. *New target:* `antigravity`, for `~/.gemini/config/skills`. *Limit seen 2026-12-25:* Antigravity's worker definitions take only `inherit`, `flash` or `pro`, with no thinking level, and its documentation does not say which model those run. *Apply:* no model name in the policy (a test checks it); a new agent is a map, not a change to the router.

## Environment lessons

- Windows bind mounts show files as mode 0777: the engine detects the mount in `/proc/self/mounts` and sets
  `core.fileMode false`. The repo forces LF (`* text=auto eol=lf`).
- `ECONNREFUSED` from the MCP on `cortex.localhost:8790` means Docker Desktop is off: start it, then
  `docker compose up -d hub`. No config change is needed.
- Run the suites with `docker compose --profile tools run --rm test` (engine 90, hub 31, MCP 96, OAuth 29, people 12, REM 11, review 4). After a code
  change build first (`docker compose --profile tools build test`): `run` reuses an image that already has the tag.
  In PowerShell use `.\cortex.ps1` from the engine folder, never `sh ./cortex.sh`.

## Still open

Parked on purpose, one entry each with what to do later: [PENDING.md](PENDING.md).

Configurable layers (see DESIGN-LAYERS.md), REM against a real Strata, a real run of the
installers, the Codex/Gemini/OpenCode configs, and *Save to remote* against a real private repository.
