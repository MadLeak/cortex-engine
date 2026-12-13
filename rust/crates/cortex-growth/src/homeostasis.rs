//! Homeostasis (7.4): a closed-loop controller that compares graph metrics
//! with target bands and tightens or loosens the growth knobs.
//!
//! Growth rate follows AIMD, as TCP congestion control does: while every
//! metric is inside its band the rate rises by a small constant
//! (additive increase); as soon as a brake metric leaves its band the rate
//! is multiplied by a factor below 1 (multiplicative decrease). The rate
//! scales the budget of new strong edges a cycle may admit, so growth backs
//! off quickly and recovers slowly.
//!
//! Besides the rate, each violation has its own response:
//!
//! | metric               | out of band | response                                |
//! |----------------------|-------------|-----------------------------------------|
//! | edge density         | high        | stricter FDR `alpha`, lower strength cap |
//! | strength Gini        | high        | much lower strength cap                  |
//! | modularity Q         | low         | request a full community pass           |
//! | orphan fraction      | high        | raise the low-degree suggestion boost    |
//! | proposal acceptance  | low         | stricter FDR `alpha` (propose less)      |
//!
//! Every number below is a configurable constant with a documented default;
//! the defaults are placeholders to be replaced by the values measured on
//! the real vaults (design doc, phase 0). Nothing is hard-wired.

/// Target bands. The controller acts when a metric crosses `margin` of its
/// limit, so that the limit itself is not reached.
#[derive(Debug, Clone)]
pub struct Bands {
    pub density_max: f64,
    pub gini_max: f64,
    pub q_min: f64,
    pub orphan_max: f64,
    /// Lowest tolerated mean acceptance of the owner (Beta posterior mean).
    pub acceptance_min: f64,
}

impl Default for Bands {
    fn default() -> Self {
        Self {
            density_max: 0.06,
            gini_max: 0.55,
            q_min: 0.30,
            orphan_max: 0.10,
            acceptance_min: 0.20,
        }
    }
}

#[derive(Debug, Clone)]
pub struct HomeostasisConfig {
    pub enabled: bool,
    pub bands: Bands,
    /// Below this many nodes the statistical layer stays out of the way
    /// (small vaults do not pay for it): the decision is neutral.
    pub min_nodes: usize,
    /// Fraction of a band limit at which the controller starts acting.
    pub margin: f64,
    /// Strong edges a cycle may admit at growth rate 1.0.
    pub base_edge_budget: usize,
    pub rate_init: f64,
    pub rate_min: f64,
    pub rate_max: f64,
    /// Additive increase per quiet cycle.
    pub additive: f64,
    /// Multiplicative decrease on a brake violation (0 < x < 1).
    pub decrease: f64,
    /// FDR level when nothing is wrong, and the floor it can be tightened to.
    pub alpha_base: f64,
    pub alpha_min: f64,
    pub alpha_tighten: f64,
    pub alpha_relax: f64,
    /// Strength-cap scale limits and steps.
    pub cap_min: f64,
    pub cap_tighten: f64,
    pub cap_relax: f64,
    pub orphan_boost_max: f64,
    /// Proposals needed before acceptance is trusted.
    pub min_evidence: usize,
    /// Weak-tie prunes allowed per cycle while density is over its margin.
    pub prune_budget: usize,
    /// An edge whose weaker end has less strength than this is exempt from
    /// the edge budget: growth is rationed at the top, never at the bottom,
    /// so braking cannot starve new notes (which would raise the Gini).
    pub nurture_strength: f64,
}

impl Default for HomeostasisConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bands: Bands::default(),
            min_nodes: 30,
            margin: 0.85,
            base_edge_budget: 40,
            rate_init: 0.5,
            rate_min: 0.05,
            rate_max: 1.0,
            additive: 0.05,
            decrease: 0.5,
            alpha_base: 0.05,
            alpha_min: 0.001,
            alpha_tighten: 0.7,
            alpha_relax: 1.1,
            cap_min: 0.3,
            cap_tighten: 0.9,
            cap_relax: 1.02,
            orphan_boost_max: 8.0,
            min_evidence: 10,
            prune_budget: 20,
            nurture_strength: 2.0,
        }
    }
}

/// What the controller reads each cycle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    pub n: usize,
    pub density: f64,
    pub gini: f64,
    pub q: f64,
    pub orphan_fraction: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Violation {
    DensityHigh,
    GiniHigh,
    QLow,
    OrphansHigh,
    AcceptanceLow,
}

/// What the controller tells the growth loop to do next cycle.
#[derive(Debug, Clone, PartialEq)]
pub struct Decision {
    /// False when the controller is off or the vault is too small.
    pub active: bool,
    pub rate: f64,
    pub alpha: f64,
    pub cap_scale: f64,
    pub orphan_boost: f64,
    pub full_pass: bool,
    pub violations: Vec<Violation>,
}

impl Decision {
    fn neutral(cfg: &HomeostasisConfig) -> Self {
        Self {
            active: false,
            rate: cfg.rate_max,
            alpha: cfg.alpha_base,
            cap_scale: 1.0,
            orphan_boost: 1.0,
            full_pass: false,
            violations: Vec::new(),
        }
    }

    /// Strong edges that may be admitted this cycle.
    pub fn edge_budget(&self, cfg: &HomeostasisConfig) -> usize {
        if !self.active {
            return usize::MAX;
        }
        ((self.rate * cfg.base_edge_budget as f64).ceil() as usize).max(1)
    }
}

#[derive(Debug, Clone)]
pub struct Controller {
    cfg: HomeostasisConfig,
    rate: f64,
    alpha: f64,
    cap_scale: f64,
    orphan_boost: f64,
    accepted: f64,
    rejected: f64,
}

impl Controller {
    pub fn new(cfg: HomeostasisConfig) -> Self {
        Self {
            rate: cfg.rate_init,
            alpha: cfg.alpha_base,
            cap_scale: 1.0,
            orphan_boost: 1.0,
            accepted: 1.0,
            rejected: 1.0,
            cfg,
        }
    }

    pub fn config(&self) -> &HomeostasisConfig {
        &self.cfg
    }

    /// Owner feedback on one proposal; updates a Beta(1, 1) prior.
    pub fn record_proposal(&mut self, accepted: bool) {
        if accepted {
            self.accepted += 1.0;
        } else {
            self.rejected += 1.0;
        }
    }

    /// Posterior mean acceptance, once enough proposals were seen.
    pub fn acceptance(&self) -> Option<f64> {
        let seen = (self.accepted + self.rejected - 2.0) as usize;
        (seen >= self.cfg.min_evidence).then(|| self.accepted / (self.accepted + self.rejected))
    }

    pub fn decision(&self) -> Decision {
        if !self.cfg.enabled {
            return Decision::neutral(&self.cfg);
        }
        Decision {
            active: true,
            rate: self.rate,
            alpha: self.alpha,
            cap_scale: self.cap_scale,
            orphan_boost: self.orphan_boost,
            full_pass: false,
            violations: Vec::new(),
        }
    }

    /// Reads the metrics and returns the decision for the next cycle.
    pub fn observe(&mut self, m: &Metrics) -> Decision {
        let c = &self.cfg;
        if !c.enabled || m.n < c.min_nodes {
            return Decision::neutral(c);
        }
        let b = &c.bands;
        let k = c.margin;
        let mut v = Vec::new();
        if m.density > b.density_max * k {
            v.push(Violation::DensityHigh);
        }
        if m.gini > b.gini_max * k {
            v.push(Violation::GiniHigh);
        }
        if m.q < b.q_min / k {
            v.push(Violation::QLow);
        }
        if m.orphan_fraction > b.orphan_max * k {
            v.push(Violation::OrphansHigh);
        }
        if self.acceptance().is_some_and(|a| a < b.acceptance_min) {
            v.push(Violation::AcceptanceLow);
        }
        let brake = v.iter().any(|x| {
            matches!(
                x,
                Violation::DensityHigh | Violation::GiniHigh | Violation::QLow
            )
        });
        // additive increase / multiplicative decrease of the growth rate
        self.rate = if brake {
            (self.rate * c.decrease).max(c.rate_min)
        } else {
            (self.rate + c.additive).min(c.rate_max)
        };
        if v.contains(&Violation::DensityHigh) {
            self.alpha = (self.alpha * c.alpha_tighten).max(c.alpha_min);
            self.cap_scale = (self.cap_scale * c.cap_tighten).max(c.cap_min);
        }
        if v.contains(&Violation::GiniHigh) {
            self.cap_scale = (self.cap_scale * c.cap_tighten * c.cap_tighten).max(c.cap_min);
        }
        if v.contains(&Violation::AcceptanceLow) {
            self.alpha = (self.alpha * c.alpha_tighten).max(c.alpha_min);
        }
        if v.contains(&Violation::OrphansHigh) {
            self.orphan_boost = (self.orphan_boost * 2.0).min(c.orphan_boost_max);
        } else {
            self.orphan_boost = (self.orphan_boost * 0.9).max(1.0);
        }
        let calm = !v.iter().any(|x| {
            matches!(
                x,
                Violation::DensityHigh | Violation::GiniHigh | Violation::AcceptanceLow
            )
        });
        if calm {
            self.alpha = (self.alpha * c.alpha_relax).min(c.alpha_base);
            self.cap_scale = (self.cap_scale * c.cap_relax).min(1.0);
        }
        Decision {
            active: true,
            rate: self.rate,
            alpha: self.alpha,
            cap_scale: self.cap_scale,
            orphan_boost: self.orphan_boost,
            full_pass: v.contains(&Violation::QLow),
            violations: v,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on() -> HomeostasisConfig {
        HomeostasisConfig {
            enabled: true,
            ..Default::default()
        }
    }

    fn fine() -> Metrics {
        Metrics {
            n: 200,
            density: 0.02,
            gini: 0.3,
            q: 0.6,
            orphan_fraction: 0.01,
        }
    }

    #[test]
    fn disabled_and_small_vaults_are_neutral() {
        let mut c = Controller::new(HomeostasisConfig::default());
        let d = c.observe(&Metrics {
            density: 9.0,
            ..fine()
        });
        assert!(!d.active && d.violations.is_empty());
        assert_eq!(d.edge_budget(&HomeostasisConfig::default()), usize::MAX);
        let mut c = Controller::new(on());
        let d = c.observe(&Metrics {
            n: 10,
            density: 9.0,
            ..fine()
        });
        assert!(!d.active);
    }

    #[test]
    fn rate_rises_additively_while_inside_the_bands() {
        let mut c = Controller::new(on());
        let r0 = c.decision().rate;
        let d1 = c.observe(&fine());
        let d2 = c.observe(&fine());
        assert!((d1.rate - (r0 + 0.05)).abs() < 1e-12);
        assert!((d2.rate - (r0 + 0.10)).abs() < 1e-12);
        for _ in 0..100 {
            c.observe(&fine());
        }
        assert_eq!(c.decision().rate, 1.0);
    }

    #[test]
    fn rate_halves_on_a_brake_violation_then_recovers_slowly() {
        let mut c = Controller::new(on());
        for _ in 0..20 {
            c.observe(&fine());
        }
        assert_eq!(c.decision().rate, 1.0);
        let d = c.observe(&Metrics {
            density: 0.2,
            ..fine()
        });
        assert!((d.rate - 0.5).abs() < 1e-12);
        assert!(d.violations.contains(&Violation::DensityHigh));
        assert!(d.alpha < 0.05 && d.cap_scale < 1.0);
        let d = c.observe(&fine());
        assert!((d.rate - 0.55).abs() < 1e-12);
        assert!(d.rate < 1.0);
    }

    #[test]
    fn each_metric_has_its_own_response() {
        let mut c = Controller::new(on());
        let d = c.observe(&Metrics {
            gini: 0.9,
            ..fine()
        });
        assert_eq!(d.violations, vec![Violation::GiniHigh]);
        assert!(d.cap_scale < 0.9);
        let d = c.observe(&Metrics { q: 0.05, ..fine() });
        assert_eq!(d.violations, vec![Violation::QLow]);
        assert!(d.full_pass);
        let d = c.observe(&Metrics {
            orphan_fraction: 0.5,
            ..fine()
        });
        assert_eq!(d.violations, vec![Violation::OrphansHigh]);
        assert!(d.orphan_boost >= 2.0);
        assert!((d.rate - c.decision().rate).abs() < 1e-12);
    }

    #[test]
    fn orphans_do_not_brake_the_rate() {
        let mut c = Controller::new(on());
        let r0 = c.decision().rate;
        let d = c.observe(&Metrics {
            orphan_fraction: 0.5,
            ..fine()
        });
        assert!(d.rate > r0);
    }

    #[test]
    fn rate_and_knobs_stay_inside_their_limits() {
        let mut c = Controller::new(on());
        for _ in 0..200 {
            c.observe(&Metrics {
                density: 1.0,
                gini: 1.0,
                orphan_fraction: 1.0,
                ..fine()
            });
        }
        let d = c.decision();
        assert!((d.rate - 0.05).abs() < 1e-12);
        assert!((d.alpha - 0.001).abs() < 1e-12);
        assert!((d.cap_scale - 0.3).abs() < 1e-12);
        assert!((d.orphan_boost - 8.0).abs() < 1e-12);
        for _ in 0..500 {
            c.observe(&fine());
        }
        let d = c.decision();
        assert_eq!(d.rate, 1.0);
        assert!((d.alpha - 0.05).abs() < 1e-12);
        assert_eq!(d.cap_scale, 1.0);
        assert_eq!(d.orphan_boost, 1.0);
    }

    #[test]
    fn acceptance_learns_from_the_owner() {
        let mut c = Controller::new(on());
        assert!(c.acceptance().is_none());
        for _ in 0..20 {
            c.record_proposal(false);
        }
        let a = c.acceptance().unwrap();
        assert!(a < 0.1);
        let d = c.observe(&fine());
        assert!(d.violations.contains(&Violation::AcceptanceLow));
        assert!(d.alpha < 0.05);
        for _ in 0..200 {
            c.record_proposal(true);
        }
        assert!(c.acceptance().unwrap() > 0.8);
    }

    #[test]
    fn budget_follows_the_rate() {
        let cfg = on();
        let mut d = Controller::new(cfg.clone()).decision();
        d.rate = 1.0;
        assert_eq!(d.edge_budget(&cfg), 40);
        d.rate = 0.05;
        assert_eq!(d.edge_budget(&cfg), 2);
    }
}
