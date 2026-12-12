//! One config struct per mechanism, collected here. Every `enabled` flag
//! defaults to `false`: the default `GrowthConfig` changes nothing.
use crate::forget::ForgetConfig;
use crate::reinforce::ReinforceConfig;
use crate::scaling::ScalingConfig;

#[derive(Debug, Clone, Default)]
pub struct GrowthConfig {
    pub reinforce: ReinforceConfig,
    pub scaling: ScalingConfig,
    pub forget: ForgetConfig,
    pub seed: u64,
}

impl GrowthConfig {
    /// Every mechanism on, with the documented defaults, all seeded from
    /// `seed`.
    pub fn all_on(seed: u64) -> Self {
        let mut c = Self {
            seed,
            ..Default::default()
        };
        c.reinforce.enabled = true;
        c.scaling.enabled = true;
        c.forget.enabled = true;
        c.reinforce.seed = seed;
        c.forget.seed = seed;
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_all_off() {
        let c = GrowthConfig::default();
        assert!(!c.reinforce.enabled && !c.scaling.enabled && !c.forget.enabled);
    }

    #[test]
    fn all_on_turns_everything_on() {
        let c = GrowthConfig::all_on(3);
        assert!(c.reinforce.enabled && c.scaling.enabled && c.forget.enabled);
        assert_eq!(c.reinforce.seed, 3);
    }
}
