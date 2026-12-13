//! Data for the graph panel, computed deterministically from a seed: force
//! layout, radial "target" layout, aggregated community view, ego view,
//! capped node sizes, planet and constellation placement, and the pure-data
//! part of the organic shapes. The output is JSON with a stable, versioned
//! schema (see the README). The client only draws.
pub mod analysis;
pub mod colors;
pub mod layout;
pub mod model;
pub mod organic;
pub mod out;
pub mod sizes;
pub mod views;

pub use model::{NodeUsage, Status, VizInput};
pub use views::planet::{Cross, Planet};
pub use views::target::Centrality;

/// Name and version of the JSON schema. Bump `SCHEMA_VERSION` on any breaking change.
pub const SCHEMA: &str = "cortex-viz";
pub const SCHEMA_VERSION: u32 = 1;
/// Default seed when none is given.
pub const DEFAULT_SEED: u64 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Force,
    Target,
    Aggregate,
    Ego,
    /// One cortex as a sphere.
    Planet,
    /// Several cortex placed as planets (needs `render_constellation`).
    Constellation,
}

impl View {
    pub fn parse(s: &str) -> Option<View> {
        match s {
            "force" => Some(View::Force),
            "target" => Some(View::Target),
            "aggregate" => Some(View::Aggregate),
            "ego" => Some(View::Ego),
            "planet" => Some(View::Planet),
            "constellation" => Some(View::Constellation),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            View::Force => "force",
            View::Target => "target",
            View::Aggregate => "aggregate",
            View::Ego => "ego",
            View::Planet => "planet",
            View::Constellation => "constellation",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Options {
    pub seed: u64,
    /// Title of the focus note (ego view).
    pub node: Option<String>,
    /// Neighbourhood radius in hops (ego view).
    pub hops: usize,
    /// Most nodes the ego view may show.
    pub budget: usize,
    /// Force-layout iterations.
    pub iterations: usize,
    /// Force view dimension: 3 (a ball, default) or 2 (the unit square).
    pub dim: usize,
    /// Centrality that sets the distance to the centre (target view).
    pub centrality: Centrality,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            seed: DEFAULT_SEED,
            node: None,
            hops: 2,
            budget: 40,
            iterations: 80,
            dim: 3,
            centrality: Centrality::Pagerank,
        }
    }
}

/// Renders one view as JSON text (ends with a newline).
pub fn render(inp: &VizInput, view: View, opts: &Options) -> Result<String, String> {
    let an = analysis::analyze(inp, opts.seed);
    let v = match view {
        View::Force if opts.dim == 3 => views::force::view3(inp, &an, opts),
        View::Force => views::force::view(inp, &an, opts),
        View::Target => views::target::view(inp, &an, opts),
        View::Aggregate => views::aggregate::view(inp, &an, opts),
        View::Ego => views::ego::view(inp, &an, opts)?,
        View::Planet => views::planet::planet_view(inp, &an, opts),
        View::Constellation => {
            return Err("la vista constellation necesita render_constellation".into())
        }
    };
    Ok(out::render(&v))
}

/// Renders the constellation of several cortex (cross synapses come from `[[Cortex::Title]]` links).
pub fn render_constellation(planets: &[views::planet::Planet], opts: &Options) -> String {
    let cross = views::planet::cross_from_external(planets);
    out::render(&views::planet::constellation_view(planets, &cross, opts))
}
