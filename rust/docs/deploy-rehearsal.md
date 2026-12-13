# Deploying the Rust hub in place of the Python one: rehearsal, gaps, rollback

Branch `rust/deploy`. Nothing here touched production: no Coolify, no cortex.madleak.com, no remote, no real token. Every
run below was on a throwaway copy of a Claude Cortex vault (remote removed, `sync_enabled` false, a made-up bearer token,
a dummy push token) in the session's scratchpad, on high local ports, Docker Desktop 29.10.1 (docker was available: these are
real container runs, not bare binaries).

## 1. What was added

| File | What it is |
|---|---|
| `Dockerfile.rust` (+ `Dockerfile.rust.dockerignore`) | Multi-stage: `rust:1-bookworm` builds `cortex` and `cortex-mcp` (`cargo build --release --locked`), the runtime is `python:3.13-slim` (same base as `Dockerfile`) + git, curl, openssl + the engine folders (`template-vault skills examples installers whats-new scripts`) + the two binaries. Same `HOME=/tmp`, `/vaults` owned by 1000:1000, `USER 1000:1000`, same `ENTRYPOINT`+`CMD` contract (the CMD is the Python image's own, accepted unchanged). |
| `rust/docker/entrypoint.sh` | Reads the Python hub's command line (`--address --domain --mcp --local-http --public-port --lan-port --host-root ...`, whether from the image CMD or compose's `command`) and the env (`CORTEX_LAN_NAMES`, `CORTEX_LAN_ADDRESS`, `CORTEX_TRUSTED_PROXIES`, `CORTEX_OWNER`, git identity) and runs `cortex-mcp serve`. One Coolify/compose setting set serves both images. |
| `compose.rust.yaml` | Overlay: `docker compose -f compose.yaml -f compose.rust.yaml up -d --build`. Same ports, volumes, env, `read_only`, tmpfs, caps, user; only the image changes (hub, vaults, cli, test, bench all use it, because the image still carries the Python scripts they run). |
| `rust/tools/deploy_smoke.py`, `rust/tools/deploy_compat.py` | The smoke and the forward/back compatibility drivers used below. |
| `.dockerignore` | `rust` added: the Python image does not copy it, the build context just stops shipping 37 MB of it. |

Contract, side by side:

| | Python image | Rust image |
|---|---|---|
| Ports | 8443 (this machine, plain HTTP with `--local-http`), 9443 (LAN, HTTPS by its own CA; only with a LAN address), 8080/9080 redirects, 5353/5354 udp DNS | 8443 **or** 9443, plain HTTP, one listener (below) |
| `/vaults`, hub data | `/vaults`, `/vaults/.cortex-hub` | same |
| User | 1000:1000 | 1000:1000 |
| Healthcheck | TCP connect 127.0.0.1:8443 | TCP connect to 8443 or 9443, whichever answers |
| Env | `CORTEX_OWNER CORTEX_GIT_* CORTEX_LAN_ADDRESS CORTEX_LAN_HOST CORTEX_LAN_DOMAIN CORTEX_LAN_NAMES CORTEX_TRUSTED_PROXIES CORTEX_STRATA CORTEX_STRATA_KEY CORTEX_UPDATE_* CORTEX_ALERT_WEBHOOK CORTEX_PUSH_TOKEN_FILE` | same variables, read by the Rust hub (`CORTEX_ALERT_WEBHOOK` implemented in this branch) |
| Size | 319 MB | 362 MB (`cortex-mcp` 12 MB, `cortex` 8 MB; the base image dominates, see gap 14) |

Listener choice (entrypoint): LAN names (`CORTEX_LAN_NAMES` / `--lan-name`) or a LAN address set -> LAN scope on
`--lan-port` (9443) behind the access key with https links (`--lan --public-https`, a proxy terminates TLS); otherwise this
machine's scope on 8443 bound on 0.0.0.0.

## 2. Code changes in the hub (each under 50 lines)

1. `--container` and `--public-port N` on `cortex-mcp serve`: bind `--host 0.0.0.0` without `--lan` inside Docker (the Host allow-list still applies, as in Python); links carry the published port (compose's 8790), not the container's 8443.
2. What's-new threads are opened on start, as `hub_whatsnew.publish` does (`cortex_hub::whatsnew::publish` existed, tested, but the binary never called it). Verified: both engines log `whats-new: opened 20 threads (2.27.0 to 2.38.2)`.
3. `CORTEX_ALERT_WEBHOOK`: every alert is POSTed as JSON in the background (max 4 in flight, 5 s, via `curl`), as `hub_oauth.alert`.
4. `host_system` reads `ID=` of `/etc/os-release` (debian, ubuntu...) like `brain_core.host_system`; Rust answered "linux", which changed recall output (`WINDOWS ONLY, not this debian`). Found by the smoke diff.
5. The MCP `credit`/`finish` path rewrites the hot memory (`generated/hot.md`, `state/hot.jsonl`) as `brain.py credit` does; it said "not rewritten here yet". Found by comparing the two vaults' last commit.
6. `_brain/state/rust-snapshot.rkyv` is added to the clone's `.git/info/exclude` when written. Before this, the hub's own commit swept a 1.9 MB binary into the vault's history (a vault's `.gitignore` is the Python engine's and does not know it). Local to the clone: both engines read the vault as before, nothing in `.gitignore` changes.

## 3. Rehearsal evidence

Setup (all paths in the session scratchpad `rehearsal/`):

```
docker build -f Dockerfile.rust -t cortex-hub-rust:dev .          # rust:1-bookworm -> python:3.13-slim, 362 MB
docker build -t cortex-hub-py:rehearsal .                         # the Python image of the same tree, 319 MB
docker compose -p rh-rs --env-file rs.env -f compose.yaml -f compose.rust.yaml up -d --no-build
docker compose -p rh-py --env-file py.env -f compose.yaml up -d --no-build
```

(`rs.env`/`py.env`: `CORTEX_VAULTS=<temp copy>`, `CORTEX_PORT=18791|18792`, `CORTEX_PUSH_TOKEN_HOST=<empty dummy file>`,
`CORTEX_CLAUDE_PROJECTS=<empty dir>`, `CORTEX_UPDATE_CHECK=0`.) Both containers reached `healthy`; the Rust hub logs
`cortex-mcp: serving claude on http://0.0.0.0:8443/mcp/<vault>`.

### 3.1 Smoke, same copy, both engines (`rust/tools/deploy_smoke.py`)

Requests: panel `/` (title, CSRF meta), `/api/vaults /api/bridges /api/forum /api/review /api/approvals /api/me /login /manifest.webmanifest /sw.js /icon.svg /health`; MCP `initialize`, `tools/list`, a wrong bearer (401), `brief`, `ask`, `forum list`; `cortex_curate create` refused with a request id -> `POST /api/approvals/decide` -> repeated with `approval=` (note written) -> `finish` with a learning (committed); forum post, reply, thread, `forum read` over MCP; review.

```
python rust/tools/deploy_smoke.py --port 18791 --token-file bearer.txt --tag t > full-rs.json
python rust/tools/deploy_smoke.py --port 18792 --token-file bearer.txt --tag t > full-py.json
diff full-py.json full-rs.json
```

Result on a fresh copy each: identical transcript (status codes, headers that matter, JSON bodies, MCP text) except the git
short hash in the `finish` text; before fixes 4 and 5 the diff was exactly "system debian vs linux" and "3 files vs 4 files in
the commit". After them the two commits have the same author, message and file list
(`learning: Rehearsal learning t`: the note, `_brain/generated/hot.md`, `_brain/state/hot.jsonl`, `_brain/state/tokens_read.json`).
`GET /health` is `404` on both (the hub has none: Docker's healthcheck is TCP).

### 3.2 Compose, bare services, tools

`docker compose -f compose.yaml -f compose.rust.yaml config` renders (ports, volumes, `read_only`, `tmpfs`, `cap_drop`, user 1000:1000, the python `command` untouched). The `vaults` init service (`scripts/vaults_init.sh`) ran and exited 0 in the Rust stack; `docker compose --profile tools run --rm cli list` printed `claude   engine v2.38.2   token`. In the image: Python's stdio bridge works (`python3 /opt/cortex/scripts/cortex_mcp.py --vault /v` answers `tools/list`), `cortex lint` and `brain.py lint` both print `0 errors · 0 warnings · 487 nodes`, `cortex migrate --dry-run` and `brain.py migrate --dry-run` both `schema 3: up to date`, `cortex prepush` and `brain.py prepush` give the same text and exit 0 for a non-forge URL.

### 3.3 Proxy shape (what Coolify gives: LAN names + trusted proxy)

`lan.yaml` overlay: `CORTEX_LAN_NAMES=cortex.example.test`, `CORTEX_TRUSTED_PROXIES=172.16.0.0/12,192.168.0.0/16,10.0.0.0/8`,
`CORTEX_LAN_ADDRESS=192.168.77.5`, `CORTEX_LAN_HOST=rehearsal`, 9443 published on 127.0.0.1:19443, the vault marked `lan` in
`scopes.json`, requests carrying `Host: cortex.example.test` and `X-Forwarded-For`. The Rust container logged
`cortex-mcp: serving claude on http://0.0.0.0:9443/mcp/<vault>` and went `healthy`; sign-in with `access.key`, panel, forum,
invites, OAuth registration, MCP curate/approve/finish all worked (section 4).

## 4. Forward and back compatibility (Rust, Python, Rust on one folder)

One hub-data folder and one vault, images switched with `docker compose up -d --force-recreate` on the same bind mount;
`deploy_compat.py write TAG` signs in with the access key, posts a forum thread, makes an invitation (`users.json`),
registers an OAuth client (`oauth.json`), asks for a graph write, approves it (`approvals.json`), repeats it, and `finish`es a
learning (git commit); every run also checks that everything written by every earlier tag is still there.

```
sh lan.sh rs vaults-fb2 write r1   # Rust (r1, r2: before the vault was marked lan, only forum/users/oauth succeeded)
sh lan.sh rs vaults-fb2 write r3   # Rust:   curate asked, approved, finish committed 4b82021
sh lan.sh py vaults-fb2 write p1   # Python: sees r1 r2 r3 in forum and invites, bearer works, OAuth clients r1..r3 reach the consent page (200)
sh lan.sh py vaults-fb2 write p2   # Python (p2: finish refused as a near-duplicate learning, a content error, not a compat one)
sh lan.sh py vaults-fb2 write p3   # Python: finish committed 43707c0
sh lan.sh rs vaults-fb2 write r4   # Rust:   sees p1 p2 p3 r1..r3 everywhere, finish committed f963cc8
```

Last output (Rust, after Python): `forum has` p1 p2 p3 r1 r2 r3 r4 all `true`; `invites have` all `true`; `oauth clients known`
all 200 (consent page); `bearer works (brief)`; `data files` access.key approvals.json forum.json oauth.json scopes.json tls
users.json. Then `brain.py lint` (Python) and `cortex lint` (Rust) on the resulting vault: `0 errors · 0 warnings · 487 nodes`
both; `brain.py doctor` reports only the missing sibling vaults of the copy. Git history: commits by the hub identity from both
engines interleaved, `git ls-files | grep -c rkyv` = 0.

Per file (written by the hub, `/vaults/.cortex-hub/` unless stated):

| File | Python | Rust | Both ways |
|---|---|---|---|
| `approvals.json` | yes | yes | yes: each engine ran its own ask/approve/repeat on the shared file after the other had written to it. A request left pending by one engine and decided on the other was not tried |
| `forum.json` | yes | yes | yes (threads and replies of both visible to both; whats-new threads keyed `whats-new:<v>` so neither reopens them) |
| `users.json` (people, invitations, sessions), `oauth.json` (clients, grants), `scopes.json`, `access.key` | yes | yes | yes (golden-tested formats; invitations and OAuth clients made by one are read by the other) |
| `bridges.json`, `combined*.json`, `progress.json`, `*-state.json` (`rem`, `sync`, `update`), `alerts.jsonl` | yes | yes | formats ported from the Python modules and golden-tested; not exercised end to end here (no model server, no remote, no alerts) |
| `review/` (Review-view store) | yes | yes | the review GET/apply routes answered identically (empty store); a populated store was not exercised |
| `tls/` (CA, `ca.key`, `hub.key`, `names.json`) | yes | **no** | Rust ignores it and leaves it in place; going back to Python reuses the same CA, so devices keep trusting it |
| `<vault>/_brain/state/mcp.token` | yes | yes | the same file; the same bearer worked in r3, p1 to p3 and r4 |
| vault notes, git history, `_brain/state/{usage,hot}.jsonl`, `tokens_read.json`, `sessions/`, `generated/hot.md` | yes | yes | yes (same bytes in the same commits, 3.1) |
| `_brain/state/*.pickle`, `cache.json`, `generated/*` | rebuilt by Python | Python-only | harmless: Rust ignores them, Python rebuilds on its next read |
| `_brain/state/rust-snapshot.rkyv` | no | yes | local cache, excluded from git by the clone's `.git/info/exclude`; Python ignores it; safe to delete |

Not tested for compatibility: a vault committed by a Rust image **before** fix 6 (none exist in production: Rust has never run
there) and the review store with pending items.

## 5. Gaps: what the Python image does that the Rust one does not (yet)

Based on `scripts/cortex_hub.py` `main()` and the Rust sources, not on guesses. "Fixed" ones are section 2.

| # | Python image | Rust image |
|---|---|---|
| 1 | **TLS and the local CA** (`hub_tls`: CA, host certificate, HTTPS on the LAN listener 9443, `/ca.crt`, `--tls-dir`). | Not ported by design: plain HTTP, a proxy terminates TLS. `/ca.crt` is served only if a CA folder exists (never created). **Coolify/NPM must forward to the port with scheme http, not https** (the Python 9443 is HTTPS): see runbook step 3. `compose.lan.yaml` / `compose.trusted.yaml` (own HTTPS, `https://cortex.local`) are Python-only. |
| 2 | **Two listeners** at once: 8443 (this machine, no key) + 9443 (LAN, key). | One. LAN names / LAN address -> only 9443 (LAN scope); otherwise only 8443. In Coolify mode nothing is lost (the proxy reaches 9443); the key-less 8443 is not available beside it. |
| 3 | **DNS** (`hub_dns`, `--dns-port`, `--lan-dns-port`: `*.cortex.local`, `*.<host>.cortex.home`). | Not ported; the flags are accepted and ignored. Only matters for compose.trusted / compose.lan. |
| 4 | **Redirect listeners** (`--redirect-port`, `--lan-redirect-port`: HTTP -> HTTPS). | Not ported (accepted, ignored). |
| 5 | `--host-root` (the vault root as the agents' machine writes it, used in the connect prompt: `host_path`). | Not ported (accepted, ignored): the Rust connect prompt says the vault lives in the container. A Windows host path never appears in prompts. |
| 6 | **Resident engine** (`cortex_mcp.RESIDENT`, `CORTEX_SCAN_SECONDS`). | Not applicable: the engine is native. `CORTEX_SCAN_SECONDS` ignored. |
| 7 | **MCP over stdio** (`cortex_mcp.py --vault`, also `docker exec -i cortex-hub-1 ...` and the owner's stdio process). | No stdio mode in the Rust binary (HTTP only). **Still available in the image** through the shipped Python scripts (verified `tools/list`), because the vaults carry their own `brain.py`. A Rust-only runtime image would lose it. |
| 8 | `brain.py migrate --dir` (hidden, tests: another migrations folder). | Not in `cortex migrate` (the three migrations are compiled in; `migrate`/`--dry-run`/`--commit` match). Harmless unless a fourth Python migration is added to `template-vault/_brain/scripts/migrations/`: **then the Rust `migrate` must be extended first** (the hub's start-up migrate also runs the vault's own `brain.py migrate` through Python, so the image still migrates). |
| 9 | `prepush` without `curl`: Python uses its own HTTP client. | `cortex prepush` and the update check shell out to `curl`; the image installs it. Do not drop `curl` from the image. |
| 10 | HTTPS model server for REM (`CORTEX_STRATA=https://...`). | `rem.rs` speaks only `http://` (a TLS URL is refused with "only http:// model servers are spoken to"); the default `http://host.docker.internal:8080` works. The REM, sync, ideas, new-vault, import-memory, review-apply and engine-upgrade paths still run the vault's/engine's **Python** (`python3` + `brain.py`, `new_vault.py`, `review_apply.py`, `upgrade_engine.py`), so the runtime image must keep Python and `/opt/cortex` (`CORTEX_ENGINE`). |
| 11 | Entrypoint **upgrade on start** (`upgrade_engines`, `migrate_vaults`), tokens (`ensure_token`), whats-new, schedulers (REM, sync), update poke. | All present (`cortex_mcp::update::upgrade_all` with `--engine /opt/cortex`, `ensure_tokens`, whats-new after fix 2, `start_schedulers`). The update poke runs on `brief`. Not exercised here because the copy was already at the engine version and has no remote or model server. |
| 12 | `cortex_cli.py` / `./cortex.sh` (list, new, token, rem, invite...) and `vaults_init.sh`. | Not reimplemented: they run from the same image (python scripts shipped) and worked (`cli list`, `vaults` service). |
| 13 | `bench_calls.py` / `run_tests.py` services (`test`, `bench`). | Run unchanged in the Rust image (they test the Python engine). |
| 14 | A smaller image. | 362 MB vs 319 MB: it needs `python3`, git, curl (gap 10). A distroless/Debian-only image would need the Python paths above ported first. |
| 15 | `docker compose` file `compose.lan.yaml`'s `CORTEX_LAN_ADDRESS` *with* its own HTTPS. | With a LAN address the Rust hub serves LAN scope in plain HTTP and writes **https** links (`--public-https`): correct behind a proxy, wrong for direct browsers. |
| 16 | `GET /health`. | Neither has it (both `404`). |

Behaviour that was compared and is the same: panel and all `/api/*` routes the smoke touched, MCP `initialize/tools/list/brief/ask/forum/curate/finish`, the approval round trip, forum, review, OAuth discovery/registration/consent page, access-key sign-in, invites, startup upgrade/whats-new, the commit the hub makes. Every route string in `cortex_hub.py` also exists in the Rust sources; exact response parity beyond the paths above is what the golden suites cover (`rust/tools/gen_golden_*.py`).

## 6. Rollback runbook

State: Coolify builds the app from `MadLeak/cortex-engine` with the build pack **Dockerfile** and redeploys on a push to
`main`; `/vaults` is a persistent Coolify volume. Both images use that volume the same way (section 4), so the switch is
the image, not the data.

**Switch to Rust (rehearse it first on a second Coolify app with a copy of the volume):**

1. Merge `Dockerfile.rust`, `rust/docker/`, `rust/` to `main`. The existing app still builds `./Dockerfile` (unchanged apart from `.dockerignore`): this redeploys the same Python image, nothing else.
2. Coolify -> the app -> Configuration -> Build -> **Dockerfile Location**: `/Dockerfile.rust`. Redeploy. (The first build compiles the workspace: several minutes; Coolify keeps the old container up until the new one is healthy.)
3. Proxy (NPM at Janus): the upstream of `cortex.madleak.com` is the container's `9443` (LAN names are set) or `8443`. **The Rust image speaks plain HTTP on that port: set the upstream scheme to `http`** (the Python 9443 was HTTPS). Env, volume, the published port and `CORTEX_LAN_NAMES`/`CORTEX_TRUSTED_PROXIES` stay.
4. Check: `https://cortex.madleak.com/api/vaults` after signing in with the access key, `brief` from one agent, one forum post, `docker logs` shows `cortex-mcp: serving ...`.

**Back to Python in one step:** Coolify -> Dockerfile Location: `/Dockerfile` -> Redeploy (no volume or env change; if step 3 changed the proxy scheme, set it back to `https`). Data compatibility is section 4: everything either engine wrote is read by the other (verified Rust -> Python -> Rust).

If Coolify itself is not reachable: on the host, `docker run` of the previous image with the same volume and env; the previous image is kept by Coolify as the last deployment (Deployments -> Rollback).

What to snapshot before the first switch (cheap, makes the rollback lossless even in the cases not tested here): the volume
(Coolify's nightly backup of Athena covers it, take one by hand), or `tar` of `/vaults/.cortex-hub` and `git bundle` per vault.
Per-file notes (section 4): `tls/` is untouched by Rust; `rust-snapshot.rkyv` and `*.pickle` are caches either engine ignores or rebuilds;
nothing the Rust hub writes needs migrating back.

Do not run both at once on one volume (the hub is the single writer; the OLYMPUS plan already requires the PC's hub to be stopped).

## 7. What is NOT yet equivalent (summary)

Go-live blockers to decide on, in order: gap 1 (proxy upstream scheme must be http) and gap 2 (one listener, so no key-less
8443 next to the LAN one); gap 10 (REM against an HTTPS model server: `CORTEX_STRATA` must be `http://`; the image still needs Python);
gap 8 (a future fourth Python migration needs a Rust port, or the Rust `migrate` will not apply it).
Not blockers for the Coolify deployment: gaps 3 to 7, 9, 12 to 14 and 16.
Not exercised end to end here: REM against a live model server, sync/push to a remote (no remote, no token by design), the daily update check
(`CORTEX_UPDATE_CHECK=0`), alert webhook delivery, populated review store, passkey/WebAuthn sign-in (golden-tested only), the
upgrade of a vault on an older engine (the copy was at the hub's version).

## 8. Reproduce

```
cd <repo root>
docker build -f Dockerfile.rust -t cortex-hub-rust:dev .
docker compose -f compose.yaml -f compose.rust.yaml up -d --no-build        # with CORTEX_VAULTS pointing at a COPY
python rust/tools/deploy_smoke.py --port 8790 --token-file <bearer file> --tag t
python rust/tools/deploy_compat.py --base http://127.0.0.1:19443 --host <proxy name> --data <hub data> --token-file <bearer file> --state s.json write r1
cd rust && cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test --no-fail-fast
```
