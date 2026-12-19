---
layer: 3
type: procedure
summary: "Launch a wave together, keep the parent out of the workers' scope, and take every result in before the next wave"
up: "[[Raphael Parallel]]"
---

## Content
1. A unit runs only after everything it depends on has passed.
2. At most 3 delegated workers per wave; the rest wait for the next.
3. No two writers on one path in a wave; a folder and a file inside it are one path. Delegated writers that run together each get their own worktree.
4. A unit with no writes gets a read-only worker.
5. Only the parent hands out work: a worker never starts workers.
6. While a wave runs, the parent writes nothing inside any worker's scope.
7. A unit that failed, was blocked or was inconclusive stops its dependants and goes back to the parent.

## Evidence
`tests/test_parallel.py`. Rule 6 comes from a live run on 2026-11-27 that returned a stale listing because the parent added a file mid-wave.
