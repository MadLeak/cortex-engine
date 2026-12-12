//! Force-directed layout (Fruchterman-Reingold) whose repulsion is the
//! Barnes-Hut approximation over a quadtree/octree, so one iteration costs
//! O(n log n + m) instead of O(n^2). Also a collision pass that removes node
//! overlaps using a uniform grid.
//!
//! Everything is a pure function of its inputs: the same seed gives the same
//! bytes. `ops` counts the elementary steps (pair tests, edge pulls) so tests
//! can check the cost curve without timing anything.

/// Region the nodes live in: the cube/square `[lo, hi]^D`, or the sphere of
/// radius `hi` when `sphere` is set (then `lo` is `-hi`).
#[derive(Debug, Clone, Copy)]
pub struct Domain {
    pub lo: f64,
    pub hi: f64,
    pub sphere: bool,
    /// Solid ball of radius `hi` centred on the origin (3D force view).
    pub ball: bool,
}

/// Uniform grid over `[lo, hi]^D`; cells are at least `hint` wide.
pub struct Grid<const D: usize> {
    dims: usize,
    lo: f64,
    cell: f64,
    start: Vec<usize>,
    order: Vec<usize>,
}

impl<const D: usize> Grid<D> {
    pub fn build(pos: &[[f64; D]], lo: f64, hi: f64, hint: f64) -> Self {
        let cap = if D >= 3 { 40 } else { 512 };
        let span = (hi - lo).max(1e-9);
        let dims = ((span / hint.max(1e-9)).floor() as usize).clamp(1, cap);
        let cell = span / dims as f64;
        let mut g = Grid {
            dims,
            lo,
            cell,
            start: Vec::new(),
            order: Vec::new(),
        };
        let total = dims.pow(D as u32);
        let mut counts = vec![0usize; total + 1];
        let flat: Vec<usize> = pos.iter().map(|p| g.flat(g.cell_of(p))).collect();
        for &c in &flat {
            counts[c + 1] += 1;
        }
        for i in 0..total {
            counts[i + 1] += counts[i];
        }
        let mut next = counts.clone();
        let mut order = vec![0usize; pos.len()];
        for (i, &c) in flat.iter().enumerate() {
            order[next[c]] = i;
            next[c] += 1;
        }
        g.start = counts;
        g.order = order;
        g
    }

    fn cell_of(&self, p: &[f64; D]) -> [usize; D] {
        let mut c = [0usize; D];
        for d in 0..D {
            let x = ((p[d] - self.lo) / self.cell).floor();
            c[d] = if x.is_finite() && x > 0.0 {
                (x as usize).min(self.dims - 1)
            } else {
                0
            };
        }
        c
    }

    fn flat(&self, c: [usize; D]) -> usize {
        c.iter().fold(0, |acc, &x| acc * self.dims + x)
    }

    /// Calls `f(j)` for every point in the cell of `p` and its neighbours, ascending by cell then index.
    pub fn neighbours(&self, p: &[f64; D], mut f: impl FnMut(usize)) {
        let base = self.cell_of(p);
        for code in 0..3usize.pow(D as u32) {
            let mut c = [0usize; D];
            let mut rest = code;
            let mut ok = true;
            for d in 0..D {
                let off = (rest % 3) as isize - 1;
                rest /= 3;
                let x = base[d] as isize + off;
                if x < 0 || x >= self.dims as isize {
                    ok = false;
                    break;
                }
                c[d] = x as usize;
            }
            if !ok {
                continue;
            }
            let cell = self.flat(c);
            for &j in &self.order[self.start[cell]..self.start[cell + 1]] {
                f(j);
            }
        }
    }
}

/// A deterministic unit-ish direction for two coincident points.
fn nudge<const D: usize>(i: usize, j: usize) -> [f64; D] {
    let mut v = [0.0; D];
    let mut norm = 0.0;
    for (d, x) in v.iter_mut().enumerate() {
        let h = (i as u64)
            .wrapping_mul(0x9E37_79B9)
            .wrapping_add((j as u64).wrapping_mul(0x85EB_CA6B))
            .wrapping_add((d as u64 + 1).wrapping_mul(0xC2B2_AE35));
        *x = ((h >> 5) % 2001) as f64 / 1000.0 - 1.0;
        norm += *x * *x;
    }
    let norm = norm.sqrt().max(1e-9);
    for x in &mut v {
        *x /= norm;
    }
    v
}

fn project<const D: usize>(p: &mut [f64; D], dom: &Domain) {
    if dom.sphere {
        let r = p.iter().map(|x| x * x).sum::<f64>().sqrt();
        if r < 1e-12 {
            p[0] = dom.hi;
        } else {
            for x in p.iter_mut() {
                *x *= dom.hi / r;
            }
        }
    } else if dom.ball {
        let r = p.iter().map(|x| x * x).sum::<f64>().sqrt();
        if r > dom.hi {
            for x in p.iter_mut() {
                *x *= dom.hi / r;
            }
        }
    } else {
        for x in p.iter_mut() {
            *x = x.clamp(dom.lo, dom.hi);
        }
    }
}

/// Barnes-Hut tree over `D` dimensions (2^D children per cell).
struct Bh<const D: usize> {
    nodes: Vec<BhNode<D>>,
}

struct BhNode<const D: usize> {
    size: f64,
    mass: f64,
    com: [f64; D],
    /// Child cells (empty for a leaf).
    kids: Vec<usize>,
    /// Points of a leaf.
    points: Vec<usize>,
}

/// Opening angle: a cell is summarised by its centre of mass when `size / distance < THETA`.
const THETA: f64 = 0.9;
const MAX_DEPTH: usize = 24;

impl<const D: usize> Bh<D> {
    fn build(pos: &[[f64; D]], lo: f64, span: f64) -> Self {
        let mut t = Bh { nodes: Vec::new() };
        let mut idx: Vec<usize> = (0..pos.len()).collect();
        t.node(pos, &mut idx, [lo; D], span.max(1e-9), 0);
        t
    }

    fn node(
        &mut self,
        pos: &[[f64; D]],
        idx: &mut [usize],
        corner: [f64; D],
        size: f64,
        depth: usize,
    ) -> usize {
        let id = self.nodes.len();
        let mass = idx.len() as f64;
        let mut com = [0.0; D];
        for &i in idx.iter() {
            for c in 0..D {
                com[c] += pos[i][c] / mass;
            }
        }
        self.nodes.push(BhNode {
            size,
            mass,
            com,
            kids: Vec::new(),
            points: Vec::new(),
        });
        if idx.len() <= 1 || depth >= MAX_DEPTH {
            self.nodes[id].points = idx.to_vec();
            return id;
        }
        let half = size / 2.0;
        let bucket = |i: usize| {
            let mut b = 0usize;
            for c in 0..D {
                if pos[i][c] >= corner[c] + half {
                    b |= 1 << c;
                }
            }
            b
        };
        let mut counts = vec![0usize; (1 << D) + 1];
        for &i in idx.iter() {
            counts[bucket(i) + 1] += 1;
        }
        for b in 0..(1 << D) {
            counts[b + 1] += counts[b];
        }
        let mut next = counts.clone();
        let mut sorted = vec![0usize; idx.len()];
        for &i in idx.iter() {
            let b = bucket(i);
            sorted[next[b]] = i;
            next[b] += 1;
        }
        idx.copy_from_slice(&sorted);
        let mut kids = Vec::new();
        for b in 0..(1 << D) {
            let (a, z) = (counts[b], counts[b + 1]);
            if a == z {
                continue;
            }
            let mut c0 = corner;
            for (c, x) in c0.iter_mut().enumerate() {
                if b & (1 << c) != 0 {
                    *x += half;
                }
            }
            kids.push(self.node(pos, &mut idx[a..z], c0, half, depth + 1));
        }
        self.nodes[id].kids = kids;
        id
    }

    /// Adds the repulsion on point `i` to `disp`; returns the number of interactions.
    fn repel(&self, i: usize, pos: &[[f64; D]], k: f64, disp: &mut [f64; D]) -> u64 {
        let mut ops = 0u64;
        let mut stack = vec![0usize];
        while let Some(id) = stack.pop() {
            let nd = &self.nodes[id];
            if nd.kids.is_empty() {
                for &j in &nd.points {
                    if j == i {
                        continue;
                    }
                    ops += 1;
                    push_away(i, j, &pos[i], &pos[j], 1.0, k, disp);
                }
                continue;
            }
            let mut d2 = 0.0;
            for c in 0..D {
                d2 += (pos[i][c] - nd.com[c]).powi(2);
            }
            if nd.size * nd.size < THETA * THETA * d2 {
                ops += 1;
                push_away(i, usize::MAX, &pos[i], &nd.com, nd.mass, k, disp);
            } else {
                stack.extend(nd.kids.iter().rev());
            }
        }
        ops
    }
}

/// Adds `mass * k^2 / d` along the direction from `from` to `me` (a nudge when they coincide).
fn push_away<const D: usize>(
    i: usize,
    j: usize,
    me: &[f64; D],
    from: &[f64; D],
    mass: f64,
    k: f64,
    disp: &mut [f64; D],
) {
    let mut diff = [0.0; D];
    let mut d2 = 0.0;
    for c in 0..D {
        diff[c] = me[c] - from[c];
        d2 += diff[c] * diff[c];
    }
    if d2 < 1e-18 {
        diff = nudge::<D>(i, j);
        for x in &mut diff {
            *x *= 1e-3;
        }
        d2 = 1e-6;
    }
    let f = mass * k * k / d2;
    for c in 0..D {
        disp[c] += diff[c] * f;
    }
}

/// Fruchterman-Reingold from `init` with ideal edge length `k` (`sqrt(area / n)` for a
/// planar domain, `sqrt(surface / n)` on a sphere).
/// Returns the final positions and the op count.
pub fn force_layout<const D: usize>(
    init: Vec<[f64; D]>,
    edges: &[(usize, usize, f64)],
    dom: &Domain,
    iterations: usize,
    k: f64,
) -> (Vec<[f64; D]>, u64) {
    let n = init.len();
    let mut pos = init;
    let mut ops = 0u64;
    if n < 2 {
        for p in &mut pos {
            project(p, dom);
        }
        return (pos, ops);
    }
    let span = dom.hi - dom.lo;
    let t0 = 0.1 * span;
    let centre = (dom.lo + dom.hi) / 2.0;
    for p in &mut pos {
        project(p, dom);
    }
    for it in 0..iterations {
        let t = t0 * (1.0 - it as f64 / iterations as f64) + 1e-4 * span;
        let mut disp = vec![[0.0f64; D]; n];
        let tree = Bh::build(&pos, dom.lo, span);
        for (i, d) in disp.iter_mut().enumerate() {
            ops += tree.repel(i, &pos, k, d);
        }
        for &(a, b, w) in edges {
            ops += 1;
            let mut diff = [0.0; D];
            let mut d2 = 0.0;
            for c in 0..D {
                diff[c] = pos[a][c] - pos[b][c];
                d2 += diff[c] * diff[c];
            }
            let d = d2.sqrt();
            let wn = 1.0 + 0.5 * w.max(1.0).ln();
            let f = d * wn / k;
            for c in 0..D {
                let step = diff[c] * f;
                disp[a][c] -= step;
                disp[b][c] += step;
            }
        }
        for i in 0..n {
            if !dom.sphere {
                for c in 0..D {
                    // A ball needs a stronger pull to the centre, or the cloud
                    // ends up a hollow shell against the wall.
                    // Balances the summed repulsion (about n k^2 / R) at R = 0.7.
                    let g = if dom.ball {
                        n as f64 * k * span / 0.5
                    } else {
                        1.0
                    };
                    disp[i][c] -= (pos[i][c] - centre) * g * k / span;
                }
            }
            let len = disp[i].iter().map(|x| x * x).sum::<f64>().sqrt();
            if len > 1e-15 {
                let s = len.min(t) / len;
                for c in 0..D {
                    pos[i][c] += disp[i][c] * s;
                }
            }
            project(&mut pos[i], dom);
        }
    }
    (pos, ops)
}

/// Relative overlap `(ri + rj - d) / (ri + rj)` of the worst pair (0 when none touch). O(n^2); for tests.
pub fn max_overlap(pos: &[[f64; 2]], radii: &[f64]) -> f64 {
    let mut worst = 0.0f64;
    for i in 0..pos.len() {
        for j in i + 1..pos.len() {
            let d = ((pos[i][0] - pos[j][0]).powi(2) + (pos[i][1] - pos[j][1]).powi(2)).sqrt();
            let s = radii[i] + radii[j];
            worst = worst.max((s - d) / s);
        }
    }
    worst
}

/// Pushes overlapping discs apart (and back inside `[lo, hi]`) until none
/// overlaps more than `1e-6` of its size or `max_iter` sweeps ran. Returns the op count.
pub fn resolve_overlaps(
    pos: &mut [[f64; 2]],
    radii: &[f64],
    lo: f64,
    hi: f64,
    gap: f64,
    max_iter: usize,
) -> u64 {
    let n = pos.len();
    let mut ops = 0u64;
    if n < 2 {
        return ops;
    }
    let rmax = radii.iter().cloned().fold(0.0, f64::max);
    for _ in 0..max_iter {
        let grid = Grid::build(pos, lo, hi, 2.0 * rmax + gap);
        let mut worst = 0.0f64;
        for i in 0..n {
            let pi = pos[i];
            let mut moves: Vec<usize> = Vec::new();
            grid.neighbours(&pi, |j| {
                if j > i {
                    moves.push(j);
                }
            });
            for j in moves {
                ops += 1;
                let mut dx = pos[i][0] - pos[j][0];
                let mut dy = pos[i][1] - pos[j][1];
                let mut d = (dx * dx + dy * dy).sqrt();
                let need = radii[i] + radii[j] + gap;
                if d >= need {
                    continue;
                }
                if d < 1e-12 {
                    let v = nudge::<2>(i, j);
                    dx = v[0];
                    dy = v[1];
                    d = 1e-12;
                    pos[i][0] += dx * 1e-9;
                    pos[i][1] += dy * 1e-9;
                    dx = pos[i][0] - pos[j][0];
                    dy = pos[i][1] - pos[j][1];
                    d = (dx * dx + dy * dy).sqrt().max(d);
                }
                worst = worst.max((need - d) / need);
                let push = (need - d) / 2.0 * 1.02;
                let (ux, uy) = (dx / d, dy / d);
                pos[i][0] += ux * push;
                pos[i][1] += uy * push;
                pos[j][0] -= ux * push;
                pos[j][1] -= uy * push;
            }
        }
        for (p, &r) in pos.iter_mut().zip(radii) {
            p[0] = p[0].clamp(lo + r.min((hi - lo) / 2.0), hi - r.min((hi - lo) / 2.0));
            p[1] = p[1].clamp(lo + r.min((hi - lo) / 2.0), hi - r.min((hi - lo) / 2.0));
        }
        if worst < 1e-6 {
            break;
        }
    }
    ops
}
