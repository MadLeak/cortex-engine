"""CRS-15: structural statistics of the vault graphs (examples/* and synthetic vaults).

One command (repo root):  python rust/bench/graph_stats.py [--sizes 100 1000 5000] [--out rust/bench/graph-stats.md]

Graph as the engine builds it (brain_core.Vault): nodes are the notes in `v.net`; an undirected edge joins two notes
when one links to the other. Two edge sets are reported per vault:
  link : every resolved wikilink in a body (`Node.links`, which includes the typed synapse lines and the child
         lists) plus the `up` parent of the frontmatter;
  syn  : only the typed synapses of `## Connections` (`Node.synapses`), the graph the Hebbian weights run on.
Self-loops are dropped, parallel/antiparallel links are merged. Louvain (modularity, resolution 1) is implemented
here in pure Python (seeded, deterministic); networkx is not used. Standard library only.
"""
import argparse, os, random, shutil, subprocess, sys, tempfile
from collections import defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
SCRIPTS = ROOT / "template-vault" / "_brain" / "scripts"
GEN = ROOT / "rust" / "tools" / "gen_bench_vault.py"
sys.path.insert(0, str(SCRIPTS))
sys.dont_write_bytecode = True


def build_graphs(vault_path):
    import brain_core as b
    v = b.Vault(Path(vault_path))
    keys = set(v.net)
    # titles and aliases both resolve a link (as the engine does through v.net / by-alias lookup, when available)
    alias = {}
    for k, n in v.net.items():
        for al in (n.fm.get("aliases") or []):
            alias.setdefault(b.norm(str(al)), k)

    def res(t):
        k = b.norm(t)
        return k if k in keys else alias.get(k)

    link, syn = defaultdict(set), defaultdict(set)
    for k, n in v.net.items():
        link[k]; syn[k]
        targets = [res(t) for t in n.links] + ([res(b.link_target(n.up) or "")] if getattr(n, "up", None) else [])
        for t in targets:
            if t and t != k: link[k].add(t); link[t].add(k)
        for s in n.synapses:
            t = res(s.target)
            if t and t != k: syn[k].add(t); syn[t].add(k)
    return len(keys), link, syn


def components(adj):
    seen, comps = set(), []
    for s in adj:
        if s in seen: continue
        stack, c = [s], 0
        seen.add(s)
        while stack:
            u = stack.pop(); c += 1
            for w in adj[u]:
                if w not in seen: seen.add(w); stack.append(w)
        comps.append(c)
    return sorted(comps, reverse=True)


def gini(xs):
    xs = sorted(xs); n, s = len(xs), sum(xs)
    if n == 0 or s == 0: return 0.0
    return (2 * sum((i + 1) * x for i, x in enumerate(xs)) / (n * s)) - (n + 1) / n


def transitivity(adj):
    """Global clustering: 3 x triangles / connected triples."""
    tri3, triples = 0, 0
    for u, nb in adj.items():
        d = len(nb); triples += d * (d - 1) // 2
        for w in nb:
            if w > u: tri3 += len(nb & adj[w])   # each triangle is counted once per edge u<w it closes: 3 times in all
    return (tri3 / triples) if triples else 0.0   # tri3 = 3 x triangles


def louvain(adj, seed=7):
    """Louvain on an undirected unweighted graph; returns (partition dict, modularity Q)."""
    rnd = random.Random(seed)
    # weighted adjacency with self-loop weights, for the aggregated levels
    g = {u: {w: 1.0 for w in sorted(nb)} for u, nb in sorted(adj.items())}   # sorted: independent of hash order
    m2 = sum(len(nb) for nb in adj.values())          # 2m
    if m2 == 0: return {u: i for i, u in enumerate(adj)}, 0.0
    member = {u: [u] for u in g}                      # super-node -> original nodes
    while True:
        comm = {u: u for u in g}
        k = {u: sum(nb.values()) + nb.get(u, 0.0) for u, nb in g.items()}   # self-loop counted twice in degree
        tot = dict(k)
        improved, moved = False, True
        while moved:
            moved = False
            order = sorted(g, key=str); rnd.shuffle(order)
            for u in order:
                cu = comm[u]
                links = defaultdict(float)
                for w, wt in g[u].items():
                    if w != u: links[comm[w]] += wt
                tot[cu] -= k[u]
                best, gain_best = cu, links.get(cu, 0.0) - tot[cu] * k[u] / m2
                for c, wt in sorted(links.items(), key=lambda x: str(x[0])):
                    gain = wt - tot[c] * k[u] / m2
                    if gain > gain_best + 1e-12: best, gain_best = c, gain
                tot[best] += k[u]
                if best != cu: comm[u] = best; moved = improved = True
        if not improved: break
        # aggregate
        labels = {c: i for i, c in enumerate(sorted(set(comm.values()), key=str))}
        ng, nmem = defaultdict(lambda: defaultdict(float)), defaultdict(list)
        for u, nb in sorted(g.items(), key=lambda x: str(x[0])):
            cu = labels[comm[u]]; nmem[cu] += member[u]
            for w, wt in nb.items():
                ng[cu][labels[comm[w]]] += wt
        g = {c: dict(nb) for c, nb in ng.items()}
        member = dict(nmem)
        if len(g) == 1: break
    part = {x: c for c, xs in member.items() for x in xs}
    return part, modularity(adj, part)


def modularity(adj, part):
    m2 = sum(len(nb) for nb in adj.values())
    if m2 == 0: return 0.0
    inside, deg = defaultdict(float), defaultdict(float)
    for u, nb in adj.items():
        deg[part[u]] += len(nb)
        inside[part[u]] += sum(1 for w in nb if part[w] == part[u])
    return sum(inside[c] / m2 - (deg[c] / m2) ** 2 for c in deg)


def stats(adj):
    n = len(adj); degs = [len(nb) for nb in adj.values()]; m = sum(degs) // 2
    comps = components(adj)
    part, q = louvain(adj)
    return {"n": n, "m": m, "density": (2 * m / (n * (n - 1))) if n > 1 else 0.0,
            "mean_deg": (2 * m / n) if n else 0.0, "max_deg": max(degs, default=0), "gini": gini(degs),
            "trans": transitivity(adj), "cc": len(comps), "giant": comps[0] if comps else 0,
            "comms": len(set(part.values())), "Q": q}


PREAMBLE = """# Graph statistics (CRS-15)

Generated by `python rust/bench/graph_stats.py` (repo root, standard library only, about one minute). Do not edit by hand.

Graph: nodes are the notes the engine loads (`brain_core.Vault.net`). Edges are undirected and unweighted; self-loops
dropped, a link in both directions counts once. Two edge sets per vault:

- `link`: every resolved wikilink in a note body (this includes the typed synapse lines and the child lists) plus the
  frontmatter `up` parent. Links to titles or aliases that do not resolve are ignored.
- `syn`: only the typed synapses of `## Connections` (the graph the Hebbian weights run on).

Density = 2m / (n(n-1)). Gini is over the degree sequence. Transitivity = 3 x triangles / connected triples (global).
Louvain: own pure-Python implementation, resolution 1, seed 7, modularity of the final partition. No networkx.
Synthetic vaults are `rust/tools/gen_bench_vault.py N DIR` (seed 7) and exist only in a temp dir during the run.

"""
NOTES = """
## Reading the numbers

- The two example vaults are tiny (16 and 4 notes). Their Q, Gini and transitivity are not statistically meaningful;
  `kitchen-cortex` has no typed synapse at all (m = 0, Q = 0 by definition).
- The synthetic vaults are not a model of real knowledge graphs: each note has one ring synapse (`related` to the next
  note, so `syn` is a 2-regular cycle: Gini 0, transitivity 0, and a high Q that only reflects cutting a cycle into
  arcs) and 4 uniformly random links (so `link` is close to an Erdos-Renyi graph: low Gini, transitivity about equal
  to the density, low Q). A real vault (hierarchical `up` links, hubs, clusters) would show higher Gini and
  transitivity; no real vault was measured (~/Vaults is off limits for this task).
- Louvain is a greedy heuristic: Q is the modularity of a local optimum and moves by a few hundredths with the seed
  (seed 7 is fixed here, so the table is reproducible; it is deterministic regardless of `PYTHONHASHSEED`).
- `syn` is much sparser than `link` in every vault; components of `syn` are the sets of notes the Hebbian spreading
  cannot reach from each other.
"""


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--sizes", type=int, nargs="*", default=[100, 1000, 5000])
    ap.add_argument("--out", default=str(HERE / "graph-stats.md"))
    a = ap.parse_args()
    tmp = Path(tempfile.mkdtemp(prefix="cortex-graph-"))
    vaults = {}
    for ex in sorted((ROOT / "examples").iterdir()):
        if ex.is_dir():
            shutil.copytree(ex, tmp / ex.name, ignore=shutil.ignore_patterns("state", "generated")); vaults[ex.name] = tmp / ex.name
    for n in a.sizes:
        subprocess.run([sys.executable, str(GEN), str(n), str(tmp / f"synth-{n}")], check=True); vaults[f"synth-{n}"] = tmp / f"synth-{n}"
    rows = []
    try:
        for name, vp in vaults.items():
            print("==", name, file=sys.stderr)
            _, link, syn = build_graphs(vp)
            for kind, adj in (("link", link), ("syn", syn)):
                rows.append((name, kind, stats(adj)))
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    hdr = "| vault | edges | n | m | density | mean deg | max deg | Gini(deg) | transitivity | components (giant) | communities | Louvain Q |\n|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|\n"
    body = "".join(f"| {nm} | {k} | {s['n']} | {s['m']} | {s['density']:.5f} | {s['mean_deg']:.2f} | {s['max_deg']} | {s['gini']:.3f} | {s['trans']:.4f} | {s['cc']} ({s['giant']}) | {s['comms']} | {s['Q']:.4f} |\n" for nm, k, s in rows)
    Path(a.out).write_text(PREAMBLE + hdr + body + NOTES, encoding="utf-8")
    print(hdr + body)


if __name__ == "__main__":
    main()
