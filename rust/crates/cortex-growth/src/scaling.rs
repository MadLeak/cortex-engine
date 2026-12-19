//! Synaptic scaling (7.2): the total strength of every node has a cap per
//! layer; the closer a node is to its cap, the less a reinforcement counts,
//! and none counts past it. O(1) per node, so hubs cannot accumulate links.
use crate::wgraph::{Ops, WeightedGraph};

#[derive(Debug, Clone)]
pub struct ScalingConfig {
    pub enabled: bool,
    /// Strength cap of layers L1, L2, L3 (index 0..2). Higher layers are
    /// naturally more connected, so their cap is larger.
    pub caps: [f64; 3],
    /// `enforce` only shrinks a node whose strength exceeds its cap times
    /// this slack (hysteresis, so that a guard link or a small overshoot does
    /// not trigger a shrink every cycle).
    pub enforce_slack: f64,
    /// `enforce` never shrinks an edge below this weight (the edge floor of
    /// the strong graph), so scaling cannot orphan a note; 0 disables.
    pub keep_floor: f64,
}

impl Default for ScalingConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            caps: [24.0, 16.0, 10.0],
            enforce_slack: 1.15,
            keep_floor: 0.5,
        }
    }
}

impl ScalingConfig {
    /// Cap of a layer (1..=3; anything else is treated as L3), times the
    /// homeostasis `scale`.
    pub fn cap_for(&self, layer: u8, scale: f64) -> f64 {
        self.caps[(layer.clamp(1, 3) - 1) as usize] * scale
    }

    /// Reinforcement actually applied to an edge between nodes with the
    /// given `(strength, layer)`: `delta` times the smaller headroom
    /// fraction, never more than the remaining capacity of either end.
    /// Returns `delta` unchanged when disabled.
    pub fn scaled_delta(&self, delta: f64, u: (f64, u8), v: (f64, u8), scale: f64) -> f64 {
        if !self.enabled {
            return delta;
        }
        let room = |(s, l): (f64, u8)| {
            let cap = self.cap_for(l, scale);
            ((cap - s).max(0.0), (1.0 - s / cap).clamp(0.0, 1.0))
        };
        let (ru, hu) = room(u);
        let (rv, hv) = room(v);
        (delta * hu.min(hv)).min(ru).min(rv).max(0.0)
    }

    /// Brings every node back under its cap by shrinking its incident edges
    /// proportionally (one deterministic pass over `nodes`). Returns how
    /// many nodes were above their cap. No-op when disabled.
    pub fn enforce(
        &self,
        g: &mut WeightedGraph,
        layers: &[u8],
        nodes: &[usize],
        scale: f64,
        ops: &mut Ops,
        on_change: &mut dyn FnMut(usize, usize, f64, f64),
    ) -> usize {
        if !self.enabled {
            return 0;
        }
        let mut hit = 0;
        for &u in nodes {
            let cap = self.cap_for(layers[u], scale);
            let s = g.strength(u);
            if s > cap * self.enforce_slack {
                hit += 1;
                let k = cap / s;
                let ns: Vec<(usize, f64)> = g.neighbors(u).iter().map(|(&v, &w)| (v, w)).collect();
                ops.add(ns.len());
                for (v, w) in ns {
                    let nw = (w * k).max(w.min(self.keep_floor));
                    g.set_weight(u, v, nw);
                    on_change(u, v, w, nw);
                }
            }
        }
        hit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on() -> ScalingConfig {
        ScalingConfig {
            enabled: true,
            caps: [20.0, 10.0, 10.0],
            enforce_slack: 1.0,
            keep_floor: 0.0,
        }
    }

    #[test]
    fn disabled_passes_through() {
        assert_eq!(
            ScalingConfig::default().scaled_delta(1.0, (999.0, 3), (0.0, 3), 1.0),
            1.0
        );
    }

    #[test]
    fn delta_shrinks_with_fill_and_stops_at_cap() {
        let c = on();
        let d0 = c.scaled_delta(1.0, (0.0, 3), (0.0, 3), 1.0);
        let d5 = c.scaled_delta(1.0, (5.0, 3), (0.0, 3), 1.0);
        let d9 = c.scaled_delta(1.0, (9.5, 3), (0.0, 3), 1.0);
        assert!((d0 - 1.0).abs() < 1e-12);
        assert!((d5 - 0.5).abs() < 1e-12);
        assert!(d9 < d5 && d9 > 0.0 && d9 <= 0.5);
        assert_eq!(c.scaled_delta(1.0, (10.0, 3), (0.0, 3), 1.0), 0.0);
        // never exceeds the remaining room, whatever delta is
        assert!(c.scaled_delta(100.0, (9.0, 3), (0.0, 3), 1.0) <= 1.0);
    }

    #[test]
    fn layer_and_scale_change_the_cap() {
        let c = on();
        assert_eq!(c.cap_for(1, 1.0), 20.0);
        assert_eq!(c.cap_for(3, 0.5), 5.0);
        assert_eq!(c.cap_for(9, 1.0), 10.0);
    }

    #[test]
    fn repeated_reinforcement_converges_below_cap() {
        let c = on();
        let mut g = WeightedGraph::new(8);
        let layers = vec![3u8; 8];
        for round in 0..200 {
            let v = 1 + round % 7;
            let d = c.scaled_delta(1.0, (g.strength(0), 3), (g.strength(v), 3), 1.0);
            g.add_weight(0, v, d);
        }
        assert!(g.strength(0) <= 10.0 + 1e-9);
        assert!(g.strength(0) > 9.0);
        let _ = layers;
    }

    #[test]
    fn enforce_shrinks_only_the_offenders() {
        let c = on();
        let mut g = WeightedGraph::new(4);
        g.set_weight(0, 1, 8.0);
        g.set_weight(0, 2, 8.0);
        g.set_weight(2, 3, 1.0);
        let layers = vec![3u8; 4];
        let mut changes = 0;
        let n = c.enforce(
            &mut g,
            &layers,
            &[0, 1, 2, 3],
            1.0,
            &mut Ops::default(),
            &mut |_, _, _, _| changes += 1,
        );
        assert!(changes >= 2);
        assert!(n >= 1);
        for u in 0..4 {
            assert!(g.strength(u) <= 10.0 + 1e-9, "{u}");
        }
        assert!((g.weight(0, 1) - 5.0).abs() < 1e-9 || g.weight(0, 1) < 8.0);
    }
}
