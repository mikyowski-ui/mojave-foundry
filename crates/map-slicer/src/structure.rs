//! Target B's structural filter ([`StructureFilter`],
//! [`crate::BackdropConfig::structure`]): instead of sawing every painted
//! reference at one ceiling height, which leaves a plaza under a deck full
//! of the deck's stilts, each connected part of the painted statics is
//! classified against this elevation's floor and the floors of the
//! elevations above, and whole parts are left out.
//!
//! **Components.** Each painted reference's mesh is placed in source space
//! and split into connected components: triangles sharing a vertex
//! position (welded to half a unit) belong together. Two components
//! *touch* when one has a vertex inside the other's bounding box widened by
//! [`StructureFilter::attach_tolerance`] (across references too: a deck,
//! its stilts and their braces are usually separate references). Heights
//! are measured above the elevation's floor `F(x, y)` at each point (the
//! floor reference in `NavmeshFlat` mode, else the local floor field, else
//! the reference's own ground). Per component: its *bottom* and *top*
//! (lowest and highest vertex above `F`), its *foot* (the box of the
//! vertices within `keep_grounded_margin` of the bottom; its area at least
//! one square unit), its *slenderness* `(top − bottom) / sqrt(foot area)`,
//! and its *overhead share*: the share of its triangle area whose centroid
//! stands more than `doorway_z` above `F` over a walkable hex.
//!
//! **Classes**, decided in this order and repeated until nothing changes:
//!
//! 1. *Grounded and wide* (bottom within `keep_grounded_margin` of the
//!    floor, and not slender with a small foot): **kept**, always: perimeter
//!    walls, facades, storefronts, partitions, counters, shelves, furniture,
//!    fences, railings, grounded landmarks (an overhanging part of one stays
//!    with it; the ceiling cut, if any, still applies).
//! 2. *Overhead*: an overhead share above `overhead_share` whose footprint
//!    over walkable hexes (half the plan area of those triangles, both faces
//!    of a slab counted) is at least `min_overhead_area`: catwalk
//!    undersides, bridges, decks anchored on higher rims, overhead pipes,
//!    awnings. **Excluded.** (A lamp's head is too small to count.)
//! 3. *Support*: slender (at least `min_slenderness`) with a foot of at most
//!    `max_base_area`, rising from at most `doorway_z` to at least it, with
//!    a walkable hex at or beside its foot, and attached to an upper deck
//!    assembly: touching an excluded component, or reaching to within
//!    `attach_tolerance` of an upper elevation's floor field
//!    ([`StructureFilter::upper_floor_fields`]) above its top. **Excluded.**
//!    A lamp post is slender and tall but supports nothing: kept.
//! 4. *Propagation*: a component that is not grounded and wide, touching at
//!    least one component and only excluded ones (a cross-brace between
//!    stilts): **excluded** as a support.
//!
//! **Blocking.** Excluded geometry contributes no wall hexes, except where
//! it stands in a hole of the walkable set: a support whose foot (bottom
//! within the grounded margin) lies over a hex that is not walkable still
//! blocks it. An invisible obstacle in a plaza reads as a bug, so by
//! default ([`StructureFilter::stump_height`]) such a support keeps a
//! footing: its geometry up to that height above the floor is painted (a
//! short stump at kerb height), the rest goes. With `stump_height = None`
//! it is left unpainted and counted as an invisible obstacle.
//!
//! **Pockets** ([`Pocket`], [`crate::BackdropConfig::pocket`]). In a
//! single-level map a ramp or a stair that rises to a level the map does
//! not hold reads as a way up and leads nowhere. The same components are
//! classified by their *walk surfaces* (triangles whose normal is at
//! least `min_walk_up` vertical, either face): a component is a false way
//! up when one of its walk surfaces starts at the floor (within
//! `foot_margin`) on or beside a walkable hex, its walk surfaces reach
//! `doorway_z`, the walk surfaces above `doorway_z` lie mostly over hexes
//! that are not walkable on this level, and it rises continuously:
//! *sloped* (inclined walk surfaces cover four fifths of the 16-unit bands
//! from the floor to the doorway) or *stepped* (at least `min_treads` flat
//! treads from the floor to 0.6 of the doorway, no riser over
//! `max_riser`). A sloped roof starts at its eaves, not at the floor, and a
//! stair up to a landing this level walks on ends over walkable hexes: both
//! stay. A deck-like part (mostly flat walk surface, wholly above the
//! doorway) touching a false way up, or such a deck, goes with it. Walls,
//! buildings and landmarks stay. The whole component goes (no stump of
//! treads is left; the ground shows where its foot was), counted in
//! [`PocketStats`]; with `sealed = false` nothing is stripped and only the
//! counts are made.
//!
//! The order of every loop is fixed (references in prepared order,
//! components by first triangle), so the result is deterministic.

use std::collections::{BTreeMap, BTreeSet};

use nif::StaticMesh;

use crate::FloorField;

/// The structural filter's dials (module notes). Lengths in source units.
#[derive(Debug, Clone, PartialEq)]
pub struct StructureFilter {
    /// Height above the floor that a walker passes under (default 220).
    pub doorway_z: f32,
    /// Least `height / sqrt(foot area)` of a support (default 3).
    pub min_slenderness: f32,
    /// Largest foot of a support, square units (default 150 × 150).
    pub max_base_area: f32,
    /// The floor fields of the elevations above this one, which a support
    /// may hold up (any order).
    pub upper_floor_fields: Vec<FloorField>,
    /// A component whose bottom lies within this of the floor is grounded;
    /// also the foot's height band (default 24).
    pub keep_grounded_margin: f32,
    /// The overhead share above which a part is overhead (default 0.5).
    pub overhead_share: f32,
    /// Least footprint over walkable hexes of an overhead part, square
    /// units (default 70 × 70, a quarter of a floor square).
    pub min_overhead_area: f32,
    /// Two parts this close touch; a support this close under an upper
    /// floor holds it (default 24).
    pub attach_tolerance: f32,
    /// Height of the footing painted for a support standing in a hole of
    /// the walkable set (default 30); `None`: nothing painted.
    pub stump_height: Option<f32>,
    /// Model paths listed per class in [`StructureStats`] (default 8).
    pub top_contributors: usize,
}

impl Default for StructureFilter {
    fn default() -> Self {
        StructureFilter {
            doorway_z: 220.0,
            min_slenderness: 3.0,
            max_base_area: 150.0 * 150.0,
            upper_floor_fields: Vec::new(),
            keep_grounded_margin: 24.0,
            overhead_share: 0.5,
            min_overhead_area: 70.0 * 70.0,
            attach_tolerance: 24.0,
            stump_height: Some(30.0),
            top_contributors: 8,
        }
    }
}

impl StructureFilter {
    pub(crate) fn validate(&self) -> Result<(), String> {
        for (key, v) in [
            ("doorway_z", self.doorway_z),
            ("min_slenderness", self.min_slenderness),
            ("max_base_area", self.max_base_area),
            ("keep_grounded_margin", self.keep_grounded_margin),
            ("min_overhead_area", self.min_overhead_area),
            ("attach_tolerance", self.attach_tolerance),
        ] {
            if !(v.is_finite() && v >= 0.0) {
                return Err(format!(
                    "backdrop structure {key} must be finite and not negative"
                ));
            }
        }
        if !(self.overhead_share.is_finite() && (0.0..=1.0).contains(&self.overhead_share)) {
            return Err("backdrop structure overhead_share must be in 0 to 1".into());
        }
        if self
            .stump_height
            .is_some_and(|h| !(h.is_finite() && h > 0.0))
        {
            return Err("backdrop structure stump_height must be finite and positive".into());
        }
        for field in &self.upper_floor_fields {
            field.validate()?;
        }
        Ok(())
    }
}

/// What the filter decided for a component or a reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StructureClass {
    Kept,
    Overhead,
    Support,
}

/// What the structural filter did on one elevation, for `map-report.md`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StructureStats {
    /// References kept whole, excluded whole (by the class of most of their
    /// parts), and kept in part.
    pub kept_references: usize,
    pub overhead_references: usize,
    pub support_references: usize,
    pub partial_references: usize,
    /// Components per class; of the supports, those excluded by
    /// propagation alone.
    pub kept_components: usize,
    pub overhead_components: usize,
    pub support_components: usize,
    pub propagated_components: usize,
    /// Supports standing in a hole of the walkable set: painted as a stump,
    /// or (no stump height) left as invisible obstacles; and the hexes they
    /// keep blocked.
    pub stumps: usize,
    pub invisible_obstacles: usize,
    pub obstacle_hexes: usize,
    /// Model paths with the most excluded components, most first.
    pub top_overhead: Vec<(String, usize)>,
    pub top_support: Vec<(String, usize)>,
}

impl StructureStats {
    /// A few lines of Markdown.
    pub fn to_markdown(&self) -> String {
        let mut out = format!(
            "structure: {} references kept, {} overhead, {} supports, {} in part; \
             components {} kept, {} overhead, {} supports ({} by propagation); \
             {} stumps, {} invisible obstacles on {} hexes\n",
            self.kept_references,
            self.overhead_references,
            self.support_references,
            self.partial_references,
            self.kept_components,
            self.overhead_components,
            self.support_components,
            self.propagated_components,
            self.stumps,
            self.invisible_obstacles,
            self.obstacle_hexes,
        );
        for (label, list) in [
            ("overhead", &self.top_overhead),
            ("support", &self.top_support),
        ] {
            if list.is_empty() {
                continue;
            }
            let items: Vec<String> = list.iter().map(|(m, n)| format!("`{m}` {n}")).collect();
            out.push_str(&format!("- top {label}: {}\n", items.join(", ")));
        }
        out
    }
}

/// One painted reference offered to the filter.
pub(crate) struct Candidate<'a> {
    pub model: String,
    pub mesh: &'a StaticMesh,
    /// The full placement (translation included), unstretched.
    pub placed: [[f32; 4]; 3],
}

/// The filter's verdict on every candidate.
#[derive(Debug, Default)]
pub(crate) struct Outcome {
    /// Per candidate: `None` keeps every triangle; else per primitive, per
    /// triangle, whether it is kept.
    pub keep: Vec<Option<Vec<Vec<bool>>>>,
    /// Per candidate: the triangles to paint as a stump (same shape), if any.
    pub stumps: Vec<Option<Vec<Vec<bool>>>>,
    /// Per candidate: the class of the whole reference.
    pub class: Vec<StructureClass>,
    /// Hexes excluded supports keep blocked.
    pub obstacle_hexes: BTreeSet<i32>,
    pub stats: StructureStats,
}

struct Component {
    candidate: usize,
    /// (primitive, triangle) pairs.
    triangles: Vec<(usize, usize)>,
    vertices: Vec<[f64; 3]>,
    lo: [f64; 3],
    hi: [f64; 3],
    bottom: f64,
    top: f64,
    top_at: [f64; 3],
    foot_area: f64,
    foot_centre: [f64; 2],
    share: f64,
    over_area: f64,
}

fn find(parent: &mut [usize], mut a: usize) -> usize {
    while parent[a] != a {
        parent[a] = parent[parent[a]];
        a = parent[a];
    }
    a
}

/// The hooks the filter needs from the painting pass.
pub(crate) struct Ground<'a> {
    /// The floor height under source `(x, y)` for candidate `i`.
    pub floor: &'a dyn Fn(usize, f64, f64) -> f64,
    /// The hex under source `(x, y)`.
    pub hex: &'a dyn Fn(f64, f64) -> Option<i32>,
    /// Whether a hex is walkable.
    pub walkable: &'a dyn Fn(i32) -> bool,
}

/// The connected parts of every candidate with their heights, foot and
/// overhead share (module notes, "Components").
fn build_components(
    candidates: &[Candidate<'_>],
    ground: &Ground<'_>,
    doorway: f64,
    margin: f64,
) -> Vec<Component> {
    let mut components: Vec<Component> = Vec::new();
    for (ci, c) in candidates.iter().enumerate() {
        let m = c.placed.map(|row| row.map(f64::from));
        let place = |p: [f32; 3]| {
            let p = p.map(f64::from);
            [0, 1, 2].map(|r| m[r][0] * p[0] + m[r][1] * p[1] + m[r][2] * p[2] + m[r][3])
        };
        // Weld vertices across primitives by position.
        let mut ids: BTreeMap<[i64; 3], usize> = BTreeMap::new();
        let mut points: Vec<[f64; 3]> = Vec::new();
        let mut corner_ids: Vec<Vec<usize>> = Vec::new();
        for primitive in &c.mesh.primitives {
            let mut v_ids = Vec::new();
            if primitive.is_well_formed() {
                for p in &primitive.positions {
                    let q = place(*p);
                    let key = q.map(|v| {
                        if v.is_finite() {
                            (v * 2.0).round() as i64
                        } else {
                            0
                        }
                    });
                    let next = points.len();
                    let id = *ids.entry(key).or_insert(next);
                    if id == next {
                        points.push(q);
                    }
                    v_ids.push(id);
                }
            }
            corner_ids.push(v_ids);
        }
        let mut parent: Vec<usize> = (0..points.len()).collect();
        for (pi, primitive) in c.mesh.primitives.iter().enumerate() {
            if !primitive.is_well_formed() {
                continue;
            }
            for tri in primitive.indices.as_chunks::<3>().0 {
                let a = find(&mut parent, corner_ids[pi][tri[0] as usize]);
                for &k in &tri[1..] {
                    let b = find(&mut parent, corner_ids[pi][k as usize]);
                    if a != b {
                        let (lo, hi) = (a.min(b), a.max(b));
                        parent[hi] = lo;
                    }
                }
            }
        }
        let mut by_root: BTreeMap<usize, usize> = BTreeMap::new();
        let first = components.len();
        for (pi, primitive) in c.mesh.primitives.iter().enumerate() {
            if !primitive.is_well_formed() {
                continue;
            }
            for (ti, tri) in primitive.indices.as_chunks::<3>().0.iter().enumerate() {
                let root = find(&mut parent, corner_ids[pi][tri[0] as usize]);
                let k = *by_root.entry(root).or_insert_with(|| {
                    components.push(Component {
                        candidate: ci,
                        triangles: Vec::new(),
                        vertices: Vec::new(),
                        lo: [f64::INFINITY; 3],
                        hi: [f64::NEG_INFINITY; 3],
                        bottom: f64::INFINITY,
                        top: f64::NEG_INFINITY,
                        top_at: [0.0; 3],
                        foot_area: 1.0,
                        foot_centre: [0.0; 2],
                        share: 0.0,
                        over_area: 0.0,
                    });
                    components.len() - 1
                });
                components[k].triangles.push((pi, ti));
            }
        }
        // Per component: vertices, box, heights, foot, overhead share.
        for comp in &mut components[first..] {
            let mut seen = BTreeSet::new();
            let (mut area, mut over) = (0.0f64, 0.0f64);
            for &(pi, ti) in &comp.triangles {
                let primitive = &c.mesh.primitives[pi];
                let tri = &primitive.indices[3 * ti..3 * ti + 3];
                let p = [0, 1, 2].map(|k| points[corner_ids[pi][tri[k] as usize]]);
                for k in 0..3 {
                    if seen.insert(corner_ids[pi][tri[k] as usize]) {
                        comp.vertices.push(p[k]);
                    }
                }
                let u = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
                let w = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
                let n = [
                    u[1] * w[2] - u[2] * w[1],
                    u[2] * w[0] - u[0] * w[2],
                    u[0] * w[1] - u[1] * w[0],
                ];
                let a = 0.5 * (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                if !a.is_finite() {
                    continue;
                }
                area += a;
                let centre = [0, 1, 2].map(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0);
                let h = centre[2] - (ground.floor)(ci, centre[0], centre[1]);
                if h > doorway
                    && (ground.hex)(centre[0], centre[1]).is_some_and(|x| (ground.walkable)(x))
                {
                    over += a;
                    comp.over_area += 0.25 * n[2].abs();
                }
            }
            comp.share = if area > 0.0 { over / area } else { 0.0 };
            for v in &comp.vertices {
                for k in 0..3 {
                    comp.lo[k] = comp.lo[k].min(v[k]);
                    comp.hi[k] = comp.hi[k].max(v[k]);
                }
                let h = v[2] - (ground.floor)(ci, v[0], v[1]);
                if h < comp.bottom {
                    comp.bottom = h;
                }
                if h > comp.top {
                    comp.top = h;
                    comp.top_at = *v;
                }
            }
            let (mut flo, mut fhi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
            for v in &comp.vertices {
                let h = v[2] - (ground.floor)(ci, v[0], v[1]);
                if h <= comp.bottom + margin {
                    for k in 0..2 {
                        flo[k] = flo[k].min(v[k]);
                        fhi[k] = fhi[k].max(v[k]);
                    }
                }
            }
            if flo[0] <= fhi[0] {
                comp.foot_area = ((fhi[0] - flo[0]) * (fhi[1] - flo[1])).max(1.0);
                comp.foot_centre = [(flo[0] + fhi[0]) / 2.0, (flo[1] + fhi[1]) / 2.0];
            }
        }
    }

    components
}

/// Per component, the components it touches (sorted).
fn touching_pairs(components: &[Component], tolerance: f64) -> Vec<Vec<usize>> {
    // Touching pairs: a sweep along x over the widened boxes.
    let n = components.len();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        components[a].lo[0]
            .total_cmp(&components[b].lo[0])
            .then(a.cmp(&b))
    });
    let inside = |v: &[f64; 3], c: &Component| {
        (0..3).all(|k| v[k] >= c.lo[k] - tolerance && v[k] <= c.hi[k] + tolerance)
    };
    let mut touching: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, &a) in order.iter().enumerate() {
        for &b in &order[i + 1..] {
            if components[b].lo[0] > components[a].hi[0] + 2.0 * tolerance {
                break;
            }
            let (ca, cb) = (&components[a], &components[b]);
            let boxes = (0..3).all(|k| {
                ca.lo[k] <= cb.hi[k] + 2.0 * tolerance && cb.lo[k] <= ca.hi[k] + 2.0 * tolerance
            });
            if boxes
                && (ca.vertices.iter().any(|v| inside(v, cb))
                    || cb.vertices.iter().any(|v| inside(v, ca)))
            {
                touching[a].push(b);
                touching[b].push(a);
            }
        }
    }
    for list in &mut touching {
        list.sort_unstable();
    }
    touching
}

/// Classifies every candidate (module notes).
pub(crate) fn classify(
    candidates: &[Candidate<'_>],
    filter: &StructureFilter,
    ground: &Ground<'_>,
) -> Outcome {
    let margin = f64::from(filter.keep_grounded_margin);
    let doorway = f64::from(filter.doorway_z);
    let tolerance = f64::from(filter.attach_tolerance);
    let components = build_components(candidates, ground, doorway, margin);
    let touching = touching_pairs(&components, tolerance);
    let n = components.len();

    let slender = |c: &Component| {
        (c.top - c.bottom) / c.foot_area.sqrt() >= f64::from(filter.min_slenderness)
            && c.foot_area <= f64::from(filter.max_base_area)
    };
    let protected: Vec<bool> = components
        .iter()
        .map(|c| c.bottom <= margin && !slender(c))
        .collect();
    let walkable_near = |c: &Component| {
        (ground.hex)(c.foot_centre[0], c.foot_centre[1]).is_some_and(|h| {
            (ground.walkable)(h)
                || crate::hex::neighbours(h)
                    .into_iter()
                    .flatten()
                    .any(|n| (ground.walkable)(n))
        })
    };
    let reaches_upper = |c: &Component| {
        filter.upper_floor_fields.iter().any(|f| {
            f.height(c.top_at[0] as f32, c.top_at[1] as f32)
                .is_some_and(|z| c.top_at[2] >= f64::from(z) - tolerance)
        })
    };
    let mut class = vec![StructureClass::Kept; n];
    let mut propagated = vec![false; n];
    for (k, c) in components.iter().enumerate() {
        if !protected[k]
            && c.share > f64::from(filter.overhead_share)
            && c.over_area >= f64::from(filter.min_overhead_area)
        {
            class[k] = StructureClass::Overhead;
        }
    }
    loop {
        let mut changed = false;
        for k in 0..n {
            if protected[k] || class[k] != StructureClass::Kept {
                continue;
            }
            let c = &components[k];
            let excluded_touch = touching[k]
                .iter()
                .any(|&t| class[t] != StructureClass::Kept);
            let direct = slender(c)
                && c.top >= doorway
                && c.bottom <= doorway
                && walkable_near(c)
                && (excluded_touch || reaches_upper(c));
            let only_excluded = !touching[k].is_empty()
                && touching[k]
                    .iter()
                    .all(|&t| class[t] != StructureClass::Kept);
            if direct || only_excluded {
                class[k] = StructureClass::Support;
                propagated[k] = !direct;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // The verdicts per candidate.
    let mut out = Outcome {
        keep: vec![None; candidates.len()],
        stumps: vec![None; candidates.len()],
        class: vec![StructureClass::Kept; candidates.len()],
        ..Outcome::default()
    };
    let shape = |c: &Candidate<'_>, value: bool| -> Vec<Vec<bool>> {
        c.mesh
            .primitives
            .iter()
            .map(|p| vec![value; p.indices.len() / 3])
            .collect()
    };
    let mut per_candidate: Vec<[usize; 3]> = vec![[0; 3]; candidates.len()];
    let mut top: [BTreeMap<String, usize>; 2] = [BTreeMap::new(), BTreeMap::new()];
    for (k, comp) in components.iter().enumerate() {
        let ci = comp.candidate;
        let slot = match class[k] {
            StructureClass::Kept => 0,
            StructureClass::Overhead => 1,
            StructureClass::Support => 2,
        };
        per_candidate[ci][slot] += comp.triangles.len();
        match class[k] {
            StructureClass::Kept => {
                out.stats.kept_components += 1;
                continue;
            }
            StructureClass::Overhead => out.stats.overhead_components += 1,
            StructureClass::Support => {
                out.stats.support_components += 1;
                out.stats.propagated_components += usize::from(propagated[k]);
            }
        }
        *top[slot - 1]
            .entry(candidates[ci].model.clone())
            .or_insert(0) += 1;
        let keep = out.keep[ci].get_or_insert_with(|| shape(&candidates[ci], true));
        for &(pi, ti) in &comp.triangles {
            keep[pi][ti] = false;
        }
        // A support standing in a hole of the walkable set still blocks.
        if class[k] == StructureClass::Support
            && comp.bottom <= margin
            && let Some(h) = (ground.hex)(comp.foot_centre[0], comp.foot_centre[1])
            && !(ground.walkable)(h)
        {
            out.obstacle_hexes.insert(h);
            match filter.stump_height {
                Some(_) => {
                    out.stats.stumps += 1;
                    let stump = out.stumps[ci].get_or_insert_with(|| shape(&candidates[ci], false));
                    for &(pi, ti) in &comp.triangles {
                        stump[pi][ti] = true;
                    }
                }
                None => out.stats.invisible_obstacles += 1,
            }
        }
    }
    out.stats.obstacle_hexes = out.obstacle_hexes.len();
    for (ci, counts) in per_candidate.iter().enumerate() {
        let excluded = counts[1] + counts[2];
        out.class[ci] = if excluded == 0 {
            out.stats.kept_references += 1;
            StructureClass::Kept
        } else if counts[0] > 0 {
            out.stats.partial_references += 1;
            StructureClass::Kept
        } else if counts[1] >= counts[2] {
            out.stats.overhead_references += 1;
            StructureClass::Overhead
        } else {
            out.stats.support_references += 1;
            StructureClass::Support
        };
    }
    let rank = |m: &BTreeMap<String, usize>| {
        let mut v: Vec<(String, usize)> = m.iter().map(|(k, v)| (k.clone(), *v)).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v.truncate(filter.top_contributors);
        v
    };
    out.stats.top_overhead = rank(&top[0]);
    out.stats.top_support = rank(&top[1]);
    out
}

/// A single-level pocket ([`crate::BackdropConfig::pocket`]): the map
/// holds this level only, so geometry that reads as a way up but leads
/// nowhere is not painted (module notes, "Pockets"). Lengths in source
/// units, heights above the floor the structural filter measures from.
#[derive(Debug, Clone, PartialEq)]
pub struct Pocket {
    /// This level's walkable hexes (any order; off-grid ignored).
    pub walkable_hexes: Vec<i32>,
    /// Nothing of this map leads to another level: strip the false ways
    /// up. `false`: classify and count only (a dry run for the report).
    pub sealed: bool,
    /// The height a way up must reach (default 220, the doorway).
    pub doorway_z: f32,
    /// A walk surface starts at the floor when its foot lies within this
    /// (default 24).
    pub foot_margin: f32,
    /// Least upward normal component of a walk surface (default 0.6, at
    /// most about 53 degrees).
    pub min_walk_up: f32,
    /// Least number of tread heights of a stair (default 4).
    pub min_treads: usize,
    /// Largest rise between two treads of a stair (default 60).
    pub max_riser: f32,
    /// Two parts this close touch (default 24).
    pub attach_tolerance: f32,
    /// Model paths listed in [`PocketStats::top`] (default 8).
    pub top_contributors: usize,
}

impl Default for Pocket {
    fn default() -> Self {
        Pocket {
            walkable_hexes: Vec::new(),
            sealed: true,
            doorway_z: 220.0,
            foot_margin: 24.0,
            min_walk_up: 0.6,
            min_treads: 4,
            max_riser: 60.0,
            attach_tolerance: 24.0,
            top_contributors: 8,
        }
    }
}

impl Pocket {
    pub(crate) fn validate(&self) -> Result<(), String> {
        for (key, v) in [
            ("doorway_z", self.doorway_z),
            ("foot_margin", self.foot_margin),
            ("max_riser", self.max_riser),
            ("attach_tolerance", self.attach_tolerance),
        ] {
            if !(v.is_finite() && v >= 0.0) {
                return Err(format!(
                    "backdrop pocket {key} must be finite and not negative"
                ));
            }
        }
        if !(self.min_walk_up.is_finite() && self.min_walk_up > 0.0 && self.min_walk_up < 1.0) {
            return Err("backdrop pocket min_walk_up must be between 0 and 1".into());
        }
        Ok(())
    }
}

/// What the pocket rule found on one elevation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PocketStats {
    /// Whether it stripped ([`Pocket::sealed`]) or only counted.
    pub sealed: bool,
    /// False ways up by kind (components).
    pub ramps: usize,
    pub stairs: usize,
    /// Deck surfaces reached only by one of them.
    pub decks: usize,
    /// References left out whole, and kept in part.
    pub dropped_references: usize,
    pub partial_references: usize,
    pub removed_triangles: usize,
    /// Model paths with the most components found, most first.
    pub top: Vec<(String, usize)>,
}

impl PocketStats {
    /// One Markdown line, and the top models.
    pub fn to_markdown(&self) -> String {
        let mut out = format!(
            "pocket ({}): {} ramps, {} stairs, {} decks; {} references left out, {} in part, \
             {} triangles\n",
            if self.sealed {
                "stripped"
            } else {
                "counted only"
            },
            self.ramps,
            self.stairs,
            self.decks,
            self.dropped_references,
            self.partial_references,
            self.removed_triangles,
        );
        if !self.top.is_empty() {
            let items: Vec<String> = self.top.iter().map(|(m, n)| format!("`{m}` {n}")).collect();
            out.push_str(&format!("- top: {}\n", items.join(", ")));
        }
        out
    }
}

/// The pocket rule's verdict per candidate.
#[derive(Debug, Default)]
pub(crate) struct PocketOutcome {
    /// As [`Outcome::keep`]; all `None` when the pocket is not sealed.
    pub keep: Vec<Option<Vec<Vec<bool>>>>,
    pub stats: PocketStats,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WayUp {
    None,
    Ramp,
    Stair,
    Deck,
}

/// Classifies every candidate's parts against `pocket` (module notes,
/// "Pockets").
pub(crate) fn pocket(
    candidates: &[Candidate<'_>],
    pocket: &Pocket,
    floor: &dyn Fn(usize, f64, f64) -> f64,
    hex: &dyn Fn(f64, f64) -> Option<i32>,
) -> PocketOutcome {
    let mut table = vec![false; 40_000];
    for &h in &pocket.walkable_hexes {
        if let Some(slot) = usize::try_from(h).ok().and_then(|h| table.get_mut(h)) {
            *slot = true;
        }
    }
    let walkable = |h: i32| {
        usize::try_from(h)
            .ok()
            .and_then(|h| table.get(h).copied())
            .unwrap_or(false)
    };
    let ground = Ground {
        floor,
        hex,
        walkable: &walkable,
    };
    let doorway = f64::from(pocket.doorway_z);
    let margin = f64::from(pocket.foot_margin);
    let components = build_components(candidates, &ground, doorway, margin);
    let touching = touching_pairs(&components, f64::from(pocket.attach_tolerance));
    let up_min = f64::from(pocket.min_walk_up);
    let near_walkable = |h: i32| {
        walkable(h)
            || crate::hex::neighbours(h)
                .into_iter()
                .flatten()
                .any(walkable)
    };

    struct Walk {
        lo: f64,
        hi: f64,
        mid: f64,
        up: f64,
        area: f64,
        over_walkable: bool,
        near_walkable: bool,
    }
    let mut kinds = vec![WayUp::None; components.len()];
    let mut deck_like = vec![false; components.len()];
    for (k, comp) in components.iter().enumerate() {
        let c = &candidates[comp.candidate];
        let m = c.placed.map(|row| row.map(f64::from));
        let place = |p: [f32; 3]| {
            let p = p.map(f64::from);
            [0, 1, 2].map(|r| m[r][0] * p[0] + m[r][1] * p[1] + m[r][2] * p[2] + m[r][3])
        };
        let mut walks: Vec<Walk> = Vec::new();
        let mut total = 0.0;
        for &(pi, ti) in &comp.triangles {
            let primitive = &c.mesh.primitives[pi];
            let tri = &primitive.indices[3 * ti..3 * ti + 3];
            let p = [0, 1, 2].map(|q| place(primitive.positions[tri[q] as usize]));
            let u = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
            let w = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
            let n = [
                u[1] * w[2] - u[2] * w[1],
                u[2] * w[0] - u[0] * w[2],
                u[0] * w[1] - u[1] * w[0],
            ];
            let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            if !(length.is_finite() && length > 0.0) {
                continue;
            }
            let area = 0.5 * length;
            total += area;
            let up = n[2].abs() / length;
            if up < up_min {
                continue;
            }
            let hs = p.map(|v| v[2] - floor(comp.candidate, v[0], v[1]));
            let centre = [0, 1].map(|q| (p[0][q] + p[1][q] + p[2][q]) / 3.0);
            let at = hex(centre[0], centre[1]);
            walks.push(Walk {
                lo: hs[0].min(hs[1]).min(hs[2]),
                hi: hs[0].max(hs[1]).max(hs[2]),
                mid: (hs[0] + hs[1] + hs[2]) / 3.0,
                up,
                area,
                over_walkable: at.is_some_and(walkable),
                near_walkable: at.is_some_and(near_walkable),
            });
        }
        if walks.is_empty() || total <= 0.0 {
            continue;
        }
        let walk_area: f64 = walks.iter().map(|w| w.area).sum();
        // Deck-like: mostly a flat walk surface, wholly above the doorway.
        let flat_area: f64 = walks.iter().filter(|w| w.up >= 0.9).map(|w| w.area).sum();
        let lowest = walks.iter().map(|w| w.mid).fold(f64::INFINITY, f64::min);
        deck_like[k] = walk_area >= 0.4 * total && flat_area >= 0.5 * walk_area && lowest > doorway;
        // A way up starts at the floor beside walkable ground ...
        let foot = walks.iter().any(|w| w.lo <= margin && w.near_walkable);
        // ... and reaches the doorway, its upper end not over this level's
        // walkable hexes.
        let top = walks.iter().map(|w| w.hi).fold(f64::NEG_INFINITY, f64::max);
        let (up_area, up_walkable) = walks
            .iter()
            .filter(|w| w.mid > doorway)
            .fold((0.0, 0.0), |(a, b), w| {
                (a + w.area, b + if w.over_walkable { w.area } else { 0.0 })
            });
        if !foot || top < doorway || (up_area > 0.0 && up_walkable >= 0.5 * up_area) {
            continue;
        }
        // Sloped: inclined walk surfaces cover the rise from the floor to
        // the doorway in 16-unit bands (four fifths of them at least).
        let bands = (doorway / 16.0).ceil().max(1.0) as usize;
        let mut covered = vec![false; bands];
        for w in walks.iter().filter(|w| w.up < 0.985) {
            let (a, b) = (w.lo.max(0.0), w.hi.min(doorway));
            if b < a {
                continue;
            }
            let (i0, i1) = ((a / 16.0) as usize, ((b / 16.0) as usize).min(bands - 1));
            for slot in covered.iter_mut().take(i1 + 1).skip(i0) {
                *slot = true;
            }
        }
        let sloped = covered.iter().filter(|c| **c).count() * 5 >= bands * 4;
        // Stepped: flat treads at enough heights from the floor up, no
        // riser too tall.
        let mut levels: Vec<f64> = walks
            .iter()
            .filter(|w| w.up >= 0.985 && w.mid >= -margin)
            .map(|w| (w.mid / 8.0).round() * 8.0)
            .collect();
        levels.sort_by(f64::total_cmp);
        levels.dedup();
        let steps_ok = levels
            .windows(2)
            .all(|p| p[1] - p[0] <= f64::from(pocket.max_riser));
        let stepped = levels.len() >= pocket.min_treads
            && levels.first().is_some_and(|l| *l <= margin)
            && levels.last().is_some_and(|l| *l >= 0.6 * doorway)
            && steps_ok;
        kinds[k] = if sloped {
            WayUp::Ramp
        } else if stepped {
            WayUp::Stair
        } else {
            WayUp::None
        };
    }
    // Decks reached only by a false way up (or by such a deck).
    loop {
        let mut changed = false;
        for k in 0..components.len() {
            if kinds[k] != WayUp::None || !deck_like[k] {
                continue;
            }
            if touching[k].iter().any(|&t| kinds[t] != WayUp::None) {
                kinds[k] = WayUp::Deck;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let mut out = PocketOutcome {
        keep: vec![None; candidates.len()],
        stats: PocketStats {
            sealed: pocket.sealed,
            ..PocketStats::default()
        },
    };
    let mut removed = vec![0usize; candidates.len()];
    let mut top: BTreeMap<String, usize> = BTreeMap::new();
    for (k, comp) in components.iter().enumerate() {
        match kinds[k] {
            WayUp::None => continue,
            WayUp::Ramp => out.stats.ramps += 1,
            WayUp::Stair => out.stats.stairs += 1,
            WayUp::Deck => out.stats.decks += 1,
        }
        let ci = comp.candidate;
        *top.entry(candidates[ci].model.clone()).or_insert(0) += 1;
        removed[ci] += comp.triangles.len();
        out.stats.removed_triangles += comp.triangles.len();
        if pocket.sealed {
            let keep = out.keep[ci].get_or_insert_with(|| {
                candidates[ci]
                    .mesh
                    .primitives
                    .iter()
                    .map(|p| vec![true; p.indices.len() / 3])
                    .collect()
            });
            for &(pi, ti) in &comp.triangles {
                keep[pi][ti] = false;
            }
        }
    }
    for (ci, c) in candidates.iter().enumerate() {
        if removed[ci] == 0 {
            continue;
        }
        let all: usize = c
            .mesh
            .primitives
            .iter()
            .filter(|p| p.is_well_formed())
            .map(|p| p.indices.len() / 3)
            .sum();
        if removed[ci] >= all {
            out.stats.dropped_references += 1;
        } else {
            out.stats.partial_references += 1;
        }
    }
    let mut ranked: Vec<(String, usize)> = top.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    ranked.truncate(pocket.top_contributors);
    out.stats.top = ranked;
    out
}

/// `mesh` with only the triangles `keep` marks.
pub(crate) fn filtered(mesh: &StaticMesh, keep: &[Vec<bool>]) -> Option<StaticMesh> {
    let primitives: Vec<nif::Primitive> = mesh
        .primitives
        .iter()
        .zip(keep)
        .filter_map(|(p, k)| {
            let indices: Vec<u32> = p
                .indices
                .as_chunks::<3>()
                .0
                .iter()
                .zip(k)
                .filter(|(_, keep)| **keep)
                .flat_map(|(t, _)| *t)
                .collect();
            (!indices.is_empty()).then(|| nif::Primitive {
                indices,
                ..p.clone()
            })
        })
        .collect();
    (!primitives.is_empty()).then(|| StaticMesh {
        primitives,
        collision: mesh.collision.clone(),
        skipped_blocks: mesh.skipped_blocks.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hex::{self, Plane};
    use nif::Primitive;

    /// A box from `lo` to `hi`: eight shared corners, twelve triangles.
    fn cuboid(lo: [f32; 3], hi: [f32; 3]) -> Primitive {
        let c = |i: usize| {
            [
                if i & 1 == 0 { lo[0] } else { hi[0] },
                if i & 2 == 0 { lo[1] } else { hi[1] },
                if i & 4 == 0 { lo[2] } else { hi[2] },
            ]
        };
        Primitive {
            name: "box".into(),
            positions: (0..8).map(c).collect(),
            normals: None,
            uvs: None,
            colors: None,
            indices: vec![
                0, 2, 1, 1, 2, 3, 4, 5, 6, 5, 7, 6, 0, 1, 4, 1, 5, 4, 2, 6, 3, 3, 6, 7, 0, 4, 2, 2,
                4, 6, 1, 3, 5, 3, 7, 5,
            ],
            material: nif::Material::default(),
            skinned: false,
            skin: None,
        }
    }

    /// A thin bar from `a` to `b`, `w` across.
    fn bar(a: [f32; 3], b: [f32; 3], w: f32) -> Primitive {
        let mut p = cuboid([0.0, -w / 2.0, -w / 2.0], [1.0, w / 2.0, w / 2.0]);
        for q in &mut p.positions {
            let t = q[0];
            *q = [
                a[0] + (b[0] - a[0]) * t,
                a[1] + (b[1] - a[1]) * t + q[1],
                a[2] + (b[2] - a[2]) * t + q[2],
            ];
        }
        p
    }

    fn mesh(parts: Vec<Primitive>) -> StaticMesh {
        StaticMesh {
            primitives: parts,
            collision: None,
            skipped_blocks: Default::default(),
        }
    }

    struct Scene {
        names: Vec<&'static str>,
        meshes: Vec<StaticMesh>,
    }

    impl Scene {
        fn add(&mut self, name: &'static str, parts: Vec<Primitive>) {
            self.names.push(name);
            self.meshes.push(mesh(parts));
        }

        fn run(
            &self,
            filter: &StructureFilter,
            holes: &BTreeSet<i32>,
        ) -> (Outcome, BTreeMap<&'static str, StructureClass>) {
            let projection = crate::tests::projection();
            let w = crate::tests::window();
            let plane = Plane::new(&projection, w.x_west, w.y_north).unwrap();
            let hex_at = |x: f64, y: f64| {
                let st = plane.tile_of_source([x, y]);
                let g = projection.screen([st[0] as f32, st[1] as f32, 0.0]);
                hex::pick([f64::from(g[0]), f64::from(g[1])])
            };
            let floor = |_: usize, _: f64, _: f64| 0.0;
            let walkable = |h: i32| !holes.contains(&h);
            let candidates: Vec<Candidate<'_>> = self
                .names
                .iter()
                .zip(&self.meshes)
                .map(|(n, m)| Candidate {
                    model: format!("{n}.nif"),
                    mesh: m,
                    placed: [
                        [1.0, 0.0, 0.0, 0.0],
                        [0.0, 1.0, 0.0, 0.0],
                        [0.0, 0.0, 1.0, 0.0],
                    ],
                })
                .collect();
            let out = classify(
                &candidates,
                filter,
                &Ground {
                    floor: &floor,
                    hex: &hex_at,
                    walkable: &walkable,
                },
            );
            let classes = self.names.iter().copied().zip(out.class.clone()).collect();
            (out, classes)
        }
    }

    fn hex_under(x: f64, y: f64) -> i32 {
        let projection = crate::tests::projection();
        let w = crate::tests::window();
        let plane = Plane::new(&projection, w.x_west, w.y_north).unwrap();
        let st = plane.tile_of_source([x, y]);
        let g = projection.screen([st[0] as f32, st[1] as f32, 0.0]);
        hex::pick([f64::from(g[0]), f64::from(g[1])]).unwrap()
    }

    /// A plaza under a deck held by stilts with braces, beside a grounded
    /// wall; a counter, a lamp post, a fence, a landmark with an overhang.
    fn plaza() -> Scene {
        let mut s = Scene {
            names: Vec::new(),
            meshes: Vec::new(),
        };
        s.add(
            "deck",
            vec![cuboid([-400.0, -400.0, 480.0], [400.0, 400.0, 520.0])],
        );
        for (k, (x, y)) in [
            (-370.0, -370.0),
            (370.0, -370.0),
            (-370.0, 370.0),
            (370.0, 370.0),
        ]
        .into_iter()
        .enumerate()
        {
            let name = ["stilt a", "stilt b", "stilt c", "stilt d"][k];
            s.add(
                name,
                vec![cuboid(
                    [x - 15.0, y - 15.0, 0.0],
                    [x + 15.0, y + 15.0, 480.0],
                )],
            );
        }
        // A diagonal brace between two stilts, and a level one at knee
        // height (not slender, not grounded, not overhead: excluded by
        // propagation alone; a level beam above the doorway height would
        // be overhead itself).
        s.add(
            "diagonal brace",
            vec![bar([-355.0, -370.0, 60.0], [355.0, -370.0, 420.0], 12.0)],
        );
        s.add(
            "level brace",
            vec![bar([-355.0, 370.0, 150.0], [355.0, 370.0, 150.0], 16.0)],
        );
        s.add(
            "wall",
            vec![cuboid([500.0, -20.0, 0.0], [900.0, 20.0, 300.0])],
        );
        s.add(
            "counter",
            vec![cuboid([-1340.0, -30.0, 0.0], [-1060.0, 30.0, 100.0])],
        );
        s.add(
            "lamp",
            vec![
                cuboid([-1510.0, 590.0, 0.0], [-1490.0, 610.0, 400.0]),
                cuboid([-1530.0, 570.0, 400.0], [-1470.0, 630.0, 420.0]),
            ],
        );
        s.add(
            "fence",
            vec![cuboid([-350.0, -1205.0, 0.0], [350.0, -1195.0, 120.0])],
        );
        s.add(
            "landmark",
            vec![
                cuboid([1000.0, 1000.0, 0.0], [2000.0, 2000.0, 600.0]),
                // A balcony over the plaza west of it, a part of its own.
                cuboid([700.0, 1200.0, 400.0], [1000.0, 1600.0, 440.0]),
            ],
        );
        s
    }

    #[test]
    fn the_deck_its_stilts_and_braces_go_and_grounded_things_stay() {
        let scene = plaza();
        let (out, classes) = scene.run(&StructureFilter::default(), &BTreeSet::new());
        let class = |n: &str| classes[n];
        assert_eq!(class("deck"), StructureClass::Overhead);
        for n in ["stilt a", "stilt b", "stilt c", "stilt d"] {
            assert_eq!(class(n), StructureClass::Support, "{n}");
        }
        assert_eq!(class("diagonal brace"), StructureClass::Support);
        assert_eq!(class("level brace"), StructureClass::Support);
        assert!(out.stats.propagated_components >= 1, "{:?}", out.stats);
        for n in ["wall", "counter", "lamp", "fence"] {
            assert_eq!(class(n), StructureClass::Kept, "{n}");
            let k = scene.names.iter().position(|m| *m == n).unwrap();
            assert!(out.keep[k].is_none(), "{n} whole");
        }
        // The landmark stays, less its balcony over the plaza.
        let k = scene.names.iter().position(|m| *m == "landmark").unwrap();
        assert_eq!(out.class[k], StructureClass::Kept);
        let keep = out.keep[k].as_ref().expect("in part");
        assert!(keep[0].iter().all(|k| *k) && keep[1].iter().all(|k| !*k));
        assert_eq!(out.stats.partial_references, 1);
        assert_eq!(out.stats.overhead_references, 1);
        assert_eq!(out.stats.support_references, 6);
        assert_eq!(
            out.stats.top_support[0],
            ("diagonal brace.nif".to_string(), 1)
        );
        // Nothing stands in a hole: no obstacle.
        assert!(out.obstacle_hexes.is_empty());
        let md = out.stats.to_markdown();
        assert!(
            md.contains("1 overhead") && md.contains("top overhead"),
            "{md}"
        );
        // Deterministic.
        let (again, _) = scene.run(&StructureFilter::default(), &BTreeSet::new());
        assert_eq!(again.stats, out.stats);
        assert_eq!(again.keep, out.keep);
    }

    #[test]
    fn a_stilt_in_a_navmesh_hole_keeps_its_hex_and_a_stump() {
        let scene = plaza();
        let hole = hex_under(-370.0, -370.0);
        let holes: BTreeSet<i32> = [hole].into();
        let (out, _) = scene.run(&StructureFilter::default(), &holes);
        assert_eq!(out.obstacle_hexes, holes);
        assert_eq!((out.stats.stumps, out.stats.invisible_obstacles), (1, 0));
        let k = scene.names.iter().position(|m| *m == "stilt a").unwrap();
        assert!(
            out.stumps[k]
                .as_ref()
                .is_some_and(|s| s[0].iter().all(|t| *t))
        );
        let bare = StructureFilter {
            stump_height: None,
            ..StructureFilter::default()
        };
        let (out, _) = scene.run(&bare, &holes);
        assert_eq!((out.stats.stumps, out.stats.invisible_obstacles), (0, 1));
        assert!(out.stumps.iter().all(Option::is_none));
    }

    #[test]
    fn a_stilt_under_an_upper_floor_goes_and_a_lone_lamp_post_stays() {
        let mut scene = Scene {
            names: Vec::new(),
            meshes: Vec::new(),
        };
        scene.add(
            "stilt",
            vec![cuboid([-15.0, -15.0, 0.0], [15.0, 15.0, 500.0])],
        );
        scene.add(
            "post",
            vec![cuboid([985.0, -15.0, 0.0], [1015.0, 15.0, 500.0])],
        );
        let p = |x: f32, y: f32| [x, y, 515.0];
        let upper = FloorField::from_triangles_with_reach(
            &[
                [p(-300.0, -300.0), p(300.0, -300.0), p(300.0, 300.0)],
                [p(-300.0, -300.0), p(300.0, 300.0), p(-300.0, 300.0)],
            ],
            32.0,
            0.0,
        );
        let filter = StructureFilter {
            upper_floor_fields: vec![upper],
            ..StructureFilter::default()
        };
        let (_, classes) = scene.run(&filter, &BTreeSet::new());
        assert_eq!(classes["stilt"], StructureClass::Support);
        assert_eq!(classes["post"], StructureClass::Kept);
        let (_, classes) = scene.run(&StructureFilter::default(), &BTreeSet::new());
        assert_eq!(classes["stilt"], StructureClass::Kept, "nothing to hold up");
        assert!(StructureFilter::default().validate().is_ok());
    }

    /// A wedge ramp from the floor at `x0` to `rise` at `x1`, `w` wide
    /// about y = 0: top face inclined, bottom flat.
    fn ramp(x0: f32, x1: f32, rise: f32, w: f32) -> Primitive {
        let mut p = cuboid([x0, -w / 2.0, 0.0], [x1, w / 2.0, 1.0]);
        for q in &mut p.positions {
            if q[2] > 0.5 {
                q[2] = rise * (q[0] - x0) / (x1 - x0) + 4.0;
            }
        }
        p
    }

    /// A stair of `n` steps of `riser` from `x0` along +x, `run` deep, with
    /// a landing `landing` deep at the top.
    fn stair(x0: f32, n: usize, riser: f32, run: f32, landing: f32) -> Vec<Primitive> {
        let mut parts: Vec<Primitive> = (0..n)
            .map(|i| {
                let a = x0 + i as f32 * run;
                cuboid([a, -100.0, 0.0], [a + run, 100.0, (i + 1) as f32 * riser])
            })
            .collect();
        let a = x0 + n as f32 * run;
        parts.push(cuboid(
            [a, -100.0, 0.0],
            [a + landing, 100.0, n as f32 * riser],
        ));
        parts
    }

    fn pocket_of(scene: &Scene, pocket: &Pocket) -> PocketOutcome {
        let projection = crate::tests::projection();
        let w = crate::tests::window();
        let plane = Plane::new(&projection, w.x_west, w.y_north).unwrap();
        let hex_at = |x: f64, y: f64| {
            let st = plane.tile_of_source([x, y]);
            let g = projection.screen([st[0] as f32, st[1] as f32, 0.0]);
            hex::pick([f64::from(g[0]), f64::from(g[1])])
        };
        let floor = |_: usize, _: f64, _: f64| 0.0;
        let candidates: Vec<Candidate<'_>> = scene
            .names
            .iter()
            .zip(&scene.meshes)
            .map(|(n, m)| Candidate {
                model: format!("{n}.nif"),
                mesh: m,
                placed: [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                ],
            })
            .collect();
        super::pocket(&candidates, pocket, &floor, &hex_at)
    }

    #[test]
    fn a_pocket_strips_ways_up_to_nowhere_and_keeps_the_rest() {
        let mut s = Scene {
            names: Vec::new(),
            meshes: Vec::new(),
        };
        // 0: the plaza slab; 1: a ramp up to 2: a deck; 3: a stair up to a
        // landing this level walks on; 4: a stair up into nothing; 5: a
        // sloped roof on 6: its house; 7: a short flight of three steps.
        s.add(
            "plaza",
            vec![cuboid([-3000.0, -3000.0, -10.0], [3000.0, 3000.0, 0.0])],
        );
        s.add("ramp", vec![ramp(-2000.0, -1200.0, 330.0, 160.0)]);
        s.add(
            "deck",
            vec![cuboid([-1200.0, -300.0, 330.0], [-600.0, 300.0, 350.0])],
        );
        s.add("stair landing", stair(0.0, 16, 20.0, 40.0, 400.0));
        let mut far = stair(0.0, 16, 20.0, 40.0, 200.0);
        for p in &mut far {
            for q in &mut p.positions {
                q[1] += 1200.0;
            }
        }
        s.add("stair nowhere", far);
        let mut roof = ramp(1600.0, 2000.0, 140.0, 400.0);
        for q in &mut roof.positions {
            q[2] += 300.0;
        }
        s.add("roof", vec![roof]);
        s.add(
            "house",
            vec![cuboid([1600.0, -200.0, 0.0], [2000.0, 200.0, 300.0])],
        );
        s.add(
            "steps",
            stair(0.0, 3, 20.0, 40.0, 100.0)
                .into_iter()
                .map(|mut p| {
                    for q in &mut p.positions {
                        q[1] -= 1200.0;
                    }
                    p
                })
                .collect(),
        );
        // Walkable: everything but the hexes under the high end of the ramp,
        // the deck, the house and the far stair's upper half.
        let mut holes = BTreeSet::new();
        let mut cover = |x0: f64, x1: f64, y0: f64, y1: f64| {
            let mut x = x0;
            while x <= x1 {
                let mut y = y0;
                while y <= y1 {
                    holes.insert(hex_under(x, y));
                    y += 20.0;
                }
                x += 20.0;
            }
        };
        cover(-1700.0, -600.0, -300.0, 300.0);
        cover(1600.0, 2000.0, -200.0, 200.0);
        cover(400.0, 840.0, 1100.0, 1300.0);
        let walkable: Vec<i32> = (0..40_000).filter(|h| !holes.contains(h)).collect();
        let pocket = Pocket {
            walkable_hexes: walkable,
            ..Pocket::default()
        };
        let out = pocket_of(&s, &pocket);
        let gone = |k: usize| {
            out.keep[k]
                .as_ref()
                .is_some_and(|m| m.iter().flatten().all(|v| !v))
        };
        let kept = |k: usize| out.keep[k].is_none();
        assert!(kept(0), "plaza");
        assert!(gone(1), "ramp");
        assert!(gone(2), "deck at the ramp's top");
        assert!(kept(3), "stair to a walkable landing");
        assert!(gone(4), "stair into nothing");
        assert!(kept(5) && kept(6), "sloped roof and its house");
        assert!(kept(7), "three steps");
        assert_eq!(
            (out.stats.ramps, out.stats.stairs, out.stats.decks),
            (1, 1, 1),
            "{:?}",
            out.stats
        );
        assert_eq!(out.stats.dropped_references, 3);
        assert!(
            out.stats
                .to_markdown()
                .contains("1 ramps, 1 stairs, 1 decks")
        );
        // Not sealed: counted, nothing stripped.
        let dry = pocket_of(
            &s,
            &Pocket {
                sealed: false,
                ..pocket.clone()
            },
        );
        assert!(dry.keep.iter().all(Option::is_none));
        assert_eq!(dry.stats.ramps, 1);
        assert!(Pocket::default().validate().is_ok());
        assert!(
            Pocket {
                min_walk_up: 1.5,
                ..Pocket::default()
            }
            .validate()
            .is_err()
        );
    }
}
