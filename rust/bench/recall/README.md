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
