//! The world map: every area's source position projected onto the world
//! map's pixels (module notes of `crate::world`, "World map").

use std::collections::{BTreeMap, VecDeque};

use super::facts::{CELL_UNITS, WorldFacts};
use super::partition::Partition;

/// The pixels kept clear along the world's edges; the parked base areas
/// sit in the top-left corner inside it.
pub const EDGE_MARGIN_PX: i32 = 60;
/// An area's circle radius (`AreaSize::Small`).
pub const AREA_RADIUS_PX: i32 = 7;
/// The least distance between two areas' centres: their circles do not
/// meet.
pub const AREA_GAP_PX: i32 = 2 * AREA_RADIUS_PX + 2;
/// The step and reach of the search for a free pixel.
const SEARCH_STEP_PX: i32 = 2;
const SEARCH_REACH_PX: i32 = 240;

/// The offset taking a worldspace's source positions onto the main
/// worldspace's plane, and how it was found.
#[derive(Debug, Clone, PartialEq)]
pub struct Offset {
    pub offset: [f32; 2],
    pub from: String,
}

fn median(mut v: Vec<f32>) -> f32 {
    v.sort_by(f32::total_cmp);
    let n = v.len();
    if n == 0 {
        0.0
    } else if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) * 0.5
    }
}

/// Each worldspace's offset onto the main one: the median displacement
/// of the teleport doors between them (breadth first through other
/// worldspaces), else of an interior cluster's doors into both, else its
/// parent's offset when the parent is placed, else none.
pub fn offsets(facts: &WorldFacts, main: &str) -> BTreeMap<String, Offset> {
    // Pairwise displacements: (a, b) -> samples of (pos in b) - (pos in a).
    let mut pairs: BTreeMap<(String, String), Vec<[f32; 2]>> = BTreeMap::new();
    for c in &facts.crossings {
        if c.from_world == c.to_world {
            continue;
        }
        let d = [c.to[0] - c.from[0], c.to[1] - c.from[1]];
        pairs
            .entry((c.from_world.clone(), c.to_world.clone()))
            .or_default()
            .push(d);
        pairs
            .entry((c.to_world.clone(), c.from_world.clone()))
            .or_default()
            .push([-d[0], -d[1]]);
    }
    let mut via_cluster: BTreeMap<(String, String), Vec<[f32; 2]>> = BTreeMap::new();
    for cluster in &facts.clusters {
        for a in &cluster.exits {
            for b in &cluster.exits {
                if a.world != b.world {
                    via_cluster
                        .entry((a.world.clone(), b.world.clone()))
                        .or_default()
                        .push([b.at[0] - a.at[0], b.at[1] - a.at[1]]);
                }
            }
        }
    }
    let mut out: BTreeMap<String, Offset> = BTreeMap::new();
    out.insert(
        main.to_owned(),
        Offset {
            offset: [0.0, 0.0],
            from: "the main worldspace".to_owned(),
        },
    );
    for (table, how) in [
        (&pairs, "doors between worldspaces"),
        (&via_cluster, "an interior's doors into both"),
    ] {
        let mut queue: VecDeque<String> = out.keys().cloned().collect();
        while let Some(placed) = queue.pop_front() {
            let base = out[&placed].offset;
            for ((a, b), samples) in table.iter() {
                // samples: pos in b - pos in a; we know a's offset when a is
                // placed: offset_b = offset_a - median.
                if a != &placed || out.contains_key(b) {
                    continue;
                }
                let dx = median(samples.iter().map(|s| s[0]).collect());
                let dy = median(samples.iter().map(|s| s[1]).collect());
                out.insert(
                    b.clone(),
                    Offset {
                        offset: [base[0] - dx, base[1] - dy],
                        from: format!("{how} ({} doors)", samples.len()),
                    },
                );
                queue.push_back(b.clone());
            }
        }
    }
    // Parents.
    loop {
        let mut added = false;
        for (form, w) in &facts.worlds {
            if out.contains_key(form) {
                continue;
            }
            if let Some(p) = &w.parent
                && let Some(o) = out.get(p).cloned()
            {
                out.insert(
                    form.clone(),
                    Offset {
                        offset: o.offset,
                        from: "its parent worldspace's".to_owned(),
                    },
                );
                added = true;
            }
        }
        if !added {
            break;
        }
    }
    out
}

/// What the projection did, for the report.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Projection {
    /// The source rectangle mapped onto the world: west, south, east,
    /// north, and what it is.
    pub rect: [f32; 4],
    pub rect_from: String,
    pub scale: f64,
    /// Worldspace editor id to (offset, how found); unplaced worldspaces
    /// absent.
    pub offsets: BTreeMap<String, ([f32; 2], String)>,
    /// Areas with no source position, placed along the bottom edge.
    pub unplaced: Vec<String>,
    /// Areas beyond the rectangle, drawn on its edge.
    pub clamped: Vec<String>,
    /// Areas moved off their projected pixel, and how far.
    pub moved: Vec<(String, f32)>,
}

/// Sets every area's `world_xy` and `map_xy` (module notes).
pub fn project(p: &mut Partition, facts: &WorldFacts, world_px: [i32; 2]) -> Projection {
    let main = facts
        .world_by_editor_id(&p.main_worldspace)
        .map(|w| w.form.clone())
        .unwrap_or_default();
    let offs = offsets(facts, &main);
    let mut report = Projection::default();
    for (form, o) in &offs {
        let name = facts
            .worlds
            .get(form)
            .map_or(form.clone(), |w| w.editor_id.clone());
        report.offsets.insert(name, (o.offset, o.from.clone()));
    }
    let world_form = |editor: &str| facts.world_by_editor_id(editor).map(|w| w.form.clone());
    // Source positions.
    for area in &mut p.areas {
        let Some(form) = world_form(&area.worldspace) else {
            continue;
        };
        let Some(o) = offs.get(&form) else {
            area.world_xy = None;
            continue;
        };
        let at = area
            .markers
            .first()
            .and_then(|m| facts.markers.iter().find(|r| &r.form == m))
            .map(|m| m.at)
            .or_else(|| {
                // The centre of its first exterior map.
                p.maps
                    .iter()
                    .find(|m| {
                        m.is_exterior()
                            && m.label == area.name
                            && m.worldspace.as_deref() == Some(&area.worldspace)
                    })
                    .and_then(|m| m.centre)
            });
        area.world_xy = at.map(|a| [a[0] + o.offset[0], a[1] + o.offset[1]]);
    }
    // The rectangle: the main worldspace's world map cells, else every
    // placed area's extent.
    let placed: Vec<[f32; 2]> = p.areas.iter().filter_map(|a| a.world_xy).collect();
    let main_row = facts.worlds.get(&main);
    let from_map = main_row.and_then(|w| w.map_cells).and_then(|[nw, se]| {
        let west = nw[0].min(se[0]) as f32 * CELL_UNITS;
        let east = (nw[0].max(se[0]) + 1) as f32 * CELL_UNITS;
        let south = nw[1].min(se[1]) as f32 * CELL_UNITS;
        let north = (nw[1].max(se[1]) + 1) as f32 * CELL_UNITS;
        (east - west > CELL_UNITS && north - south > CELL_UNITS)
            .then_some([west, south, east, north])
    });
    let mut rect = match from_map {
        Some(r) => {
            report.rect_from = "the main worldspace's world map cells (MNAM)".to_owned();
            r
        }
        None => {
            report.rect_from = "the areas' extent".to_owned();
            let w = placed.iter().map(|q| q[0]).fold(f32::MAX, f32::min);
            let e = placed.iter().map(|q| q[0]).fold(f32::MIN, f32::max);
            let s = placed.iter().map(|q| q[1]).fold(f32::MAX, f32::min);
            let n = placed.iter().map(|q| q[1]).fold(f32::MIN, f32::max);
            if placed.is_empty() {
                [0.0, 0.0, CELL_UNITS, CELL_UNITS]
            } else {
                [
                    w - CELL_UNITS,
                    s - CELL_UNITS,
                    e + CELL_UNITS,
                    n + CELL_UNITS,
                ]
            }
        }
    };
    // The game's own world map rectangle is kept: an area beyond it is
    // drawn on its edge (counted); without one the rectangle holds every
    // area.
    if from_map.is_none() {
        for q in &placed {
            rect[0] = rect[0].min(q[0]);
            rect[1] = rect[1].min(q[1]);
            rect[2] = rect[2].max(q[0]);
            rect[3] = rect[3].max(q[1]);
        }
    }
    report.rect = rect;
    let inner = [
        (world_px[0] - 2 * EDGE_MARGIN_PX).max(1) as f64,
        (world_px[1] - 2 * EDGE_MARGIN_PX).max(1) as f64,
    ];
    let span = [
        f64::from((rect[2] - rect[0]).max(1.0)),
        f64::from((rect[3] - rect[1]).max(1.0)),
    ];
    let scale = (inner[0] / span[0]).min(inner[1] / span[1]);
    report.scale = scale;
    let pad = [
        (inner[0] - span[0] * scale) * 0.5,
        (inner[1] - span[1] * scale) * 0.5,
    ];
    let to_px = |q: [f32; 2]| -> [i32; 2] {
        let q = [q[0].clamp(rect[0], rect[2]), q[1].clamp(rect[1], rect[3])];
        [
            (f64::from(EDGE_MARGIN_PX) + pad[0] + f64::from(q[0] - rect[0]) * scale).round() as i32,
            (f64::from(EDGE_MARGIN_PX) + pad[1] + f64::from(rect[3] - q[1]) * scale).round() as i32,
        ]
    };
    // Place in area order; move off a taken spot to the nearest free one.
    let mut taken: Vec<[i32; 2]> = Vec::new();
    let mut bottom_x = EDGE_MARGIN_PX;
    let lo = [EDGE_MARGIN_PX / 2, EDGE_MARGIN_PX / 2];
    let hi = [
        world_px[0] - EDGE_MARGIN_PX / 2,
        world_px[1] - EDGE_MARGIN_PX / 2,
    ];
    let free = |at: [i32; 2], taken: &[[i32; 2]]| {
        at[0] >= lo[0]
            && at[1] >= lo[1]
            && at[0] <= hi[0]
            && at[1] <= hi[1]
            && taken.iter().all(|t| {
                let (dx, dy) = (i64::from(t[0] - at[0]), i64::from(t[1] - at[1]));
                dx * dx + dy * dy >= i64::from(AREA_GAP_PX).pow(2)
            })
    };
    for area in &mut p.areas {
        let wanted = match area.world_xy {
            Some(q) => {
                if q[0] < rect[0] || q[0] > rect[2] || q[1] < rect[1] || q[1] > rect[3] {
                    report.clamped.push(area.name.clone());
                }
                to_px(q)
            }
            None => {
                report.unplaced.push(area.name.clone());
                let at = [bottom_x, world_px[1] - EDGE_MARGIN_PX / 2 - AREA_RADIUS_PX];
                bottom_x += AREA_GAP_PX + 4;
                at
            }
        };
        let mut best = wanted;
        if !free(wanted, &taken) {
            let mut found = None;
            'search: for r in (SEARCH_STEP_PX..=SEARCH_REACH_PX).step_by(SEARCH_STEP_PX as usize) {
                // The ring's points in a fixed order: by angle step.
                let steps = (r * 4).max(8);
                for k in 0..steps {
                    let angle = std::f64::consts::TAU * f64::from(k) / f64::from(steps);
                    let at = [
                        wanted[0] + (f64::from(r) * angle.cos()).round() as i32,
                        wanted[1] + (f64::from(r) * angle.sin()).round() as i32,
                    ];
                    if free(at, &taken) {
                        found = Some(at);
                        break 'search;
                    }
                }
            }
            best = found.unwrap_or(wanted);
        }
        let moved = (((best[0] - wanted[0]).pow(2) + (best[1] - wanted[1]).pow(2)) as f32).sqrt();
        area.map_xy = best;
        area.moved_px = moved;
        if moved > 0.0 {
            report.moved.push((area.name.clone(), moved));
        }
        taken.push(best);
    }
    report
}

/// The radii an area's circle can take (`AreaSize`: Small, Medium, Large),
/// largest first.
const SIZES: [(vault_formats::fallout2::city::AreaSize, i32); 3] = [
    (vault_formats::fallout2::city::AreaSize::Large, 20),
    (vault_formats::fallout2::city::AreaSize::Medium, 13),
    (vault_formats::fallout2::city::AreaSize::Small, 7),
];

/// Each area's circle size, from the areas' world map pixels (`points`, in
/// area order): the largest whose radius is at most half (less one pixel)
/// the distance to the nearest other area, keeps
/// [`emit::city::CIRCLE_GAP`] clear of every circle the base areas can be
/// parked as in the top-left corner (centre `(r, r)`, radius `r`, for each
/// size), and stays inside the world; `Small` when none does (the
/// projection keeps [`AREA_GAP_PX`] between centres for that).
///
/// The engine heads for a city at a position jittered by up to 16 pixels
/// on each axis (SPEC-019 3.12.3) and enters it only when the journey ends
/// inside its circle; a Small circle (radius 7) holds about one arrival in
/// six, a Large one (radius 20) about 29 in 30. Two radii each at most half
/// the distance less one never let two circles meet.
pub fn area_sizes(
    points: &[[i32; 2]],
    world: [i32; 2],
) -> Vec<vault_formats::fallout2::city::AreaSize> {
    let dist = |a: [i32; 2], b: [i32; 2]| -> i32 {
        let d = i64::from(a[0] - b[0]).pow(2) + i64::from(a[1] - b[1]).pow(2);
        (d as f64).sqrt().floor() as i32
    };
    points
        .iter()
        .enumerate()
        .map(|(i, &at)| {
            let nearest = points
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, &other)| dist(at, other))
                .min()
                .unwrap_or(i32::MAX);
            let edge = at[0].min(at[1]).min(world[0] - at[0]).min(world[1] - at[1]);
            SIZES
                .iter()
                .find(|(_, r)| {
                    2 * r < nearest
                        && *r <= edge
                        && SIZES.iter().all(|(_, base)| {
                            dist(at, [*base, *base]) > base + r + emit::city::CIRCLE_GAP
                        })
                })
                .map_or(vault_formats::fallout2::city::AreaSize::Small, |(s, _)| *s)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use vault_formats::fallout2::city::AreaSize;

    #[test]
    fn each_circle_is_as_large_as_its_neighbours_allow() {
        let world = [1400, 1500];
        let points = [[500, 500], [900, 900], [930, 900], [700, 1200], [716, 1200]];
        let sizes = area_sizes(&points, world);
        assert_eq!(
            sizes,
            vec![
                AreaSize::Large,
                AreaSize::Medium,
                AreaSize::Medium,
                AreaSize::Small,
                AreaSize::Small
            ]
        );
        // No two circles meet (the engine's rule: centres at least the
        // radii and one apart).
        for i in 0..points.len() {
            for j in 0..i {
                let d = f64::from(points[i][0] - points[j][0])
                    .hypot(f64::from(points[i][1] - points[j][1]));
                assert!(d >= f64::from(sizes[i].radius() + sizes[j].radius() + 1));
            }
        }
        // A lone area by the edge or the parked corner stays small enough.
        assert_eq!(area_sizes(&[[15, 700]], world), vec![AreaSize::Medium]);
        assert_eq!(area_sizes(&[[60, 60]], world), vec![AreaSize::Small]);
        assert_eq!(area_sizes(&[[700, 700]], world), vec![AreaSize::Large]);
    }
}
