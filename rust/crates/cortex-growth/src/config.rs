//! One config struct per mechanism, collected here. Every `enabled` flag
//! defaults to `false`: the default `GrowthConfig` changes nothing.
use crate::forget::ForgetConfig;
use crate::living::LivingConfig;
use crate::mature::MatureConfig;
use crate::place::PlaceConfig;
use crate::reinforce::ReinforceConfig;
use crate::restructure::RestructureConfig;
use crate::scaling::ScalingConfig;
use crate::suggest::SuggestConfig;

#[derive(Debug, Clone, Default)]
pub struct GrowthConfig {
    pub reinforce: ReinforceConfig,
    pub scaling: ScalingConfig,
    pub forget: ForgetConfig,
    pub place: PlaceConfig,
    pub living: LivingConfig,
    pub restructure: RestructureConfig,
    pub suggest: SuggestConfig,
    pub mature: MatureConfig,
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
        c.place.enabled = true;
        c.living.enabled = true;
        c.restructure.enabled = true;
        c.suggest.enabled = true;
        c.mature.enabled = true;
        c.mature.seed = seed;
        c.living.seed = seed;
        c.restructure.seed = seed;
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
