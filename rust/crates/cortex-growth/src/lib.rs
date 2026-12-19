//! Organic growth of the synapse graph (design doc, section 7): every
//! mechanism is pure, deterministic (explicit seed) and behind a config
//! struct whose `enabled` switch defaults to OFF. A disabled mechanism
//! returns an empty result (or `None`) without doing any work.
//!
//! Telemetry-level changes (weights, communities, placement labels) are
//! applied to in-memory structures; everything that would touch the graph
//! files (links, merges, splits, promotions, archiving) is only a
//! *proposal* carrying its evidence. Nothing here writes to a vault.
pub mod config;
pub mod engine;
pub mod forget;
pub mod homeostasis;
pub mod living;
pub mod mature;
pub mod nullsample;
pub mod place;
pub mod reinforce;
pub mod restructure;
pub mod rng_util;
pub mod scaling;
pub mod sim;
pub mod suggest;
pub mod wgraph;

pub use config::GrowthConfig;
pub use wgraph::{pair, Ops, Pair, WeightedGraph};
