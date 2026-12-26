//! Raised ground between two pieces of a map (contracts 14.146).
//!
//! Outdoors, navmesh too high over the terrain
//! ([`BuildOptions::navmesh_max_height`]) is no ground: it is a roof's, a
//! rock's or a bridge's. Where a terrace is built up over falling terrain
//! that cuts through ground the source walks on one level. At most [`MOST`]
//! such hexes in a row are opened when
//!
//! - they lie on the shortest way between two pieces of ground that nothing
//!   else joins, and the lesser of the two has [`PIECE`] hexes or somebody
//!   standing on it;
//! - the source's navmesh leads over them from one piece to the other, on
//!   the level at which it leaves the first ([`LEVEL`]);
//! - no other triangle that is left out lies over or under them on another
//!   level (one that is taken would have made them ground already);
//! - the height alone shuts them: nothing stands there, and nothing that
//!   closes a way is gone round ([`Sides::round`]).
//!
//! Everything else over the limit stays shut.

use std::collections::BTreeSet;

use mir::{CellDoc, GroundSampler};

use crate::closers::Sides;
use crate::islands::components;
use crate::slopes::{ASIDE, Navmesh, TRIANGLES, from_way, ways};
use crate::walk::{Frame, Verdict};
use crate::{BuildOptions, PassageReport};

/// The most hexes in a row that are opened.
const MOST: usize = 2;
/// From how many hexes on a piece is worth a way of its own.
const PIECE: usize = 30;
/// How far (source units) a triangle on the way may lie over or under the
/// edge at which the way leaves the ground.
const LEVEL: f64 = 32.0;
/// What such a passage holds, in the report.
pub(crate) const HOLDS: &str = "raised ground the source walks";

/// The triangles that hang on `from` over shared edges, those included, at
/// most [`TRIANGLES`] away.
fn hanging(
    navmesh: &Navmesh,
    from: impl Iterator<Item = usize>,
    fits: impl Fn(usize) -> bool,
) -> BTreeSet<usize> {
    let mut seen: BTreeSet<usize> = from.filter(|n| fits(*n)).collect();
    let mut at: Vec<usize> = seen.iter().copied().collect();
    for _ in 0..TRIANGLES {
        let mut next = Vec::new();
        for n in at.iter().flat_map(|n| &navmesh.beside[*n]) {
            if fits(*n) && seen.insert(*n) {
                next.push(*n);
            }
        }
        at = next;
    }
    seen
}

/// The height of the edge two triangles share.
fn edge_height(navmesh: &Navmesh, a: usize, b: usize) -> Option<f64> {
    let [a, b] = [a, b].map(|n| navmesh.triangles[n]);
    let shared: Vec<f64> = a
        .iter()
        .filter(|p| b.iter().any(|q| (0..3).all(|c| (p[c] - q[c]).abs() < 1.0)))
        .map(|p| p[2])
        .collect();
    (!shared.is_empty()).then(|| shared.iter().sum::<f64>() / shared.len() as f64)
}

/// Whether the navmesh leads on one level from the first point of `way` to
/// the last, over left-out triangles at every point between.
fn leads(navmesh: &Navmesh, way: &[[f64; 2]]) -> bool {
    let [a, between @ .., b] = way else {
        return false;
    };
    let near = |n: usize| from_way(&navmesh.triangles[n], *a, *b) <= ASIDE;
    let ground = |n: usize| !navmesh.high[n] && near(n);
    let here = hanging(navmesh, navmesh.under(*a), ground);
    let there = hanging(navmesh, navmesh.under(*b), ground);
    let level = |n: usize, z: f64| {
        let t = &navmesh.triangles[n];
        t.iter().all(|p| (p[2] - z).abs() <= LEVEL)
    };
    here.iter().any(|n| {
        navmesh.beside[*n].iter().any(|first| {
            let Some(z) = edge_height(navmesh, *n, *first) else {
                return false;
            };
            let raised = |m: usize| navmesh.high[m] && near(m) && level(m, z);
            let over = hanging(navmesh, std::iter::once(*first), raised);
            over.iter()
                .flat_map(|m| &navmesh.beside[*m])
                .any(|m| there.contains(m) && level_edge(navmesh, *m, &over, z))
                && between.iter().all(|p| {
                    let left_out = || navmesh.under(*p).filter(|m| navmesh.high[*m]);
                    left_out().any(|m| over.contains(&m)) && left_out().all(|m| level(m, z))
                })
        })
    })
}

/// Whether the ground triangle `n` meets one of `over` at the height `z`.
fn level_edge(navmesh: &Navmesh, n: usize, over: &BTreeSet<usize>, z: f64) -> bool {
    navmesh.beside[n]
        .iter()
        .filter(|m| over.contains(m))
        .filter_map(|m| edge_height(navmesh, n, *m))
        .any(|h| (h - z).abs() <= LEVEL)
}

/// Opens the raised ground of one elevation. `free` says whether nothing but
/// the height shuts a hex; `people` are the hexes somebody stands on.
#[allow(clippy::too_many_arguments)]
pub(crate) fn open(
    frame: &Frame,
    sampler: &GroundSampler,
    cells: &[CellDoc],
    options: &BuildOptions,
    verdicts: &[Verdict],
    free: impl Fn(i32) -> bool,
    people: &[(String, i32)],
    walkable: &mut [bool],
    mut sides: Option<(&mut Sides, usize)>,
) -> Vec<PassageReport> {
    let mut out = Vec::new();
    if options.interior.is_some() || options.level.is_some() {
        return out;
    }
    let navmesh = Navmesh::of(cells, sampler, options);
    if !navmesh.high.contains(&true) {
        return out;
    }
    let point = |h: i32| frame.hex_centre_tile(h).map(|c| frame.source_of_tile(c));
    let shut: Vec<bool> = verdicts
        .iter()
        .enumerate()
        .map(|(h, v)| {
            let h = h as i32;
            *v == Verdict::OffNavmesh
                && !walkable[h as usize]
                && free(h)
                && point(h).is_some_and(|p| navmesh.under(p).any(|n| navmesh.high[n]))
        })
        .collect();
    if !shut.contains(&true) {
        return out;
    }
    let pieces = components(|h| walkable[h as usize]);
    // Per piece the one it has become part of, and what that one holds.
    let mut part: Vec<usize> = (0..pieces.len()).collect();
    let mut size = pieces.sizes().to_vec();
    let mut holds: Vec<Vec<String>> = vec![Vec::new(); pieces.len()];
    for (who, h) in people {
        if let Some(piece) = pieces.around(*h) {
            holds[piece].push(format!("critter {who}"));
        }
    }
    for way in ways(walkable, &shut, MOST) {
        let (Some(from), Some(to)) = (way.first().copied(), way.last().copied()) else {
            continue;
        };
        let (Some(a), Some(b)) = (pieces.of(from), pieces.of(to)) else {
            continue;
        };
        let (a, b) = (part[a], part[b]);
        if a == b {
            continue;
        }
        let (more, less) = if (size[b], a) > (size[a], b) {
            (b, a)
        } else {
            (a, b)
        };
        if size[less] < PIECE && holds[less].is_empty() {
            continue;
        }
        if let Some((sides, e)) = &sides
            && (sides.round(*e, from, to) || sides.closed(*e, from) || sides.closed(*e, to))
        {
            continue;
        }
        let Some(points) = way.iter().map(|h| point(*h)).collect::<Option<Vec<_>>>() else {
            continue;
        };
        if !leads(&navmesh, &points) {
            continue;
        }
        let mut opened = way[1..way.len() - 1].to_vec();
        for h in &opened {
            walkable[*h as usize] = true;
        }
        if let Some((sides, e)) = &mut sides {
            sides.join(*e, from, to);
        }
        opened.sort_unstable();
        let mut held = std::mem::take(&mut holds[less]);
        out.push(PassageReport {
            from,
            to,
            length: opened.len(),
            off_navmesh: 0,
            opened,
            island_size: size[less],
            island_hex: pieces.first_hex(less).unwrap_or(to),
            holds: std::iter::once(HOLDS.to_owned())
                .chain(held.iter().cloned())
                .collect(),
        });
        size[more] += size[less];
        holds[more].append(&mut held);
        for p in part.iter_mut().filter(|p| **p == less) {
            *p = more;
        }
    }
    out
}
