# cortex-viz

Data for the graph panel, computed in Rust, deterministic from a seed. The
client only draws: it does no layout, no community detection and no sizing.
The classic radial-by-layer view is untouched and stays available.

```
cortex viz <vault> --view force|target|aggregate|ego|planet [--node TITLE] [--seed N]
                   [--centrality degree|strength|pagerank|betweenness|coreness]
                   [--hops K] [--budget B] [--iterations I]
cortex viz <vault> <vault>... --view constellation [--seed N]
```

The output is one JSON document on stdout ending in a newline. The same
vault, view and options give byte-identical output (numbers are rounded to 4
decimals, there is no clock and no randomness outside the seed). Default seed
is 1.

## Schema (version 1)

Every document has `schema` (`"cortex-viz"`), `version` (integer, bumped on a
breaking change), `view`, `seed` and `box` (`{"min":0,"max":1}`: all `x`,
`y` and `r` are in the unit box). Single-cortex views also have
`stats: {nodes, edges, communities, modularity}`.

### Node (force, target, ego, planet)

| field | meaning |
|---|---|
| `id`, `title` | dense index (notes in key order) and note title |
| `layer` | 1..5, 0 unknown. `shape` is `rect` for L1/L2, `circle` otherwise |
| `status` | `provisional`, `seed`, `consolidated`, `obsolete`, `unknown`. `fill` is `dashed`, `hollow`, `solid` |
| `community` | Louvain label (colour) |
| `r` | radius, see Sizes |
| `importance` | percentile of PageRank in [0,1]; `pagerank`, `strength` (sum of edge weights), `coreness` (k-core number) |
| `label` | true for the most important notes (15%, at most 40); show the others on hover |
| `x`, `y` | centre in the box (planet: see below) |
| `organic` | `stage` (`bud`, `leaf`, `mature`, `dormant`, `humus`), `rings` (0..5 growth rings = independent sessions), `sprout_from` (parent or strongest neighbour id, or null) |

Edge weight is 1 per `[[link]]` plus 1 per typed synapse, summed per pair.
Edge: `s`, `t`, `w`, `kind` (`intra` dark grey, `bridge` red: joins two
communities) and `organic: {tension, bend, dashed}` (Bezier tension grows
with weight, `bend` is the control-point offset as a fraction of the length,
bridges are dashed and thin).

### Views

* `force`: `nodes`, `edges`, `communities` (`id`, `size`, `centre`, `blob:
  {cx, cy, radius, hull}`; `hull` lists node ids to smooth into a soft
  patch). Fruchterman-Reingold with Barnes-Hut repulsion (O(n log n) per
  iteration), started from one seeded centre per community, then a collision
  pass so nodes do not overlap.
* `target`: `centrality`, `centre`, `rings` (`index`, `radius`, `value` =
  smallest centrality on the ring, `count`) and nodes with `ring` and
  `centrality`. More central means closer to the centre; rank order is
  preserved ring by ring and each community keeps an angular sector.
  `--centrality coreness` gives the k-core onion.
* `aggregate`: one node per community (`size`, `label`, `top` titles, `r`
  growing with sqrt(size) inside a cap, `members`, `internal_edges`,
  `internal_weight`) and one edge per pair of communities (`w` total weight,
  `count`, `width` = sqrt(w), always `bridge`). Node count equals
  `stats.communities`.
* `ego`: `focus`, `hops`, `budget`, `within_hops`, `truncated`; nodes carry
  `hop`, `role` (`ego`, `near`, `far`) and `dim` (hop > 1). Notes are taken
  nearest hop first, then most important first, so the budget always keeps
  the closest and strongest. Needs `--node`; defaults: 2 hops, budget 40.
* `planet`: one cortex on a sphere: `radius`, `top_k` (300), `atmosphere`
  (share of each status), `continents` (`centre` unit vector,
  `angular_radius`, `color {hue, sat, light}`, `pattern`) and nodes with `dir`
  (unit vector), `depth` (0 surface, 1 densest core), `pos` (`dir` times the
  radius shrunk by 35% of depth), `tiny` (outside the top k, fixed dot size)
  and `score`.
* `constellation`: `gap`, `planets` (`name`, `notes`, `radius_units`, box
  `x`,`y`,`r`, `hue`, `communities`, `atmosphere`, `continents`,
  `cross_top` = the 10 strongest cross synapses) and `links` (one per pair:
  `width` = sum of weights, `opacity` = count relative to the largest, `kind`
  `cross`). Cross synapses are links written `[[Cortex name::Title]]`
  where the name is the vault folder of another planet.

### Sizes

Importance enters as a percentile, never as a raw score. Planar:
`r = r_min + (r_cap - r_min) sqrt(p)`, `r_min = 0.3 r_cap`,
`r_cap = min(0.05, sqrt(0.25 / (N pi)))`, so nodes cover at most 25% of the
box and the largest is at most 3.3 times the smallest. Planet: `R(N)` is a
log interpolation between 1.0 and 1.8 over the constellation's smallest and
largest cortex; `r_cap = 2 R sqrt(0.25 / N)` (`N pi r^2 <= 0.25 * 4 pi R^2`);
`p = 0.7 p_global + 0.3 p_planet`, where `p_global` ranks PageRank times the
cortex size (mean 1) over all notes of all planets. Communities and
planets use the same caps.

### Organic data (plan 6c)

Pure data only: lifecycle `stage` (provisional is `bud`, seed `leaf`,
consolidated `mature`, obsolete `humus`; consolidated and idle for 60 days
before the newest event of the usage log is `dormant`), growth `rings` from
`_brain/state/usage.jsonl`, edge `tension`/`bend`/`dashed`, community
`blob`. No wall clock is read; "now" is the newest event of the log.

## Cost

`layout::force_layout` returns an op count (pair interactions plus edge
pulls). The test `cost_grows_sub_quadratically` generates graphs of 200 and
2000 nodes and requires the ratio to stay under 25 (quadratic would be 100).
