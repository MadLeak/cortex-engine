# Recall baseline (360 queries)

`cortex bench-recall` holds out 20% of a vault's links and asks 177 title queries and 177 summary queries (354 in all)
to recover them. No AI, no network: the same vault and seed give the same bytes.

```
cd rust && cargo build --release -p cortex-cli && cd ..
python rust/bench/recall/run_recall_bench.py <vault> --seed 1
```

It runs the benchmark twice and fails if the two runs differ, or if the numbers drift from `results/baseline.json`
for the same vault fingerprint and seed. Results: `results/recall-bench.md` (tables), `results/recall-bench.json`,
`results/baseline.json` (vault fingerprint, counts, hash of the result).

The committed baseline was taken on a copy of the Claude Cortex vault (479 notes, 771 links; private, not in the
repo). To compare on another vault, pass `--out` to a different folder. Title queries, baseline config: MRR 0.4211,
R@5 0.4940, R@10 0.5966, R@20 0.6995. No growth mechanism improves on it beyond its confidence interval.

## Python vs Rust on real queries

`compare_engines.py <vault copy> <queries.json>` runs both engines on queries taken from the owner's own history (the `query` of each `brief`/`ask`/`recall`, with the notes credited in the `finish` that closed that task as the relevant ones). The queries file is private and not committed; `results/compare-engines.json` holds only ranks.

2026-12-18, 58 queries on a copy of the Claude Cortex vault: Python hit@1 0.414, MRR 0.497; Rust hit@1 0.379, MRR 0.480; both find a relevant note in the top 5 for 60.3% of queries; the first relevant rank is identical in 56 of 58. The "relevant" notes are the ones the agent credited, a weak truth: the 40% with no hit are mostly notes reached by other paths.
