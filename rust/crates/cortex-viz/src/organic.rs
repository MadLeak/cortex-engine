//! Organic shape data (plan 6c), as far as it is pure data: the lifecycle
//! stage and growth rings of a node, the tension and bend of an edge, and a
//! smooth blob per community. The client only draws it.
use crate::model::{NodeUsage, Status, VizInput};
use crate::out::{num, obj};
use serde_json::Value;

/// Days without use after which a consolidated note is drawn as dormant.
pub const DORMANT_DAYS: f64 = 60.0;
/// Most growth rings drawn on a node.
pub const MAX_RINGS: u32 = 5;

/// `bud` (provisional), `leaf` (seed), `mature` (consolidated), `dormant`
/// (consolidated but unused for `DORMANT_DAYS` before the newest event of the
/// log), `humus` (obsolete).
pub fn stage(status: Status, usage: &NodeUsage, ref_t: Option<f64>) -> &'static str {
    match status {
        Status::Provisional => "bud",
        Status::Seed | Status::Unknown => "leaf",
        Status::Obsolete => "humus",
        Status::Consolidated => match (usage.last_t, ref_t) {
            (Some(t), Some(r)) if (r - t) / 86400.0 > DORMANT_DAYS => "dormant",
            _ => "mature",
        },
    }
}

/// Newest event instant of the whole log: a deterministic stand-in for "now".
pub fn reference_time(inp: &VizInput) -> Option<f64> {
    inp.usage
        .iter()
        .filter_map(|u| u.last_t)
        .fold(None, |a, t| Some(a.map_or(t, |x: f64| x.max(t))))
}

/// Where a new note sprouts from: its declared parent, else its strongest neighbour (lowest id on ties).
pub fn sprout_from(inp: &VizInput, wadj: &[Vec<(usize, f64)>], i: usize) -> Option<usize> {
    if let Some(Some(p)) = inp.parents.get(i) {
        return Some(*p);
    }
    wadj[i]
        .iter()
        .fold(None, |best: Option<(usize, f64)>, &(v, w)| match best {
            Some((_, bw)) if bw >= w => best,
            _ => Some((v, w)),
        })
        .map(|(v, _)| v)
}

/// Edge shape: `tension` in `[0.2, 1]` grows with the weight, `bend` is the signed
/// perpendicular offset of the Bezier control point as a fraction of the edge length,
/// `dashed` for thin bridges between communities.
pub fn edge_shape(s: usize, t: usize, w: f64, wmax: f64, bridge: bool) -> Value {
    let tension = 0.2 + 0.8 * (w / wmax.max(1e-9)).clamp(0.0, 1.0).sqrt();
    let sign = if (s * 31 + t * 17).is_multiple_of(2) {
        1.0
    } else {
        -1.0
    };
    let bend = sign * 0.12 * if bridge { 0.5 } else { 1.0 };
    obj(vec![
        ("tension", num(tension)),
        ("bend", num(bend)),
        ("dashed", Value::Bool(bridge)),
    ])
}

/// Convex hull (monotone chain) of points, as indices into `pts`, counter-clockwise.
pub fn hull(pts: &[[f64; 2]], members: &[usize]) -> Vec<usize> {
    let mut idx: Vec<usize> = members.to_vec();
    idx.sort_by(|&a, &b| {
        pts[a][0]
            .total_cmp(&pts[b][0])
            .then(pts[a][1].total_cmp(&pts[b][1]))
            .then(a.cmp(&b))
    });
    idx.dedup_by(|a, b| pts[*a] == pts[*b]);
    if idx.len() < 3 {
        return idx;
    }
    let cross = |o: usize, a: usize, b: usize| {
        (pts[a][0] - pts[o][0]) * (pts[b][1] - pts[o][1])
            - (pts[a][1] - pts[o][1]) * (pts[b][0] - pts[o][0])
    };
    let mut h: Vec<usize> = Vec::new();
    for &p in &idx {
        while h.len() >= 2 && cross(h[h.len() - 2], h[h.len() - 1], p) <= 0.0 {
            h.pop();
        }
        h.push(p);
    }
    let lower = h.len() + 1;
    for &p in idx.iter().rev().skip(1) {
        while h.len() >= lower && cross(h[h.len() - 2], h[h.len() - 1], p) <= 0.0 {
            h.pop();
        }
        h.push(p);
    }
    h.pop();
    h
}

/// Soft blob of a community: centre, a radius that encloses its members and
/// the hull ids to smooth. `pad` widens it so neighbouring blobs can fuse.
pub fn blob(pts: &[[f64; 2]], members: &[usize], pad: f64) -> Value {
    let n = members.len().max(1) as f64;
    let cx = members.iter().map(|&i| pts[i][0]).sum::<f64>() / n;
    let cy = members.iter().map(|&i| pts[i][1]).sum::<f64>() / n;
    let rad = members
        .iter()
        .map(|&i| ((pts[i][0] - cx).powi(2) + (pts[i][1] - cy).powi(2)).sqrt())
        .fold(0.0, f64::max)
        + pad;
    obj(vec![
        ("cx", num(cx)),
        ("cy", num(cy)),
        ("radius", num(rad)),
        (
            "hull",
            Value::Array(hull(pts, members).into_iter().map(Value::from).collect()),
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stages_follow_status_and_idleness() {
        let day = 86400.0;
        let used = NodeUsage {
            sessions: 2,
            last_t: Some(0.0),
        };
        assert_eq!(stage(Status::Provisional, &used, None), "bud");
        assert_eq!(stage(Status::Seed, &used, None), "leaf");
        assert_eq!(stage(Status::Obsolete, &used, None), "humus");
        assert_eq!(
            stage(Status::Consolidated, &used, Some(10.0 * day)),
            "mature"
        );
        assert_eq!(
            stage(Status::Consolidated, &used, Some(100.0 * day)),
            "dormant"
        );
        assert_eq!(
            stage(Status::Consolidated, &NodeUsage::default(), Some(1e9)),
            "mature"
        );
    }

    #[test]
    fn hull_of_a_square_with_an_inner_point() {
        let pts = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0], [0.5, 0.5]];
        let h = hull(&pts, &[0, 1, 2, 3, 4]);
        assert_eq!(h.len(), 4);
        assert!(!h.contains(&4));
    }

    #[test]
    fn sprout_prefers_parent_then_strongest() {
        let mut inp = VizInput::from_edges(3, &[(0, 1), (0, 2)]);
        let wadj = vec![vec![(1, 1.0), (2, 3.0)], vec![(0, 1.0)], vec![(0, 3.0)]];
        assert_eq!(sprout_from(&inp, &wadj, 0), Some(2));
        inp.parents[0] = Some(1);
        assert_eq!(sprout_from(&inp, &wadj, 0), Some(1));
    }
}
