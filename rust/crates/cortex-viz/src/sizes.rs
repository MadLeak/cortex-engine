//! Node size from importance, with caps so no node is disproportionate (plan 6b).
//!
//! Importance enters as a percentile, never as a raw score, so the biggest
//! node is at most `1 / MIN_RATIO` times the radius of the smallest and the
//! total area of all nodes never passes `PHI` of the drawing surface.
use std::f64::consts::PI;

/// Largest share of the surface that nodes may cover.
pub const PHI: f64 = 0.25;
/// Smallest radius as a fraction of the largest.
pub const MIN_RATIO: f64 = 0.3;
/// Absolute cap of a node radius in the unit box, so tiny vaults do not get giant dots.
pub const PLANAR_CAP: f64 = 0.05;

/// Largest radius allowed for `n` nodes in the unit box: `N pi r^2 <= PHI`.
pub fn planar_cap(n: usize) -> f64 {
    if n == 0 {
        return PLANAR_CAP;
    }
    (PHI / (n as f64 * PI)).sqrt().min(PLANAR_CAP)
}

/// Largest radius on a sphere of radius `big_r`: `r = 2 R sqrt(phi / N)`.
pub fn sphere_cap(big_r: f64, n: usize) -> f64 {
    if n == 0 {
        return 0.0;
    }
    2.0 * big_r * (PHI / n as f64).sqrt()
}

/// `r = r_min + (r_cap - r_min) sqrt(p)` with `r_min = MIN_RATIO r_cap`, for a percentile `p` in `[0, 1]`.
pub fn node_radius(p: f64, r_cap: f64) -> f64 {
    let r_min = MIN_RATIO * r_cap;
    r_min + (r_cap - r_min) * p.clamp(0.0, 1.0).sqrt()
}

/// Area-proportional radius of a community of `size` of at most `size_max` notes (`5 sqrt(size)` shape, capped).
pub fn community_radius(size: usize, size_max: usize, r_cap: f64) -> f64 {
    let f = (size as f64 / size_max.max(1) as f64).sqrt();
    (r_cap * f).max(MIN_RATIO * r_cap)
}

/// Planet radius `R(N) = Rmin + (Rmax - Rmin) u(N)` with `u` the log position of `N` between the
/// constellation's smallest and largest cortex; `Rmax / Rmin = 1.8`.
pub fn planet_radius(n: usize, n_min: usize, n_max: usize) -> f64 {
    const R_MIN: f64 = 1.0;
    const R_MAX: f64 = 1.8;
    let ln = |x: usize| (1.0 + x as f64).ln();
    let u = if n_max > n_min {
        (ln(n) - ln(n_min)) / (ln(n_max) - ln(n_min))
    } else {
        0.5
    };
    R_MIN + (R_MAX - R_MIN) * u.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radius_is_capped_and_monotone() {
        let cap = planar_cap(100);
        assert!(cap <= PLANAR_CAP);
        let lo = node_radius(0.0, cap);
        let hi = node_radius(1.0, cap);
        assert!((hi - cap).abs() < 1e-12);
        assert!((lo / hi - MIN_RATIO).abs() < 1e-12);
        assert!(node_radius(0.5, cap) > lo && node_radius(0.5, cap) < hi);
    }

    #[test]
    fn total_area_stays_under_the_budget() {
        for n in [10usize, 200, 5000] {
            let cap = planar_cap(n);
            assert!(n as f64 * PI * cap * cap <= PHI + 1e-12);
        }
    }

    #[test]
    fn planet_ratio_is_bounded() {
        let a = planet_radius(10, 10, 5000);
        let b = planet_radius(5000, 10, 5000);
        assert!(b / a <= 1.8 + 1e-12 && b > a);
        assert!((planet_radius(7, 7, 7) - 1.4).abs() < 1e-12);
    }
}
