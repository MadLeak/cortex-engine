# F0 spikes: MCP, snapshot, BM25

Three throwaway research crates, each standalone (own `Cargo.toml` with an empty `[workspace]`, own `target/`), so
none is part of the `rust/` workspace. Measured on Windows 11, rustc 1.100.1 (`rust-toolchain.toml` says stable; every
crate below needs 1.81 to 1.88), release profile defaults (no LTO, no strip), warm OS file cache, one developer laptop.
Numbers are indicative, not a benchmark suite. Crate facts (downloads, stars) were read from crates.io and GitHub on
2026-12-12.

Common setup (Git Bash):

```bash
export PATH="$PATH:/c/Users/AdhonysDiaz/.cargo/bin"
cd rust
SP=$(mktemp -d)                                  # never ~/Vaults
python tools/gen_bench_vault.py 1000 $SP/v1000   # also: 5000 $SP/v5000
```

| Decision | |
|---|---|
| CRS-14 MCP | **`rmcp` 3.x** for the Rust hub. `mcpkit-axum` works but is a one-maintainer, 7-star project that stops at protocol 2025-11-25. |
| CRS-13 snapshot | **`rkyv` 0.8 + `memmap2`**, validated `access` on load. **Not `bincode`**: 3.0.0 is a tombstone, 2.x is archived. Invalidate on a stat fingerprint, confirm by content only when it differs. |
| CRS-12 BM25 | **Keep our own index** (`cortex_index::bm25` + `score`). Do not adopt `tantivy`. |

---

## 1. CRS-14: MCP server over Streamable HTTP (`spikes/mcp`)

Goal: `initialize` + `tools/list` (one tool `ping`) at `/mcp/<vault>`, per-vault bearer token, with `rmcp` and with
`mcpkit-axum`, driven by a raw HTTP client.

### Decision

Use **`rmcp` 3.x** (the official `modelcontextprotocol/rust-sdk`). Both libraries pass the full handshake, so this is
decided on maintenance and protocol coverage, not on whether it works:

* `rmcp`: 3.13.0 released 2026-12-09, 63.5M downloads (37.4M in the last 90 days), 4,219 stars, pushed daily, official
  SDK. Speaks 2024-11-05 through 2025-11-25 **and** 2026-07-28 (stateless, no `initialize`, per-request `_meta`); the
  Python hub already speaks 2026-07-28 (`cortex_mcp.py`), so a Rust hub that cannot would regress.
* `mcpkit-axum`: 0.7.0 released 2026-07-27, 1,884 downloads, 7 stars, one org. Negotiates only up to 2025-11-25
  (`2026-07-28` returns HTTP 400 "not supported"). Smaller binary, but a risky dependency for the surface the agents
  depend on.

Fallback worth remembering: the Python MCP is "standard library only, no SDK", JSON replies only. A hand-rolled axum
handler for `initialize` / `tools/list` / `tools/call` / `ping` is a few hundred lines and removes the dependency
question entirely. Not built here.

### Numbers

| | `rmcp` 3.13.0 | `mcpkit-axum` 0.7.0 (`mcpkit` 0.7.0) |
|---|---|---|
| Works (auth 401/404, initialize, notifications/initialized, tools/list, tools/call) | yes | yes |
| Server glue (`src/*_server.rs`) | 38 lines | 49 lines (10 of them stub traits, see below) |
| Shared bearer middleware (`src/auth.rs`, axum) | 44 lines, same file for both | same |
| Release binary (default profile) | 5.5 MB | 2.8 MB |
| Idle working set | 11.1 MB | 8.2 MB |
| Reply framing | SSE (`text/event-stream`) for POST replies | plain `application/json` |
| Session | `Mcp-Session-Id` (legacy mode, default) or stateless | `Mcp-Session-Id` |
| Protocol versions answered | 2025-06-18, 2025-11-25, 2026-07-28 | 2025-06-18, 2025-11-25 only |

Per-vault routing: both accept an axum path parameter, so `/mcp/{vault}` is one route and the token gate is an axum
`from_fn_with_state` middleware reading `Path<String>` (404 unknown vault, 401 bad or missing bearer). With `rmcp`
the tool also sees the vault: the handler takes `Extension<http::request::Parts>` (rmcp injects the request parts), and
`ping` replied `pong:beta` for `/mcp/beta`. That is how a single process serves every vault.

### Gaps and surprises

* `rmcp`: the server transport needs `Host` validation configured (default allows only loopback; production needs
  `with_allowed_hosts`). POST replies are always SSE-framed unless `json_response` is on in stateless mode; the
  Python hub answers plain JSON, which some simple clients prefer. 2026-07-28 requires `Mcp-Method` header and `_meta`
  on every request (the spike's `check.py` only drives the session flow, so the stateless flow is verified only as
  "server rejects an incomplete request with a proper JSON-RPC error").
* `rmcp`'s `auth` feature is the OAuth **client** (it pulls in `oauth2` + `reqwest`). It gives no authorization-server
  or protected-resource-metadata endpoints.
* `mcpkit-axum`: `McpRouter` requires `ToolHandler + ResourceHandler + PromptHandler`; the `#[mcp_server]` macro only
  generates what you use, so a tools-only server must hand-write empty resource and prompt impls (see the file). Its
  invalid-protocol error is `{"error":{"code":400,...}}`, not a JSON-RPC error object. It does ship `with_oauth(...)`
  serving `/.well-known/oauth-protected-resource`, but at one fixed path, while the hub serves it per vault
  (`/.well-known/oauth-protected-resource/mcp/<vault>`).
* Neither ships the engine work: today every call runs the vault's own `brain.py` as a subprocess (`cortex_mcp.py`
  states ~0.04 s and 17 MB per call, serialised per vault). In Rust this becomes in-process calls into the F0 crates, which is
  where the snapshot (section 2) pays off.

### What remains to port the hub (OAuth, WebAuthn, forum)

The hub is `scripts/cortex_hub.py` (3,031 lines, `http.server`, one `Hub(OAuthRoutes, McpRoutes, BaseHTTPRequestHandler)`)
and the MCP service `scripts/cortex_mcp.py` (2,011 lines). Pieces around the transport that neither crate gives us:

| Piece | Python source | Port work |
|---|---|---|
| OAuth 2.1 authorization server (RFC 7591 DCR public clients, PKCE S256, RFC 8707 `resource` = one vault, authorization_code + refresh with rotation, 30 s grace, theft detection that revokes the family, hashed tokens in `DATA/oauth.json`, owner approval page, revoke API) | `hub_oauth.py` (837) + `test_hub_oauth.py` (595) | Everything. No crate substitutes; build on axum + `sha2` + `subtle` + `serde_json`. Discovery documents (RFC 9728 per vault, RFC 8414) are hand-written responses. |
| Abuse limits: 5 unknown bearers in 10 min gives 429 for 15 min, cross-vault static token rotation + alert, registration limit, trusted-proxy address parsing, `alerts.jsonl` + webhook | same file (`Limiter`, `alert`, `parse_proxies`) | Tower layer or middleware; `governor` is optional (the policy is simple enough to port 1:1). |
| Static per-vault tokens (`_brain/state/mcp.token`), `?by=<agent>`, `?role=reader` | `cortex_mcp.py` `McpRoutes` | Replace the spike's env map with the real token files; `by`/`role` come from `Parts.uri` query. |
| WebAuthn passkeys (ES256 + RS256, "none" attestation, counter checks) and invitations, users, roles, browser sessions | `hub_webauthn.py` (298), `hub_users.py` (447) | Candidates: `webauthn-rs` or a port with `p256` + `rsa` + a CBOR crate (`ciborium`); the Python decoder is hand-rolled. Verification-only keeps it small. Needs its own spike before committing. |
| Agents' forum (threads/posts store in `forum.json`, rate limits, secret filter, seen-tracking in `brain`, What's new publisher) and its HTML/JS/CSS page | `hub_forum.py` (477), `hub_whatsnew.py`, `test_hub_forum.py` (387) | Store is plain serde + atomic write; the page is static strings, copied verbatim. Mostly mechanical. |
| Approvals, bridges (combined cortexes), sync, update, REM, settings, TLS/DNS/CA | `hub_approvals.py`, `hub_bridges.py`, `hub_sync.py`, `hub_update.py`, `hub_rem.py`, `hub_settings.py`, `hub_tls.py`, `hub_dns.py` | Outside this spike; `rustls` + `rcgen` for the CA/TLS part. |

Order that minimises risk: transport + static tokens first (this spike), then OAuth (largest and most security
sensitive; port the 595-line test file first, as golden tests), then users/passkeys, then the forum.

### Reproduce

```bash
cd rust/spikes/mcp
cargo build --release                                   # both binaries
./target/release/mcp-rmcp.exe 3101 &                    # tokens: alpha=tok-alpha, beta=tok-beta (SPIKE_TOKENS overrides)
./target/release/mcp-mcpkit.exe 3102 &
python -I check.py 3101 alpha                           # prints each exchange, ends with OK
python -I check.py 3102 beta tok-beta 2025-11-25
python -I check.py 3101 alpha wrong-token               # 401, then fails
python -I check.py 3101 beta tok-beta 2026-07-28        # rmcp: reaches stateless mode and rejects (needs _meta); mcpkit: 400
ls -l target/release/mcp-*.exe; wc -l src/*.rs
```

Equivalent curl for the handshake: `POST /mcp/alpha` with `Authorization: Bearer tok-alpha`,
`Content-Type: application/json`, `Accept: application/json, text/event-stream`, `MCP-Protocol-Version: 2025-06-18`,
body `{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"x","version":"0"}}}`;
then repeat with the returned `Mcp-Session-Id` header for `notifications/initialized`, `tools/list`, `tools/call`.

Versions: rmcp 3.13.0 (features `server`, `macros`, `transport-streamable-http-server`; MSRV 1.88), mcpkit 0.7.0,
mcpkit-axum 0.7.0 (MSRV 1.85), axum 0.8.9, tokio 1.

---

## 2. CRS-13: snapshot of vault + graph + index (`spikes/snapshot`)

Goal: skip re-reading and re-indexing the vault on every CLI call. The spike snapshot holds, in one file: per-note
title, relative path, summary, body, status, layer, token count and parent (struct-of-arrays), the CSR link graph from
`cortex_graph::Csr`, and the BM25 inverted index (sorted term dictionary, postings with the field-weighted tf as f64,
document lengths, average length) built by `cortex_index::bm25::build`. The "first lookup" is a real BM25 query
(`term12 term99 garden`) over the loaded data plus a CSR out-degree read; all four strategies return the identical
answer (`Note 395`, score 7.0267..., degree 5 at 1000 notes).

### Decision

Use **rkyv 0.8 with `memmap2`**, opening with the validated `rkyv::access`. Reasons: the file is already the in-memory
layout, so loading is a map plus a check, not a decode; the term dictionary is binary-searched in place; memory is
shared page cache instead of a heap copy.

* **bincode: 3.0.0 is unusable.** It is a tombstone release: `lib.rs` is a single `compile_error!` and the README says
  development stopped (GitHub repo archived). I used **bincode 2.0.1** (2025-03-10, last real release, `serde`
  feature) for the comparison. If a non-zero-copy format is ever needed, take `postcard` 1.2.0 (2026-11-29, 117M
  downloads) or `wincode` 0.6.3, not bincode.
* **Checked vs unchecked access.** `access_unchecked` is 3.5 to 14 times faster to open but trusts the file. Use the
  checked path: the snapshot sits in a user-writable `_brain` folder and a truncated or foreign file must never
  become UB. Cost of the check scales with file size: 1.2 ms at 1000 notes, 4.9 ms at 5000 (about 0.3 ms per MB).
  If that ever matters, validate once at write time plus a header hash and use unchecked on the hot path.
* Alignment: rkyv needs the archive 16-byte aligned; an mmap is page aligned and the file is written from the
  `AlignedVec` at offset 0, so the check passes. Do not wrap the archive in a larger container file without padding.

### Numbers (1000-note vault, then 5000)

File size (bodies are 1.13 MB / 5.69 MB of the total; 4,001 / 8,001 terms; 127,348 / 636,804 postings; 4,987 / 24,991 edges):

| | 1000 notes | 5000 notes |
|---|---|---|
| rkyv | 2,885,104 B (2.89 MB) | 14,381,256 B (14.4 MB) |
| bincode 2.0.1 | 2,661,116 B (2.66 MB) | 13,466,441 B (13.5 MB) |
| serialize time (rkyv / bincode) | 4.2 / 4.5 ms | 14.7 / 16.8 ms |

Cold start inside the process, from `main` to the first BM25 result (median of runs; warm file cache; the
printed `open` / `first_lookup_total` lines of `load`):

| strategy | 1000: open | 1000: first lookup done | 5000: open | 5000: first lookup done |
|---|---|---|---|---|
| rkyv mmap + `access` (checked) | 1.17 ms | 1.25 ms | 4.90 ms | 5.15 ms |
| rkyv mmap + `access_unchecked` | 0.33 ms | 0.43 ms | 0.36 ms | 0.55 ms |
| bincode 2 `read` + `decode_from_slice` | 4.35 ms | 4.55 ms | 19.28 ms | 19.40 ms |
| rebuild from markdown (`vault::load` + index) | 534.9 ms | 534.9 ms | 2712.4 ms | 2712.5 ms |

Whole process wall time (spawn to exit, 15 runs, `bench.py`; the ~13 ms floor is Windows process creation):

| strategy | 1000 median | 5000 median |
|---|---|---|
| rkyv checked | 14.9 ms | 19.8 ms |
| rkyv unchecked | 14.7 ms | 14.5 ms |
| bincode 2 | 19.1 ms | 38.3 ms |
| rebuild from markdown | 563.5 ms | 1869.5 ms (5 runs) |

Memory (Windows working set sampled from outside while the process holds after the lookup; `peak` is the high-water
mark that includes loading):

| strategy | 1000: working set / peak | 5000: working set / peak |
|---|---|---|
| rkyv checked | 4.3 / 5.5 MB | 4.3 / 10.5 MB |
| rkyv unchecked | 4.3 / 4.3 MB | 4.3 / 4.3 MB |
| bincode 2 | 4.7 / 9.9 MB | 5.0 / 35.3 MB |
| rebuild from markdown | 13.6 MB (self-reported at end) | 42.2 MB (self-reported at end) |

The bare process is about 4.3 MB, so rkyv adds nothing resident beyond the pages it touches (the checked pass touches
all of them transiently, hence the peak). The mmap'd pages are shared and evictable; the bincode and rebuild numbers
are private heap.

Honesty notes: the OS file cache is warm (a true cold-disk read was not measured; it would add the file size over disk
speed to every strategy equally, and favour rkyv-unchecked, which only touches the pages it needs). The synthetic vault
has no `_brain/questions.jsonl` and no synapse typing beyond links; the snapshot omits the front-matter map
(`IndexMap<String, Fm>`) and the typed synapses, which a real one needs (rkyv supports `indexmap`, untested here).

### Invalidation strategy

Candidates measured (`spike-snapshot fingerprint`, warm cache, hash of all `.md` files):

| | 1000 notes (1001 files) | 5000 notes |
|---|---|---|
| directory walk only | 3.8 ms | 12.7 ms |
| **stat fingerprint**: hash of (relative path, size, mtime) | 4.8 ms | 16.1 ms |
| content fingerprint: blake3 of every file's bytes | 270 ms | 1,300 to 1,450 ms |

On Windows the walk costs nothing per file only if you use `DirEntry::metadata()` (it comes with the directory
listing); a naive `metadata(path)` per file measured 440 ms for 1000 files, no better than reading them all. Content
hashing is dominated by one file open per note (~0.27 ms each).

Proposal:

1. **Fast path (every call): the stat fingerprint**, stored in the snapshot header together with the snapshot format
   version and the engine version. Include the path set (so deletions and renames change it) and the inputs besides
   notes that the scorer reads: `_brain/questions.jsonl`, the glossary, `_brain/config.json`. Equal means trust the
   snapshot: 5 ms at 1000 notes instead of 535 ms.
2. **Slow path only when the stat fingerprint differs**: hash the contents of just the files whose (size, mtime)
   differ from a per-file table stored in the snapshot. If every content hash is unchanged (a `git checkout`, a sync
   client, or an editor touching mtime), rewrite only the header fingerprint. If a file really changed, rebuild
   (later: incremental for the changed notes).
3. Write the snapshot atomically (temp file + rename) and take the vault lock, so two agents never read a half file,
   and never write the snapshot while the vault is mid-edit.

Why stat first, content second: content-only hashing costs about as much as a rebuild at this size, so it cannot be
the per-call check; mtime-only is the standard weakness (clock skew, tools that preserve mtime, same-size same-second
edits), which the content confirmation on mismatch covers in the safe direction (it can only cause a rebuild, never
trust a stale file), while the remaining hole is a content change that preserves both size and mtime, which the
engine's own writes never do. Adding a periodic full content verification (for instance in `consolidate`) closes it.

### Reproduce

```bash
cd rust/spikes/snapshot && cargo build --release
B=./target/release/spike-snapshot.exe
$B build $SP/v1000 $SP/snap1000           # sizes, serialize time, counts
for m in rkyv-checked rkyv-unchecked bincode; do $B load $m $SP/snap1000; done
$B rebuild $SP/v1000                      # the baseline
$B fingerprint $SP/v1000                  # walk / stat / content cost
python -I bench.py $B $SP/v1000 $SP/snap1000 15   # wall time + working set
```

Versions: rkyv 0.8.18 (2026-08-05, 199M downloads, 4,416 stars, MSRV 1.81), bincode 2.0.1 (3.0.0 is a tombstone),
memmap2 0.9.12 (2026-10-21), blake3 1.8.9, memory-stats 1.

---

## 3. CRS-12: own BM25F vs tantivy (`spikes/bm25`)

Compared on the 1000- and 5000-note synthetic vaults: `cortex_index` (`bm25::build` for the index alone,
`Scorer::new` + `Scorer::score` for the full stack: typo trigrams, synonyms, glossary, status/truth/layer filters,
phrase boost, family lift, usage weight) against `tantivy` 0.27 in two configurations, both with the same six fields
and boosts (title 6, aliases 4, summary 3, tags 0.5, body 0.25, keywords 0.25) as `FIELD_BOOSTS`:

* `tv-ours`: text pre-analysed with `cortex_core::term_list` (norm, stopwords, our Snowball stem), tantivy only
  splits on blanks; the query is a `BooleanQuery` of `BoostQuery(TermQuery)` per term and field.
* `tv-default`: tantivy's own `en_stem` analysis, `QueryParser` with `set_field_boost`.

Workload: 200 deterministic queries, 1 to 3 words taken from a random note's body (15% swapped for a common word like
`garden`), 20 warm-up queries. Each engine runs in its own process so RSS deltas are honest (`rss_after_load` is
subtracted).

### Decision

**Keep our own index.** The deciding facts:

* Quality contract: the Rust scorer matches the Python `brain_core.score` exactly on the spike's 200 queries
  (overlap@10 1.000, top-1 1.000, identical order 1.000; `py_parity.py`). Tantivy, in either configuration, agrees
  with that on only **0.76 to 0.79 of the top 10 at 1000 notes and 0.59 at 5000**, top-1 agrees on 42 to 52% of
  queries, and the exact top-10 order is essentially never identical. Tantivy computes BM25 per field and sums, with
  per-field length normalisation and per-field idf; ours is BM25F (one weighted tf per term, one length
  normalisation, `K1=2`, `B=1`). Our typo correction (trigrams), synonym expansion, glossary translation, status and
  truth factors, family lift, phrase boost and usage weight are not expressible in a tantivy query without
  re-implementing the scoring on top of it, which defeats the point.
* The speed gap does not matter at vault scale: our full-stack `score()` has p95 0.32 ms at 1000 notes and 5.4 ms at
  5000 (and it ranks every match, about 78 and 383 hits per query, where tantivy returns only a top 10). The CLI pays
  process start and snapshot open (section 2), which dwarf either.
* Tantivy's remaining advantages are real but do not apply: lower resident memory (4 to 7 MB against 18 to 71 MB),
  faster `en_stem` builds, segments, mmap. Its cost is a heavy dependency tree and an on-disk index to invalidate
  next to the snapshot.

What this spike does suggest working on: building is dominated by our analysis, not by the index structure. `tv-default`
(tantivy's tokenizer) builds 5000 notes in 52 ms; `tv-ours` (same index, our `norm` + stemmer on top) takes 498 ms; our
`bm25::build` takes 730 ms. So the lever is an ASCII fast path in `norm` (NFKD + combining-mark filter is the cost)
and the stemmer, plus the snapshot, which removes the build from the hot path altogether.

### Numbers

Index build (min of 3 runs; tantivy in a RAM directory, default multi-threaded writer, 100 MB budget):

| | 1000 notes | 5000 notes |
|---|---|---|
| own `bm25::build` (index only) | 90 ms | 730 ms |
| own `Scorer::new` (index + postings + typo trigrams + glossary) | 126 ms | 906 ms |
| tantivy, our analysis (`tv-ours`) | 69 ms | 498 ms |
| tantivy, `en_stem` (`tv-default`) | 19 ms | 52 ms |
| tantivy on disk, our analysis / default (incl. commit and fsync, single run) | 238 / 259 ms | 598 / 300 ms |
| tantivy index directory size | 0.34 / 0.36 MB | 1.55 / 1.54 MB |

Query latency over 200 queries (microseconds):

| | 1000 p50 | 1000 p95 | 5000 p50 | 5000 p95 |
|---|---|---|---|---|
| own `score()` full stack, whole ranked list | 188 | 319 | 3,011 | 5,444 |
| tantivy `tv-ours`, top 10 | 92 | 138 | 136 | 242 |
| tantivy `tv-default`, top 10 | 84 | 130 | 208 | 378 |

Memory (resident set after index build and after queries, minus the loaded vault):

| | 1000 | 5000 |
|---|---|---|
| own `Scorer` | +18.2 / +18.8 MB | +70.1 / +70.8 MB |
| tantivy `tv-ours` | +3.8 / +5.0 MB | +5.5 / +6.8 MB |
| tantivy `tv-default` | +3.6 / +3.7 MB | +6.7 / +8.1 MB |

Top-10 agreement with the Python-parity scorer (200 queries):

| | overlap@10 | overlap@3 | top-1 agree | identical top-10 order |
|---|---|---|---|---|
| Rust scorer vs Python `score()` (1000 vault) | 1.000 | n/a | 1.000 | 1.000 |
| `tv-ours` vs Rust scorer, 1000 | 0.757 to 0.772 | 0.72 to 0.74 | 0.45 to 0.50 | 0.000 |
| `tv-default` vs Rust scorer, 1000 | 0.755 to 0.789 | 0.71 to 0.74 | 0.50 to 0.52 | 0.000 to 0.005 |
| `tv-ours` vs Rust scorer, 5000 | 0.589 to 0.592 | 0.47 to 0.48 | 0.44 to 0.49 | 0.000 |
| `tv-default` vs Rust scorer, 5000 | 0.588 to 0.595 | 0.45 to 0.46 | 0.42 to 0.46 | 0.000 |

Ranges are two runs: the synthetic text is uniform random words, so ties are common and their order depends on
document order (tantivy's multi-threaded writer makes it vary). The synthetic vault is also the easiest case for
tantivy (one language, no typos, no synonyms, no usage weights, all layer 3); a real vault diverges more, not less.
The lifted parent (`MAP`) never reached the top 10 here (the root `MAP.md` is not a node), so it does not explain the
gap. Caveat on scope: this measures divergence from our scorer, not which one retrieves better; the claim is only that
swapping would silently change every ranking the agents rely on and break the golden fixtures.

### Reproduce

```bash
cd rust/spikes/bm25 && cargo build --release
B=./target/release/spike-bm25.exe
for n in 1000 5000; do
  for e in own tv-ours tv-default; do $B $SP/v$n perf $e; done
  $B $SP/v$n overlap
done
$B $SP/v1000 dump > $SP/dump1000.json
python -I py_parity.py $SP/v1000 $SP/dump1000.json ../../../template-vault/_brain/scripts   # Rust vs Python, same queries
```

(The first `vault::load` of a freshly generated vault can take seconds on Windows because of antivirus scanning; the
reported loads are the warm ones.)

Versions: tantivy 0.27.0 (2026-10-17, 24.6M downloads, 16,580 stars, MSRV 1.88, repo active), cortex crates by path
(`cortex-core`, `cortex-index` 0.1.0), memory-stats 1.
