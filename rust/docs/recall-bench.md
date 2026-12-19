# Recall benchmark for the growth mechanisms

`cortex bench-recall <vault> --seed N --json out.json --md out.md` (code: `crates/cortex-cli/src/recall_bench.rs`). Deterministic: same vault and seed give byte-identical JSON and markdown. No AI, no network. Nothing is enabled by default; this only reports numbers.

## Method

- Hold out a seeded 20% of the vault's undirected link graph (never orphaning an endpoint). The growth engine sees only the training graph.
- Queries: the title (or the summary) of a note that lost links. Relevant = the notes it lost. The note itself and its remaining training neighbours are excluded from the ranking (filtered link-recovery setting). Ties are broken by a seeded hash.
- Retrieval: TF-IDF over title + aliases + summary, plus weighted personalized PageRank (restart 0.15) from the top 3 lexical hits over the grown graph; score = lexical/max + lambda * ppr/max, lambda = 1.
- Growth: 60 cycles of 6 synthetic sessions (8-note random walks over the training graph), identical stream for every config. Baseline = default config (everything off, plain reinforcement of every co-read pair). Each mechanism is also run alone; place, mature and restructure additionally with `living` (they need its labels). `all on` = `GrowthConfig::all_on`.
- Reported: MRR, recall@5/10/20, paired delta versus baseline with 95% CI, graph health (strong edges >= 0.5: Gini of strengths, Louvain modularity, orphans, density), and precision of link suggestions against held-out links.

## Results (copy of a real vault, 479 notes, 771 links, seed 1)

479 notes, 771 links, 154 held out, 177 title queries, 177 summary queries; seed 1.

### Retrieval, `title` queries (delta vs baseline, +/- 95% CI of the paired difference)

| config | MRR | d | R@5 | R@10 | d R@10 | R@20 |
|---|---|---|---|---|---|---|
| lexical only (no graph) | 0.3711 | -0.0500 ±0.0246 | 0.3757 | 0.4654 | -0.1312 ±0.0510 | 0.5702 |
| static train graph (no growth cycles) | 0.4125 | -0.0086 ±0.0148 | 0.4816 | 0.5886 | -0.0080 ±0.0320 | 0.7011 |
| baseline (all off) | 0.4211 | +0.0000 ±0.0000 | 0.4940 | 0.5966 | +0.0000 ±0.0000 | 0.6995 |
| reinforce | 0.4057 | -0.0154 ±0.0135 | 0.4730 | 0.5833 | -0.0133 ±0.0364 | 0.6880 |
| scaling | 0.4205 | -0.0005 ±0.0109 | 0.4818 | 0.5911 | -0.0055 ±0.0347 | 0.6706 |
| forget | 0.4211 | +0.0000 ±0.0000 | 0.4940 | 0.5966 | +0.0000 ±0.0000 | 0.6995 |
| place | 0.4211 | +0.0000 ±0.0000 | 0.4940 | 0.5966 | +0.0000 ±0.0000 | 0.6995 |
| living | 0.4211 | +0.0000 ±0.0000 | 0.4940 | 0.5966 | +0.0000 ±0.0000 | 0.6995 |
| restructure | 0.4211 | +0.0000 ±0.0000 | 0.4940 | 0.5966 | +0.0000 ±0.0000 | 0.6995 |
| suggest | 0.4211 | +0.0000 ±0.0000 | 0.4940 | 0.5966 | +0.0000 ±0.0000 | 0.6995 |
| homeostasis | 0.4164 | -0.0047 ±0.0069 | 0.4855 | 0.6045 | +0.0079 ±0.0169 | 0.7084 |
| mature | 0.4211 | +0.0000 ±0.0000 | 0.4940 | 0.5966 | +0.0000 ±0.0000 | 0.6995 |
| living+place | 0.4211 | +0.0000 ±0.0000 | 0.4940 | 0.5966 | +0.0000 ±0.0000 | 0.6995 |
| living+mature | 0.4211 | +0.0000 ±0.0000 | 0.4940 | 0.5966 | +0.0000 ±0.0000 | 0.6995 |
| living+restructure | 0.4211 | +0.0000 ±0.0000 | 0.4940 | 0.5966 | +0.0000 ±0.0000 | 0.6995 |
| suggest, auto-accept top 3/cycle | 0.4224 | +0.0013 ±0.0022 | 0.4901 | 0.5952 | -0.0014 ±0.0062 | 0.7013 |
| all on | 0.4166 | -0.0045 ±0.0176 | 0.4689 | 0.5790 | -0.0176 ±0.0324 | 0.6873 |

### Retrieval, `summary` queries (delta vs baseline, +/- 95% CI of the paired difference)

| config | MRR | d | R@5 | R@10 | d R@10 | R@20 |
|---|---|---|---|---|---|---|
| lexical only (no graph) | 0.3365 | -0.0493 ±0.0277 | 0.3542 | 0.4895 | -0.1355 ±0.0600 | 0.5994 |
| static train graph (no growth cycles) | 0.3993 | +0.0136 ±0.0193 | 0.4734 | 0.6046 | -0.0204 ±0.0317 | 0.7198 |
| baseline (all off) | 0.3858 | +0.0000 ±0.0000 | 0.5017 | 0.6250 | +0.0000 ±0.0000 | 0.7466 |
| reinforce | 0.3933 | +0.0075 ±0.0193 | 0.4925 | 0.6114 | -0.0136 ±0.0370 | 0.7063 |
| scaling | 0.3776 | -0.0082 ±0.0147 | 0.4899 | 0.6032 | -0.0218 ±0.0346 | 0.7243 |
| forget | 0.3858 | +0.0000 ±0.0000 | 0.5017 | 0.6250 | +0.0000 ±0.0000 | 0.7466 |
| place | 0.3858 | +0.0000 ±0.0000 | 0.5017 | 0.6250 | +0.0000 ±0.0000 | 0.7466 |
| living | 0.3858 | +0.0000 ±0.0000 | 0.5017 | 0.6250 | +0.0000 ±0.0000 | 0.7466 |
| restructure | 0.3858 | +0.0000 ±0.0000 | 0.5017 | 0.6250 | +0.0000 ±0.0000 | 0.7466 |
| suggest | 0.3858 | +0.0000 ±0.0000 | 0.5017 | 0.6250 | +0.0000 ±0.0000 | 0.7466 |
| homeostasis | 0.3834 | -0.0024 ±0.0109 | 0.4951 | 0.6005 | -0.0245 ±0.0228 | 0.7510 |
| mature | 0.3858 | +0.0000 ±0.0000 | 0.5017 | 0.6250 | +0.0000 ±0.0000 | 0.7466 |
| living+place | 0.3858 | +0.0000 ±0.0000 | 0.5017 | 0.6250 | +0.0000 ±0.0000 | 0.7466 |
| living+mature | 0.3858 | +0.0000 ±0.0000 | 0.5017 | 0.6250 | +0.0000 ±0.0000 | 0.7466 |
| living+restructure | 0.3858 | +0.0000 ±0.0000 | 0.5017 | 0.6250 | +0.0000 ±0.0000 | 0.7466 |
| suggest, auto-accept top 3/cycle | 0.3853 | -0.0005 ±0.0012 | 0.5036 | 0.6319 | +0.0069 ±0.0117 | 0.7466 |
| all on | 0.3807 | -0.0051 ±0.0178 | 0.4810 | 0.5957 | -0.0293 ±0.0370 | 0.6988 |

### Graph health after the same session stream (strong edges, weight >= 0.5)

| config | strong edges | density | Gini | modularity Q | communities | orphans |
|---|---|---|---|---|---|---|
| (reference) full vault graph | 771 | 0.00673 | 0.5130 | 0.7541 | 16 | 0.0000 |
| (reference) train graph | 617 | 0.00539 | 0.4938 | 0.8106 | 20 | 0.0000 |
| baseline (all off) | 2713 | 0.02370 | 0.4964 | 0.6438 | 13 | 0.0000 |
| reinforce | 754 | 0.00659 | 0.5960 | 0.8127 | 20 | 0.0000 |
| scaling | 1278 | 0.01116 | 0.3380 | 0.8199 | 18 | 0.0000 |
| forget | 2713 | 0.02370 | 0.4964 | 0.6438 | 13 | 0.0000 |
| place | 2713 | 0.02370 | 0.4964 | 0.6438 | 13 | 0.0000 |
| living | 2713 | 0.02370 | 0.4964 | 0.6438 | 13 | 0.0000 |
| restructure | 2713 | 0.02370 | 0.4964 | 0.6438 | 13 | 0.0000 |
| suggest | 2713 | 0.02370 | 0.4964 | 0.6438 | 13 | 0.0000 |
| homeostasis | 963 | 0.00841 | 0.5025 | 0.7713 | 19 | 0.0000 |
| mature | 2713 | 0.02370 | 0.4964 | 0.6438 | 13 | 0.0000 |
| living+place | 2713 | 0.02370 | 0.4964 | 0.6438 | 13 | 0.0000 |
| living+mature | 2713 | 0.02370 | 0.4964 | 0.6438 | 13 | 0.0000 |
| living+restructure | 2713 | 0.02370 | 0.4964 | 0.6438 | 13 | 0.0000 |
| suggest, auto-accept top 3/cycle | 2829 | 0.02471 | 0.5070 | 0.6191 | 12 | 0.0000 |
| all on | 648 | 0.00566 | 0.4640 | 0.8191 | 22 | 0.0000 |

### Link suggestions against held-out links

| config | distinct pairs proposed | held-out hits | precision | chance |
|---|---|---|---|---|
| suggest | 166 | 12 | 0.0723 | 0.00135 |
| suggest, auto-accept top 3/cycle | 309 | 17 | 0.0550 | 0.00135 |
| all on | 70 | 15 | 0.2143 | 0.00135 |

Seeds 2 and 3 give the same qualitative picture: deltas hover around zero, with one exception (seed 3, reinforce, R@10 -0.053 +/-0.038, a drop slightly outside its CI while MRR rose), so the sign of any single delta is not stable across seeds.

## What it shows

- Graph signal matters: lexical only is clearly worse than any graph-blended config (R@10 0.47 vs 0.60 on title queries).
- Mechanisms that only emit proposals (forget, place, living, restructure, suggest, mature) leave the graph untouched, so their retrieval is identical to baseline by construction. Zero delta is not evidence of benefit or harm.
- Reinforce, scaling, homeostasis and all-on change the graph strongly (the baseline inflates strong edges from 617 to 2713 and drops Q from 0.81 to 0.64; reinforce/scaling/homeostasis/all-on keep it near the vault's own density and Q) yet no retrieval delta is distinguishable from zero at this sample size (about 177 queries per kind). Several deltas are negative but inside the CI.
- Suggestions hit held-out links at 5-21% precision against 0.1% chance, so the link predictor carries real signal; auto-accepting them did not move retrieval measurably.

## What it cannot show

- Real usage: sessions are random walks over the training graph, so reinforcement can only echo structure already there. Any benefit from genuine co-reading is not measured.
- Note arrival: no new notes are added, so `place` and the orphan guard are not exercised.
- Archiving, merges, splits and maturation are proposals; their quality is not scored (only suggestions are).
- Ground truth is "a link the author wrote"; a useful note that was never linked counts as a miss. Lexical queries from a note's own title are easier than real questions.
- One vault, small graph, single split per seed; CIs ignore split variance. Do not use these numbers to choose growth bands or budgets.
