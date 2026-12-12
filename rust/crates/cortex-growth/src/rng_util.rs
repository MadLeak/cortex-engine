//! Small seeded helpers shared by the mechanisms.
use cortex_stats::rng::Rng;

/// `items` in a seeded random order.
pub fn shuffled(items: &[usize], seed: u64) -> Vec<usize> {
    let mut v = items.to_vec();
    Rng::new(seed).shuffle(&mut v);
    v
}
