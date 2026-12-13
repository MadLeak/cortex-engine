//! Node strength (sum of incident edge weights) with a per-node cap.

#[derive(Debug, Clone)]
pub struct StrengthConfig {
    pub enabled: bool,
    /// Per-node cap on the strength; `f64::INFINITY` disables the cap.
    pub cap: f64,
    /// Divide by the largest capped strength so values fall in [0, 1].
    pub normalize: bool,
}

impl Default for StrengthConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            cap: f64::INFINITY,
            normalize: false,
        }
    }
}

/// Strength of each of the `n` nodes over undirected weighted edges
/// `(u, v, w)`: `min(sum of incident weights, cap)`, optionally normalised
/// by the maximum. Self-loops and out-of-range or non-positive-weight edges
/// are ignored. Empty when disabled.
pub fn strength(n: usize, edges: &[(usize, usize, f64)], cfg: &StrengthConfig) -> Vec<f64> {
    if !cfg.enabled {
        return Vec::new();
    }
    let mut s = vec![0.0f64; n];
    for &(u, v, w) in edges {
        if u != v && u < n && v < n && w > 0.0 {
            s[u] += w;
            s[v] += w;
        }
    }
    for x in &mut s {
        *x = x.min(cfg.cap);
    }
    if cfg.normalize {
        let max = s.iter().copied().fold(0.0f64, f64::max);
        if max > 0.0 {
            for x in &mut s {
                *x /= max;
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_caps_and_normalizes() {
        let e = [(0, 1, 2.0), (0, 2, 3.0), (0, 3, 5.0), (1, 2, 1.0)];
        let raw = strength(4, &e, &StrengthConfig::default());
        assert_eq!(raw, vec![10.0, 3.0, 4.0, 5.0]);
        let capped = strength(
            4,
            &e,
            &StrengthConfig {
                cap: 6.0,
                ..StrengthConfig::default()
            },
        );
        assert_eq!(capped, vec![6.0, 3.0, 4.0, 5.0]);
        let norm = strength(
            4,
            &e,
            &StrengthConfig {
                cap: 5.0,
                normalize: true,
                enabled: true,
            },
        );
        assert_eq!(norm, vec![1.0, 0.6, 0.8, 1.0]);
    }

    #[test]
    fn ignores_bad_edges_and_disabled() {
        let e = [(0, 0, 9.0), (0, 5, 1.0), (0, 1, -1.0), (0, 1, 1.0)];
        assert_eq!(strength(2, &e, &StrengthConfig::default()), vec![1.0, 1.0]);
        let off = StrengthConfig {
            enabled: false,
            ..StrengthConfig::default()
        };
        assert!(strength(2, &e, &off).is_empty());
    }
}
