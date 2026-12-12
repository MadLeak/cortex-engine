//! Exact binomial null for count statistics, sampled with the shared seeded
//! generator so that p-values come from `cortex_stats::null::empirical_p`.
use cortex_stats::rng::Rng;

/// Binomial(n, p) distribution as a cumulative table.
#[derive(Debug, Clone)]
pub struct Binomial {
    cdf: Vec<f64>,
}

impl Binomial {
    pub fn new(n: usize, p: f64) -> Self {
        let p = p.clamp(0.0, 1.0 - 1e-12);
        let q = 1.0 - p;
        let mut pmf = q.powi(n as i32);
        let mut acc = 0.0;
        let mut cdf = Vec::with_capacity(n + 1);
        for k in 0..=n {
            acc += pmf;
            cdf.push(acc.min(1.0));
            if k < n && q > 0.0 {
                pmf *= (n - k) as f64 / (k + 1) as f64 * p / q;
            }
        }
        if let Some(last) = cdf.last_mut() {
            *last = 1.0;
        }
        Self { cdf }
    }

    /// Mean `n p`.
    pub fn mean(&self) -> f64 {
        let mut prev = 0.0;
        let mut m = 0.0;
        for (k, &c) in self.cdf.iter().enumerate() {
            m += k as f64 * (c - prev);
            prev = c;
        }
        m
    }

    /// Exact upper tail `P(X >= k)`.
    pub fn sf_ge(&self, k: usize) -> f64 {
        if k == 0 {
            1.0
        } else if k > self.cdf.len() - 1 {
            0.0
        } else {
            (1.0 - self.cdf[k - 1]).max(0.0)
        }
    }

    /// One draw by inversion.
    pub fn sample(&self, rng: &mut Rng) -> usize {
        let u = rng.next_f64();
        self.cdf.partition_point(|&c| c < u).min(self.cdf.len() - 1)
    }

    /// `b` draws as floats, for `empirical_p`.
    pub fn samples(&self, b: usize, seed: u64) -> Vec<f64> {
        let mut rng = Rng::new(seed);
        (0..b).map(|_| self.sample(&mut rng) as f64).collect()
    }
}

/// Mixes a base seed with two indices (splitmix64 steps), so that the seed
/// of a test depends only on what is tested, not on the order of testing.
pub fn derive_seed(base: u64, a: usize, b: usize) -> u64 {
    let mut x = base ^ (a as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= (b as u64).wrapping_mul(0x94D0_49BB_1331_11EB);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_matches_closed_form() {
        let b = Binomial::new(4, 0.5);
        assert!((b.sf_ge(0) - 1.0).abs() < 1e-12);
        assert!((b.sf_ge(1) - 15.0 / 16.0).abs() < 1e-12);
        assert!((b.sf_ge(4) - 1.0 / 16.0).abs() < 1e-12);
        assert_eq!(b.sf_ge(5), 0.0);
        assert!((b.mean() - 2.0).abs() < 1e-12);
    }

    #[test]
    fn samples_have_the_right_mean_and_are_seeded() {
        let b = Binomial::new(50, 0.2);
        let s = b.samples(4000, 7);
        let mean = s.iter().sum::<f64>() / s.len() as f64;
        assert!((mean - 10.0).abs() < 0.3, "{mean}");
        assert_eq!(s, b.samples(4000, 7));
        assert_ne!(s, b.samples(4000, 8));
    }

    #[test]
    fn derived_seeds_differ() {
        assert_ne!(derive_seed(1, 2, 3), derive_seed(1, 3, 2));
        assert_eq!(derive_seed(1, 2, 3), derive_seed(1, 2, 3));
    }
}
