//! Things that close a way (contracts 14.82): a vault's gear door, a rock
//! fall, a force field, whatever a script or an animation opens, takes away
//! or puts there.
//!
//! In the source such a thing's body stops whoever walks. On a map it is one
//! object on one hex, or none, and people walked past it. The caller names
//! the things that can close a way ([`crate::BuildOptions::closers`]) with
//! the triangles of their bodies; which of them does, and where, comes from
//! the shape and the walked ground:
//!
//! - **Its hexes** on an elevation: the walked hexes where the body stands
//!   between [`KNEE`] and [`HEAD`] over the floor walked there. What hangs
//!   higher is walked under, what lies lower is stepped over, and a floor
//!   the body does not reach is not touched.
//! - **It closes a way** when, without those hexes, the walked ground within
//!   [`REGION`] steps falls into more than one part of [`SIDE`] hexes or
//!   more. A wide thing beside a way, with ground around it, closes none.
//!   Things that stand next to each other (the two leaves of a gate) are
//!   judged together, and each counts only when the way opens without it.
//!
//! The hexes get blocking objects of one prototype, beside the thing's own
//! object, which itself blocks no longer: the scripts show and hide them
//! with the thing's state. The plan goes on as if the way were open, so
//! nothing behind it counts as unreached; nobody is placed on such a hex.
//! No passage is dug round it ([`Sides::round`]). No exit grid, arrival or
//! entrance is covered. Each hex names the nearest hex outside all closed
//! ones, where somebody who stands there when it closes is put. A thing with
//! no object of its own on the elevation closes nothing there.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::plan::MapPlan;
use crate::walk::{self, Frame, HEXES, Verdict};

/// How far over the floor (source units) a body must reach to stop a walker:
/// higher than a step.
pub const KNEE: f32 = 40.0;
/// How far over the floor (source units) a body may begin and still stop a
/// walker: lower than his head.
pub const HEAD: f32 = 110.0;
/// How far (floor squares) from a body a hex centre counts as under it: at
/// this reach no line is crossed between two hexes left out.
pub const REACH: f64 = 0.28;
/// How far around (steps) the walked ground is looked at.
pub const REGION: u32 = 14;
/// The least hexes of a part of the walked ground a way leads to.
pub const SIDE: usize = 6;

/// A thing that can close a way.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Closer {
    /// The triangles of its body as placed, source units.
    pub body: Vec<[[f32; 3]; 3]>,
    /// The start: out of the way (open, or not there yet).
    pub open: bool,
    /// It opens and shuts when it is activated, as a door does.
    pub opens: bool,
    /// Of what opens: only a script moves it, by its animation.
    pub played: bool,
}

/// What the object of a closed hex is told by ([`crate::ObjectRef`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Closes {
    /// Where somebody who stands on the hex is put when it closes.
    pub out: Option<i32>,
    /// Its thing opens by itself ([`Closer::opens`]).
    pub opens: bool,
    /// [`Closer::played`].
    pub played: bool,
}

/// A hex a thing closes, and where somebody on it is put when it closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ClosedHex {
    pub hex: i32,
    pub out: Option<i32>,
}

/// What a thing closes on one elevation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosedWay {
    pub reference: String,
    pub hexes: Vec<ClosedHex>,
    /// Out of the way at the start.
    pub open: bool,
    /// [`Closer::opens`].
    pub opens: bool,
    /// [`Closer::played`].
    pub played: bool,
}

/// Every closed hex of an elevation, with the number of its object among
/// those of the things that close the same hex.
pub(crate) fn numbered(ways: &[ClosedWay]) -> Vec<(&ClosedWay, i32, usize, Closes)> {
    let mut on: BTreeMap<i32, usize> = BTreeMap::new();
    let mut out = Vec::new();
    for way in ways {
        for closed in &way.hexes {
            let n = on.entry(closed.hex).or_default();
            let closes = Closes {
                out: closed.out,
                opens: way.opens,
                played: way.played,
            };
            out.push((way, closed.hex, *n, closes));
            *n += 1;
        }
    }
    out
}

/// How many things close the same hex, at most.
pub(crate) fn most_on_one_hex(ways: &[ClosedWay]) -> usize {
    numbered(ways)
        .iter()
        .map(|(_, _, n, _)| n + 1)
        .max()
        .unwrap_or(0)
}

/// The part of `triangle` between two heights, seen from above.
fn slab(triangle: &[[f32; 3]; 3], low: f32, high: f32) -> Vec<[f32; 2]> {
    let mut points: Vec<[f32; 3]> = triangle.to_vec();
    for (limit, above) in [(low, true), (high, false)] {
        let inside = |p: &[f32; 3]| if above { p[2] >= limit } else { p[2] <= limit };
        let mut kept = Vec::with_capacity(points.len() + 1);
        for (i, a) in points.iter().enumerate() {
            let b = &points[(i + 1) % points.len()];
            if inside(a) {
                kept.push(*a);
            }
            if inside(a) != inside(b) {
                let t = (limit - a[2]) / (b[2] - a[2]);
                kept.push([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1]), limit]);
            }
        }
        points = kept;
        if points.is_empty() {
            break;
        }
    }
    points.into_iter().map(|p| [p[0], p[1]]).collect()
}

/// The walked heights over each of `hexes`: of the elevation's navmesh, and
/// outdoors where it has none of the ground.
fn floors(plan: &MapPlan, e: usize, hexes: &BTreeSet<i32>) -> BTreeMap<i32, Vec<f32>> {
    let input = plan.elevations[e].input;
    let options = &plan.elevations[e].options;
    let tolerance = f64::from(options.navmesh_tolerance) / plan.frame.tile_units();
    let mut out: BTreeMap<i32, Vec<f32>> = BTreeMap::new();
    let points: Vec<(i32, [f64; 2])> = hexes
        .iter()
        .filter_map(|h| Some((*h, plan.frame.hex_centre_tile(*h)?)))
        .collect();
    let mut add = |corners: [[f32; 3]; 3]| {
        let tri = corners.map(|v| plan.frame.tile_of_source(f64::from(v[0]), f64::from(v[1])));
        let (lo, hi) = tri.iter().fold(
            ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]),
            |(lo, hi), p| {
                (
                    [lo[0].min(p[0]), lo[1].min(p[1])],
                    [hi[0].max(p[0]), hi[1].max(p[1])],
                )
            },
        );
        for (hex, p) in &points {
            let near = (0..2).all(|k| p[k] >= lo[k] - tolerance && p[k] <= hi[k] + tolerance);
            if near && walk::covers(*p, tri, tolerance) {
                out.entry(*hex)
                    .or_default()
                    .push(height_at(&corners, &tri, *p));
            }
        }
    };
    match &input.interior {
        Some(interior) => {
            for corners in walk::on_level(plan.input.cells, interior) {
                add(corners);
            }
        }
        None => {
            for t in crate::storeys::read_triangles(plan.input.cells, false) {
                let on = input
                    .level
                    .as_ref()
                    .is_none_or(|l| l.triangles.contains(&(t.navmesh.clone(), t.index)));
                if on {
                    add(t.corners);
                }
            }
        }
    }
    if input.interior.is_none() {
        for (hex, p) in &points {
            if !out.contains_key(hex) {
                let [x, y] = plan.frame.source_of_tile(*p);
                out.extend(
                    input
                        .sampler
                        .height(x as f32, y as f32)
                        .map(|z| (*hex, vec![z])),
                );
            }
        }
    }
    out
}

/// The height of a triangle's plane at `p` (tile space), within the heights
/// of its corners.
fn height_at(corners: &[[f32; 3]; 3], tri: &[[f64; 2]; 3], p: [f64; 2]) -> f32 {
    let z = corners.map(|c| f64::from(c[2]));
    let [a, b, c] = tri;
    let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    if area.abs() < 1e-12 {
        return ((z[0] + z[1] + z[2]) / 3.0) as f32;
    }
    let u = ((p[0] - a[0]) * (c[1] - a[1]) - (p[1] - a[1]) * (c[0] - a[0])) / area;
    let v = ((b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])) / area;
    let height = z[0] + u * (z[1] - z[0]) + v * (z[2] - z[0]);
    let low = z.iter().copied().fold(f64::INFINITY, f64::min);
    let high = z.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    height.clamp(low, high) as f32
}

/// The hexes of `ground` near `body`, by its bounds.
fn near_body(frame: &Frame, body: &[[[f32; 3]; 3]], ground: &[bool]) -> BTreeSet<i32> {
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for v in body.iter().flatten() {
        let p = frame.tile_of_source(f64::from(v[0]), f64::from(v[1]));
        for k in 0..2 {
            lo[k] = lo[k].min(p[k] - REACH);
            hi[k] = hi[k].max(p[k] + REACH);
        }
    }
    (0..HEXES as i32)
        .filter(|h| ground[*h as usize])
        .filter(|h| {
            frame
                .hex_centre_tile(*h)
                .is_some_and(|p| (0..2).all(|k| p[k] >= lo[k] && p[k] <= hi[k]))
        })
        .collect()
}

/// The hexes of `hexes` the body stops a walker on, over the floors walked
/// there.
fn under_body(
    frame: &Frame,
    body: &[[[f32; 3]; 3]],
    hexes: &BTreeSet<i32>,
    floors: &BTreeMap<i32, Vec<f32>>,
) -> BTreeSet<i32> {
    // The slabs of the body over one floor height: a room has few.
    let mut slabs: BTreeMap<i32, Vec<Vec<[f64; 2]>>> = BTreeMap::new();
    let mut out = BTreeSet::new();
    for hex in hexes {
        let Some(p) = frame.hex_centre_tile(*hex) else {
            continue;
        };
        for floor in floors.get(hex).into_iter().flatten() {
            let step = (floor / 8.0).round() as i32;
            let shapes = slabs.entry(step).or_insert_with(|| {
                let floor = step as f32 * 8.0;
                body.iter()
                    .map(|t| slab(t, floor + KNEE, floor + HEAD))
                    .filter(|s| !s.is_empty())
                    .map(|s| {
                        s.iter()
                            .map(|v| frame.tile_of_source(f64::from(v[0]), f64::from(v[1])))
                            .collect()
                    })
                    .collect()
            });
            if shapes.iter().any(|s| crate::furniture::within(s, p, REACH)) {
                out.insert(*hex);
                break;
            }
        }
    }
    out
}

/// How many parts of [`SIDE`] hexes or more the ground within [`REGION`]
/// steps of `closed` falls into without it.
fn parts(ground: &[bool], closed: &BTreeSet<i32>) -> usize {
    let on = |h: i32| ground.get(h as usize).copied().unwrap_or(false);
    let mut steps: BTreeMap<i32, u32> = closed.iter().map(|h| (*h, 0)).collect();
    let mut queue: VecDeque<i32> = closed.iter().copied().collect();
    while let Some(h) = queue.pop_front() {
        let step = steps[&h];
        if step >= REGION {
            continue;
        }
        for n in walk::neighbours(h) {
            if on(n) && !steps.contains_key(&n) {
                steps.insert(n, step + 1);
                queue.push_back(n);
            }
        }
    }
    let mut seen: BTreeSet<i32> = closed.clone();
    let mut found = 0;
    for start in steps.keys() {
        if !seen.insert(*start) {
            continue;
        }
        let mut size = 0;
        let mut queue = VecDeque::from([*start]);
        while let Some(h) = queue.pop_front() {
            size += 1;
            for n in walk::neighbours(h) {
                if steps.contains_key(&n) && seen.insert(n) {
                    queue.push_back(n);
                }
            }
        }
        found += usize::from(size >= SIDE);
    }
    found
}

/// Which of `sets` (the hexes of the things on one elevation) close a way
/// (module notes).
fn closing(ground: &[bool], sets: &[(usize, BTreeSet<i32>)]) -> BTreeSet<usize> {
    // Groups of things that stand next to each other.
    let mut left: Vec<usize> = (0..sets.len()).collect();
    let mut out = BTreeSet::new();
    while let Some(first) = left.pop() {
        let mut group = vec![first];
        let mut at = 0;
        while at < group.len() {
            let wide: BTreeSet<i32> = sets[group[at]]
                .1
                .iter()
                .flat_map(|h| walk::neighbours(*h).chain([*h]))
                .collect();
            left.retain(|k| {
                let near = !sets[*k].1.is_disjoint(&wide);
                if near {
                    group.push(*k);
                }
                !near
            });
            at += 1;
        }
        let union = |skip: Option<usize>| -> BTreeSet<i32> {
            group
                .iter()
                .filter(|k| Some(**k) != skip)
                .flat_map(|k| sets[*k].1.iter().copied())
                .collect()
        };
        let all = parts(ground, &union(None));
        if all < 2 {
            continue;
        }
        for k in &group {
            let alone = group.len() == 1 || parts(ground, &sets[*k].1) >= 2;
            if alone || parts(ground, &union(Some(*k))) < all {
                out.insert(sets[*k].0);
            }
        }
    }
    out
}

/// What closes a way on one elevation.
struct Found {
    /// The ground as walked with every closer out of the way.
    ground: Vec<bool>,
    /// The hexes the closers' own objects block.
    own: BTreeMap<String, BTreeSet<i32>>,
    /// The things that close a way, each with its hexes.
    closing: Vec<(String, BTreeSet<i32>)>,
}

/// Judges the map's closers on elevation `e` (module notes).
fn find(plan: &MapPlan, e: usize) -> Found {
    let closers = &plan.input.options.closers;
    let elevation = &plan.elevations[e];
    // The hex a closer's own object stands on is walked too, unless something
    // else blocks it.
    let mut own: BTreeMap<String, BTreeSet<i32>> = BTreeMap::new();
    let mut other: BTreeSet<i32> = elevation.input.blocked_hexes.iter().copied().collect();
    for (reference, hexes) in &elevation.footprints.by_reference {
        if closers.contains_key(reference) {
            own.entry(reference.clone()).or_default().extend(hexes);
        } else {
            other.extend(hexes);
        }
    }
    for p in elevation.placements.iter() {
        if !crate::plan::engine_blocks(p.role, p.blocking) {
            continue;
        }
        if closers.contains_key(&p.reference) {
            own.entry(p.reference.clone()).or_default().insert(p.hex);
        } else {
            other.insert(p.hex);
        }
    }
    let mut ground = elevation.walkable.clone();
    for hex in own.values().flatten().filter(|h| !other.contains(h)) {
        if elevation.verdicts[*hex as usize] == Verdict::Blocked {
            ground[*hex as usize] = true;
        }
    }
    let mut kept: BTreeSet<i32> = elevation.grid_hexes();
    kept.extend(elevation.arrivals.iter().map(|(hex, _)| *hex));
    kept.extend(elevation.door_hexes.iter().copied());
    if e == plan.entrance_elevation {
        kept.extend(plan.entrance_hex());
    }
    // What has no picture here closes nothing: a wall nobody sees is worse
    // than an open way.
    let drawn: BTreeSet<&String> = elevation
        .placements
        .iter()
        .chain(elevation.hidden_placements.iter())
        .map(|p| &p.reference)
        .collect();
    let names: Vec<&String> = closers.keys().filter(|r| drawn.contains(r)).collect();
    let mut sets: Vec<(usize, BTreeSet<i32>)> = Vec::new();
    for (k, name) in names.iter().enumerate() {
        let body = &closers[*name].body;
        let near = near_body(&plan.frame, body, &ground);
        if near.is_empty() {
            continue;
        }
        let floors = floors(plan, e, &near);
        let hexes: BTreeSet<i32> = under_body(&plan.frame, body, &near, &floors)
            .into_iter()
            .filter(|h| !kept.contains(h))
            .collect();
        if !hexes.is_empty() {
            sets.push((k, hexes));
        }
    }
    let closing = closing(&ground, &sets);
    sets.retain(|(k, _)| closing.contains(k));
    Found {
        ground,
        own,
        closing: sets
            .into_iter()
            .map(|(k, hexes)| (names[k].clone(), hexes))
            .collect(),
    }
}

/// Which side of the things that close a way each hex of a map lies on, by
/// elevation: what is walked together while they are shut (`shut`) and once
/// they are open (`open`), over the map's own ground and stairs; 0 off it and
/// on a closed hex.
pub(crate) struct Sides {
    shut: Vec<Vec<u32>>,
    open: Vec<Vec<u32>>,
}

impl Sides {
    /// Whether a passage between two hexes of elevation `e` would lead round
    /// what closes a way: they are joined, but only through it.
    pub(crate) fn round(&self, e: usize, a: i32, b: i32) -> bool {
        let of = |label: &[Vec<u32>], h: i32| label[e][h as usize];
        let joined = of(&self.open, a) != 0 && of(&self.open, a) == of(&self.open, b);
        joined && of(&self.shut, a) != of(&self.shut, b)
    }

    /// Whether the two are on one side, or both on none.
    pub(crate) fn same(&self, e: usize, a: i32, b: i32) -> bool {
        self.shut[e][a as usize] == self.shut[e][b as usize]
            && self.open[e][a as usize] == self.open[e][b as usize]
    }

    /// Whether a thing closes the hex.
    pub(crate) fn closed(&self, e: usize, h: i32) -> bool {
        self.open[e][h as usize] != 0 && self.shut[e][h as usize] == 0
    }

    /// A passage joined the two: one side from now on.
    pub(crate) fn join(&mut self, e: usize, a: i32, b: i32) {
        for label in [&mut self.shut, &mut self.open] {
            let (keep, gone) = (label[e][a as usize], label[e][b as usize]);
            if keep == 0 || gone == 0 {
                continue;
            }
            for l in label.iter_mut().flatten().filter(|l| **l == gone) {
                *l = keep;
            }
        }
    }

    /// `floors`: per elevation the walked ground, and the hexes of it that
    /// things close.
    pub(crate) fn new(floors: &[(Vec<bool>, BTreeSet<i32>)], joins: &Joins) -> Self {
        let label = |shut: bool| {
            let mut out = vec![vec![0u32; HEXES]; floors.len()];
            let mut next = 0;
            for start in (0..floors.len()).flat_map(|e| (0..HEXES as i32).map(move |h| (e, h))) {
                let mut queue = VecDeque::from([start]);
                next += 1;
                while let Some((e, h)) = queue.pop_front() {
                    let (ground, closed) = &floors[e];
                    let free = ground[h as usize] && !(shut && closed.contains(&h));
                    if !free || out[e][h as usize] != 0 {
                        continue;
                    }
                    out[e][h as usize] = next;
                    queue.extend(walk::neighbours(h).map(|n| (e, n)));
                    queue.extend(joins.get(&(e, h)).into_iter().flatten());
                }
            }
            out
        };
        Sides {
            shut: label(true),
            open: label(false),
        }
    }
}

/// The sides of map `m`; `None` when nothing closes a way on it.
pub(crate) fn sides(plan: &MapPlan, m: usize) -> Option<Sides> {
    if plan.input.options.closers.is_empty() {
        return None;
    }
    let found: Vec<Found> = (0..plan.elevations.len()).map(|e| find(plan, e)).collect();
    if found.iter().all(|f| f.closing.is_empty()) {
        return None;
    }
    let floors: Vec<(Vec<bool>, BTreeSet<i32>)> = found
        .into_iter()
        .map(|f| {
            let closed = f.closing.into_iter().flat_map(|(_, hexes)| hexes);
            (f.ground, closed.collect())
        })
        .collect();
    let mut joins: Joins = BTreeMap::new();
    for (from, elevation) in plan.elevations.iter().enumerate() {
        for link in elevation.links.iter().filter(|l| l.to.0 == m) {
            let to = (usize::from(link.to.1), link.to.2);
            for grid in &link.grid {
                joins.entry((from, *grid)).or_default().push(to);
                joins.entry(to).or_default().push((from, *grid));
            }
        }
    }
    Some(Sides::new(&floors, &joins))
}

/// Where the stairs of a map lead, both ways: elevation and hex.
pub(crate) type Joins = BTreeMap<(usize, i32), Vec<(usize, i32)>>;

/// Finds what the map's closers close (module notes).
pub(crate) fn plan_closers(plan: &mut MapPlan) {
    let closers = &plan.input.options.closers;
    if closers.is_empty() {
        return;
    }
    for e in 0..plan.elevations.len() {
        let Found {
            ground,
            own,
            closing,
        } = find(plan, e);
        let covered: BTreeSet<i32> = closing
            .iter()
            .flat_map(|(_, hexes)| hexes.iter().copied())
            .collect();
        if covered.is_empty() {
            continue;
        }
        let out = ways_out(&ground, &covered);
        let mut ways = Vec::new();
        for (name, hexes) in &closing {
            let closer = &closers[name];
            ways.push(ClosedWay {
                reference: name.clone(),
                hexes: hexes
                    .iter()
                    .map(|hex| ClosedHex {
                        hex: *hex,
                        out: out.get(hex).copied(),
                    })
                    .collect(),
                open: closer.open,
                opens: closer.opens,
                played: closer.played,
            });
        }
        let named: BTreeSet<&str> = ways.iter().map(|w| w.reference.as_str()).collect();
        // The thing's own object blocks no more: its hexes do.
        let placements: Vec<crate::Placement> = plan.elevations[e]
            .placements
            .iter()
            .map(|p| crate::Placement {
                blocking: p.blocking && !named.contains(p.reference.as_str()),
                ..p.clone()
            })
            .collect();
        let freed: Vec<i32> = own
            .iter()
            .filter(|(reference, _)| named.contains(reference.as_str()))
            .flat_map(|(_, hexes)| hexes.iter().copied())
            .filter(|h| ground[*h as usize] && !plan.elevations[e].walkable[*h as usize])
            .collect();
        let elevation = &mut plan.elevations[e];
        elevation.placements = std::borrow::Cow::Owned(placements);
        for p in &mut elevation.hidden_placements {
            p.blocking &= !named.contains(p.reference.as_str());
        }
        for hex in &freed {
            let hex = *hex as usize;
            elevation.walkable[hex] = true;
            elevation.engine_blocked[hex] = false;
            elevation.placement_blocks[hex] = false;
            elevation.verdicts[hex] = Verdict::Walkable;
        }
        if !freed.is_empty() {
            elevation.border = walk::sealing_border(
                &elevation.walkable,
                &elevation.engine_blocked,
                &elevation.open,
            );
        }
        elevation.ways.extend(covered);
        elevation.closed_ways = ways;
    }
}

/// For each of `covered` the nearest hex of `ground` outside it.
fn ways_out(ground: &[bool], covered: &BTreeSet<i32>) -> BTreeMap<i32, i32> {
    let mut out: BTreeMap<i32, i32> = BTreeMap::new();
    let mut queue = VecDeque::new();
    for hex in covered {
        let free = walk::neighbours(*hex)
            .find(|n| ground.get(*n as usize).copied().unwrap_or(false) && !covered.contains(n));
        if let Some(free) = free {
            out.insert(*hex, free);
            queue.push_back(*hex);
        }
    }
    while let Some(hex) = queue.pop_front() {
        let to = out[&hex];
        for n in walk::neighbours(hex) {
            if covered.contains(&n) && !out.contains_key(&n) {
                out.insert(n, to);
                queue.push_back(n);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A room of `columns` by `rows` hexes from hex (60, 60).
    fn room(columns: std::ops::Range<i32>, rows: std::ops::Range<i32>) -> Vec<bool> {
        let mut out = vec![false; HEXES];
        for row in rows {
            for column in columns.clone() {
                out[(row * 200 + column) as usize] = true;
            }
        }
        out
    }

    fn row_of(columns: std::ops::Range<i32>, row: i32) -> BTreeSet<i32> {
        columns.map(|c| row * 200 + c).collect()
    }

    #[test]
    fn a_thing_across_a_way_closes_it_and_one_beside_it_does_not() {
        let ground = room(60..70, 60..80);
        let across = row_of(60..70, 70);
        assert_eq!(closing(&ground, &[(0, across)]), BTreeSet::from([0]));
        // As wide, but with ground around its end.
        let beside = row_of(60..68, 70);
        assert_eq!(closing(&ground, &[(0, beside)]), BTreeSet::new());
        // Behind it only a corner nobody goes to.
        let corner = row_of(60..70, 60);
        assert_eq!(closing(&ground, &[(0, corner)]), BTreeSet::new());
    }

    #[test]
    fn the_leaves_of_a_gate_are_judged_together() {
        let ground = room(60..70, 60..80);
        let left = row_of(60..65, 70);
        let right = row_of(65..70, 70);
        // A crate beside the left leaf takes no part in it.
        let crate_ = row_of(61..63, 71);
        let sets = [(0, left), (1, right), (2, crate_)];
        assert_eq!(closing(&ground, &sets), BTreeSet::from([0, 1]));
    }

    #[test]
    fn the_sides_of_a_closed_way_are_known_across_the_stairs() {
        // Below, a room parted by a gate on row 70. Above, two rooms over its
        // near side and one over its far side, each with stairs down.
        let below = room(60..70, 60..80);
        let gate = row_of(60..70, 70);
        let mut above = room(60..70, 60..62);
        for row in [65, 75] {
            for hex in row_of(60..70, row) {
                above[hex as usize] = true;
            }
        }
        let mut floors = [(below, gate), (above, BTreeSet::new())];
        let at = |row: i32| row * 200 + 64;
        let mut joins: Joins = BTreeMap::new();
        for row in [61, 65, 75] {
            joins.insert((0, at(row)), vec![(1, at(row))]);
            joins.insert((1, at(row)), vec![(0, at(row))]);
        }
        let mut sides = Sides::new(&floors, &joins);
        assert!(sides.round(1, at(61), at(75)), "only through the gate");
        assert!(sides.round(1, at(75), at(65)));
        assert!(!sides.round(1, at(61), at(65)), "both on its near side");
        assert!(sides.round(0, at(69), at(71)));
        // Once something joins the two, nothing leads round any more.
        sides.join(1, at(61), at(75));
        assert!(!sides.round(1, at(65), at(75)) && !sides.round(0, at(69), at(71)));
        // No stairs down on the far side: nothing joins it, a passage may.
        joins.retain(|(_, h), _| *h != at(75));
        let mut sides = Sides::new(&floors, &joins);
        assert!(!sides.round(1, at(61), at(75)));
        // But then it is on the near side, and not free to be joined to the
        // far one as well.
        sides.join(1, at(61), at(75));
        assert!(!sides.round(1, at(65), at(75)));
        // The gate gone: a passage changes nothing for anybody.
        floors[0].1.clear();
        joins.insert((1, at(75)), vec![(0, at(75))]);
        assert!(!Sides::new(&floors, &joins).round(1, at(61), at(75)));
    }

    #[test]
    fn who_stands_in_a_closing_thing_has_a_way_out() {
        let ground = room(60..70, 60..80);
        let thick: BTreeSet<i32> = (69..72).flat_map(|r| row_of(60..70, r)).collect();
        let out = ways_out(&ground, &thick);
        assert_eq!(out.len(), thick.len());
        assert!(
            out.values()
                .all(|h| ground[*h as usize] && !thick.contains(h))
        );
    }

    #[test]
    fn only_what_stands_between_knee_and_head_is_in_the_way() {
        let wall = |low: f32, high: f32| [[0.0, 0.0, low], [100.0, 0.0, low], [0.0, 0.0, high]];
        assert!(!slab(&wall(0.0, 200.0), KNEE, HEAD).is_empty());
        // A sill, and a beam overhead.
        assert!(slab(&wall(0.0, 20.0), KNEE, HEAD).is_empty());
        assert!(slab(&wall(130.0, 300.0), KNEE, HEAD).is_empty());
    }
}
