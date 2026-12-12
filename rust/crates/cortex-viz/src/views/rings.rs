//! Concentric-ring packing shared by the target and ego views. Nodes have
//! radius 1 in ring units and the chord between neighbours on a ring is at
//! least `CHORD`, adjacent rings are `SPACING` apart, so nothing overlaps for
//! any node radius up to 1.
use std::f64::consts::PI;

pub const CHORD: f64 = 2.2;
pub const SPACING: f64 = 2.4;

/// How many nodes fit on a ring of radius `rho`.
pub fn capacity(rho: f64) -> usize {
    if rho <= CHORD / 2.0 {
        return 1;
    }
    let a = (CHORD / (2.0 * rho)).min(1.0).asin();
    ((PI / a).floor() as usize).max(1)
}

/// Smallest radius at which `m` nodes fit on a ring.
pub fn radius_for(m: usize) -> f64 {
    if m <= 1 {
        0.0
    } else {
        CHORD / (2.0 * (PI / m as f64).sin()) * 1.0001
    }
}

/// Angle of the `k`-th of `m` nodes of a ring, with a ring `phase`.
pub fn angle(k: usize, m: usize, phase: f64) -> f64 {
    2.0 * PI * k as f64 / m.max(1) as f64 + phase
}

/// Position in the unit box of a point at (`rho`, `theta`) of a layout scaled by `s`.
pub fn to_box(rho: f64, theta: f64, s: f64) -> [f64; 2] {
    [0.5 + s * rho * theta.cos(), 0.5 + s * rho * theta.sin()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_never_overlaps() {
        for j in 1..30 {
            let rho = j as f64 * SPACING;
            let m = capacity(rho);
            if m > 1 {
                let chord = 2.0 * rho * (PI / m as f64).sin();
                assert!(chord >= CHORD - 1e-9, "ring {j}: {chord}");
            }
            assert!(radius_for(m) <= rho + 1e-6, "ring {j}");
        }
    }
}
