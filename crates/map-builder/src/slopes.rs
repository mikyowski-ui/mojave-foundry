//! Slopes the source walks up (contracts 14.125).
//!
//! A hex the source's navmesh covers is no ground where the terrain under
//! its centre is steeper than the limit. That shuts banks and ramps people
//! of the source walk: the navmesh lies over them, less steep than the
//! terrain at that one point. Where such hexes, [`MOST`] in a row at the
//! most, lie between two hexes of ground, they are opened when
//!
//! - the two are cut from each other, or [`LONG`] steps and more apart;
//! - the source's navmesh joins the two directly: over at most [`TRIANGLES`]
//!   triangles that share edges, none steeper than [`CLIMB`], none farther
//!   than [`ASIDE`] from the line between them;
//! - the slope alone shuts them: nothing stands there, and nothing that
//!   closes a way is gone round ([`Sides::round`]).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use mir::{CellDoc, GroundSampler};

use crate::closers::Sides;
use crate::walk::{Frame, HEXES, Verdict, neighbours};
use crate::{BuildOptions, PassageReport};

/// The most hexes in a row that are opened.
pub(crate) const MOST: usize = 3;
/// From how many steps on the way round is a long one.
pub(crate) const LONG: usize = 25;
/// The most triangles of the navmesh from one side to the other.
pub(crate) const TRIANGLES: usize = 6;
/// The steepest triangle walked: 50 degrees.
const CLIMB: f64 = 1.2;
/// How far (source units) a triangle on the way may lie from the line
/// between the two hexes: two hexes.
pub(crate) const ASIDE: f64 = 140.0;
/// How near (source units) a triangle must come to a hex centre to be the
/// ground there.
const UNDER: f64 = 24.0;
/// The side of a square of the triangle index, source units.
const SQUARE: f64 = 512.0;
/// What such a passage holds, in the report.
pub(crate) const HOLDS: &str = "a slope the source walks";

pub(crate) type Triangle = [[f64; 3]; 3];
/// An edge of a triangle, its ends in one order, by position.
type Edge = [[i64; 3]; 2];

/// The triangles of a map, with who shares an edge with whom.
pub(crate) struct Navmesh {
    pub(crate) triangles: Vec<Triangle>,
    /// Those too high over the terrain to be ground
    /// ([`BuildOptions::navmesh_max_height`]).
    pub(crate) high: Vec<bool>,
    pub(crate) beside: Vec<Vec<usize>>,
    squares: BTreeMap<(i64, i64), Vec<usize>>,
}

fn steepness(t: &Triangle) -> f64 {
    let [u, v] = [1, 2].map(|i| [0, 1, 2].map(|c| t[i][c] - t[0][c]));
    let n = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    if n[2] == 0.0 {
        f64::INFINITY
    } else {
        n[0].hypot(n[1]) / n[2].abs()
    }
}

/// How far a point is from a line between two points, seen from above.
fn from_line(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let length = d[0] * d[0] + d[1] * d[1];
    let u = if length > 0.0 {
        (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (a[0] + u * d[0] - p[0]).hypot(a[1] + u * d[1] - p[1])
}

fn holds(t: &Triangle, p: [f64; 2]) -> bool {
    let side =
        |a: [f64; 3], b: [f64; 3]| (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
    let s = [side(t[0], t[1]), side(t[1], t[2]), side(t[2], t[0])];
    s.iter().all(|v| *v >= 0.0) || s.iter().all(|v| *v <= 0.0)
}

/// How far a point is from a triangle, seen from above.
fn from_triangle(t: &Triangle, p: [f64; 2]) -> f64 {
    if holds(t, p) {
        return 0.0;
    }
    let flat = |i: usize| [t[i][0], t[i][1]];
    [(0, 1), (1, 2), (2, 0)]
        .map(|(a, b)| from_line(p, flat(a), flat(b)))
        .into_iter()
        .fold(f64::INFINITY, f64::min)
}

/// How far a triangle is from the line between two points, near enough: the
/// nearest of nine points of the line.
pub(crate) fn from_way(t: &Triangle, a: [f64; 2], b: [f64; 2]) -> f64 {
    (0..=8)
        .map(|i| {
            let u = f64::from(i) / 8.0;
            from_triangle(t, [a[0] + u * (b[0] - a[0]), a[1] + u * (b[1] - a[1])])
        })
        .fold(f64::INFINITY, f64::min)
}

impl Navmesh {
    /// The triangles of the cells outdoors. [`crate::walk::verdicts`] takes
    /// those that are not `high`.
    pub(crate) fn of(cells: &[CellDoc], sampler: &GroundSampler, options: &BuildOptions) -> Self {
        let mut triangles: Vec<Triangle> = Vec::new();
        let mut high = Vec::new();
        let mut edges: BTreeMap<Edge, Vec<usize>> = BTreeMap::new();
        for navmesh in cells
            .iter()
            .filter(|cell| !cell.is_interior())
            .flat_map(|cell| &cell.navmeshes)
        {
            for index in 0..navmesh.triangles.len() {
                let Some(corners) = navmesh.corners(index) else {
                    continue;
                };
                if corners.iter().flatten().any(|v| !v.is_finite()) {
                    continue;
                }
                high.push(corners.iter().all(|v| {
                    sampler
                        .height(v[0], v[1])
                        .is_some_and(|ground| v[2] - ground > options.navmesh_max_height)
                }));
                let n = triangles.len();
                let t = corners.map(|v| v.map(f64::from));
                for (a, b) in [(0, 1), (1, 2), (2, 0)] {
                    let mut edge = [t[a], t[b]].map(|p| p.map(|c| c.round() as i64));
                    edge.sort_unstable();
                    edges.entry(edge).or_default().push(n);
                }
                triangles.push(t);
            }
        }
        let mut beside = vec![Vec::new(); triangles.len()];
        for shared in edges.values() {
            for a in shared {
                beside[*a].extend(shared.iter().filter(|b| *b != a));
            }
        }
        let mut squares: BTreeMap<(i64, i64), Vec<usize>> = BTreeMap::new();
        for (n, t) in triangles.iter().enumerate() {
            let range = |c: usize| {
                let of = |v: f64| (v / SQUARE).floor() as i64;
                let low = t.iter().map(|p| p[c]).fold(f64::INFINITY, f64::min);
                let high = t.iter().map(|p| p[c]).fold(f64::NEG_INFINITY, f64::max);
                of(low - UNDER)..=of(high + UNDER)
            };
            for x in range(0) {
                for y in range(1) {
                    squares.entry((x, y)).or_default().push(n);
                }
            }
        }
        Self {
            triangles,
            high,
            beside,
            squares,
        }
    }

    pub(crate) fn under(&self, p: [f64; 2]) -> impl Iterator<Item = usize> {
        let square = p.map(|c| (c / SQUARE).floor() as i64);
        self.squares
            .get(&(square[0], square[1]))
            .into_iter()
            .flatten()
            .copied()
            .filter(move |n| from_triangle(&self.triangles[*n], p) <= UNDER)
    }

    /// Whether the navmesh leads from one point straight to the other.
    fn joins(&self, a: [f64; 2], b: [f64; 2]) -> bool {
        let fits = |n: usize| {
            !self.high[n]
                && steepness(&self.triangles[n]) <= CLIMB
                && from_way(&self.triangles[n], a, b) <= ASIDE
        };
        let goal: BTreeSet<usize> = self.under(b).filter(|n| fits(*n)).collect();
        let mut seen: BTreeSet<usize> = self.under(a).filter(|n| fits(*n)).collect();
        let mut at: Vec<usize> = seen.iter().copied().collect();
        for _ in 0..TRIANGLES {
            if at.iter().any(|n| goal.contains(n)) {
                return true;
            }
            let mut next = Vec::new();
            for n in at.iter().flat_map(|n| &self.beside[*n]) {
                if !seen.contains(n) && fits(*n) {
                    seen.insert(*n);
                    next.push(*n);
                }
            }
            at = next;
        }
        false
    }
}

/// The ground within [`LONG`] steps, that one not counted.
fn near(walkable: &[bool], from: i32) -> BTreeSet<i32> {
    let mut seen = BTreeSet::from([from]);
    let mut queue = VecDeque::from([(from, 0)]);
    while let Some((h, steps)) = queue.pop_front() {
        if steps + 1 >= LONG {
            continue;
        }
        for n in neighbours(h) {
            if walkable[n as usize] && seen.insert(n) {
                queue.push_back((n, steps + 1));
            }
        }
    }
    seen
}

/// The ways over at most `most` hexes of `shut` from ground to ground, by
/// length and hex.
pub(crate) fn ways(walkable: &[bool], shut: &[bool], most: usize) -> Vec<Vec<i32>> {
    let mut out: Vec<Vec<i32>> = Vec::new();
    for from in (0..HEXES as i32).filter(|h| walkable[*h as usize]) {
        // The shortest way to each hex of ground over there.
        let mut over: BTreeMap<i32, Vec<i32>> = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut at: Vec<Vec<i32>> = vec![vec![from]];
        for _ in 0..=most {
            let mut next = Vec::new();
            for way in &at {
                for n in way.last().into_iter().flat_map(|h| neighbours(*h)) {
                    let mut on = way.clone();
                    on.push(n);
                    if walkable[n as usize] {
                        if way.len() > 1 && n > from {
                            over.entry(n).or_insert(on);
                        }
                    } else if shut[n as usize] && way.len() <= most && seen.insert(n) {
                        next.push(on);
                    }
                }
            }
            at = next;
        }
        out.extend(over.into_values());
    }
    out.sort_by(|a, b| (a.len(), a).cmp(&(b.len(), b)));
    out
}

/// Opens the slopes of one elevation. `free` says whether nothing but the
/// slope shuts a hex.
#[allow(clippy::too_many_arguments)]
pub(crate) fn open(
    frame: &Frame,
    sampler: &GroundSampler,
    cells: &[CellDoc],
    options: &BuildOptions,
    verdicts: &[Verdict],
    free: impl Fn(i32) -> bool,
    walkable: &mut [bool],
    mut sides: Option<(&mut Sides, usize)>,
) -> Vec<PassageReport> {
    let mut out = Vec::new();
    if options.interior.is_some() || options.level.is_some() {
        return out;
    }
    let steep: Vec<bool> = verdicts
        .iter()
        .enumerate()
        .map(|(h, v)| *v == Verdict::TooSteep && !walkable[h] && free(h as i32))
        .collect();
    let ways = ways(walkable, &steep, MOST);
    if ways.is_empty() {
        return out;
    }
    let navmesh = Navmesh::of(cells, sampler, options);
    let point = |h: i32| frame.hex_centre_tile(h).map(|c| frame.source_of_tile(c));
    // The ground near the hex the last way began at, until a way is opened.
    let mut around: Option<(i32, BTreeSet<i32>)> = None;
    for way in ways {
        let (Some(from), Some(to)) = (way.first().copied(), way.last().copied()) else {
            continue;
        };
        if around.as_ref().is_none_or(|(h, _)| *h != from) {
            around = Some((from, near(walkable, from)));
        }
        if around.as_ref().is_some_and(|(_, seen)| seen.contains(&to)) {
            continue;
        }
        if let Some((sides, e)) = &sides
            && (sides.round(*e, from, to) || sides.closed(*e, from) || sides.closed(*e, to))
        {
            continue;
        }
        let (Some(a), Some(b)) = (point(from), point(to)) else {
            continue;
        };
        if !navmesh.joins(a, b) {
            continue;
        }
        let mut opened = way[1..way.len() - 1].to_vec();
        for h in &opened {
            walkable[*h as usize] = true;
        }
        if let Some((sides, e)) = &mut sides {
            sides.join(*e, from, to);
        }
        around = None;
        opened.sort_unstable();
        out.push(PassageReport {
            from,
            to,
            length: opened.len(),
            off_navmesh: 0,
            opened,
            island_size: 0,
            island_hex: to,
            holds: vec![HOLDS.to_owned()],
        });
    }
    out
}
