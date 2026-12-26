//! The world map: every area's source position projected onto the world
//! map's pixels (module notes of `crate::world`, "World map").

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::facts::{CELL_UNITS, WorldFacts};
use super::partition::{Area, Partition, PlannedMap};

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

/// Displacements collected between pairs of worldspaces `(from_world, to_world)`.
type WorldspacePairs = BTreeMap<(String, String), Vec<[f32; 2]>>;

/// Pairwise worldspace displacements: direct door crossings and shared interior clusters.
fn worldspace_links(facts: &WorldFacts) -> (WorldspacePairs, WorldspacePairs) {
    let mut pairs: WorldspacePairs = BTreeMap::new();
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
    (pairs, via_cluster)
}

/// Offsets reachable from `seed` through `pairs`, `via_cluster`, and parent links.
fn offsets_from(
    facts: &WorldFacts,
    seed: &str,
    seed_label: &str,
    pairs: &BTreeMap<(String, String), Vec<[f32; 2]>>,
    via_cluster: &BTreeMap<(String, String), Vec<[f32; 2]>>,
) -> BTreeMap<String, Offset> {
    let mut out: BTreeMap<String, Offset> = BTreeMap::new();
    out.insert(
        seed.to_owned(),
        Offset {
            offset: [0.0, 0.0],
            from: seed_label.to_owned(),
        },
    );
    for (table, how) in [
        (pairs, "doors between worldspaces"),
        (via_cluster, "an interior's doors into both"),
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

/// Each worldspace's offset onto the main one: the median displacement
/// of the teleport doors between them (breadth first through other
/// worldspaces), else of an interior cluster's doors into both, else its
/// parent's offset when the parent is placed, else none.
pub fn offsets(facts: &WorldFacts, main: &str) -> BTreeMap<String, Offset> {
    let (pairs, via_cluster) = worldspace_links(facts);
    offsets_from(facts, main, "the main worldspace", &pairs, &via_cluster)
}

/// One off-main worldspace group projected into a 2D inset box on the world map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsetReport {
    /// Owning plugin (or worldspace editor id when no plugin prefix exists).
    pub group: String,
    /// Distinct worldspace editor ids placed inside this inset.
    pub worldspaces: Vec<String>,
    /// Number of areas placed inside this inset.
    pub areas: usize,
    /// Pixel bounds `[west, north, east, south]` of the inset rectangle.
    pub box_px: [i32; 4],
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
    /// Off-main worldspace groups placed into 2D inset boxes along the bottom band.
    pub insets: Vec<InsetReport>,
    /// Areas with no source position at all, placed along the bottom edge.
    pub unplaced: Vec<String>,
    /// Areas beyond the rectangle, drawn on its edge.
    pub clamped: Vec<String>,
    /// Areas moved off their projected pixel, and how far.
    pub moved: Vec<(String, f32)>,
    /// Every area's projected pixel, in area order.
    pub wanted: Vec<[i32; 2]>,
    /// What `super::spacing` did, when the world file asks for it.
    pub spacing: Option<String>,
}

/// Local source `(x, y)` of an area inside its own worldspace: its first
/// marker, else the centre of its first exterior map.
fn area_local_xy(area: &Area, maps: &[PlannedMap], facts: &WorldFacts) -> Option<[f32; 2]> {
    area.markers
        .first()
        .and_then(|m| facts.markers.iter().find(|r| &r.form == m))
        .map(|m| m.at)
        .or_else(|| {
            maps.iter()
                .find(|m| {
                    m.is_exterior()
                        && m.label == area.name
                        && m.worldspace.as_deref() == Some(&area.worldspace)
                })
                .and_then(|m| m.centre)
        })
}

/// Owning plugin prefix of a worldspace form key (`plugin.esm:000800` -> `plugin.esm`),
/// falling back to the worldspace editor id when there is no colon.
fn group_key(world_form: &str, world_editor_id: &str) -> String {
    world_form
        .split_once(':')
        .map_or_else(|| world_editor_id.to_owned(), |(p, _)| p.to_owned())
}

/// Computes target inset pixels for off-main areas (those whose worldspace has
/// no door/parent path to the main worldspace). Groups off-main areas by owning
/// plugin, links connected sub-worldspaces inside each group, packs disconnected
/// sub-worldspaces side-by-side in local coordinates, and projects each group
/// north-up into a non-overlapping 2D inset box along the bottom band.
fn off_main_insets(
    areas: &[Area],
    maps: &[PlannedMap],
    facts: &WorldFacts,
    offs: &BTreeMap<String, Offset>,
    pairs: &BTreeMap<(String, String), Vec<[f32; 2]>>,
    via_cluster: &BTreeMap<(String, String), Vec<[f32; 2]>>,
    world_px: [i32; 2],
) -> (BTreeMap<usize, [i32; 2]>, Vec<InsetReport>) {
    let world_form = |editor: &str| facts.world_by_editor_id(editor).map(|w| w.form.clone());
    // Collect off-main areas grouped by owning plugin, preserving deterministic order.
    let mut by_group: BTreeMap<String, Vec<(usize, String, [f32; 2])>> = BTreeMap::new();
    for (idx, area) in areas.iter().enumerate() {
        if area.world_xy.is_some() {
            continue;
        }
        let Some(form) = world_form(&area.worldspace) else {
            continue;
        };
        if offs.contains_key(&form) {
            continue;
        }
        let Some(local) = area_local_xy(area, maps, facts) else {
            continue;
        };
        let key = group_key(&form, &area.worldspace);
        by_group.entry(key).or_default().push((idx, form, local));
    }
    if by_group.is_empty() {
        return (BTreeMap::new(), Vec::new());
    }

    // Build local 2D coordinates per group (stitching connected sub-worldspaces
    // via offsets_from and placing disconnected sub-components side-by-side).
    struct GroupLayout {
        group: String,
        worldspaces: Vec<String>,
        points: Vec<(usize, [f32; 2])>,
    }
    let mut groups: Vec<GroupLayout> = Vec::new();
    for (group, entries) in by_group {
        let mut ws_forms: Vec<String> = Vec::new();
        for (_, f, _) in &entries {
            if !ws_forms.contains(f) {
                ws_forms.push(f.clone());
            }
        }
        let mut local_offs: BTreeMap<String, [f32; 2]> = BTreeMap::new();
        let mut cursor_x = 0.0f32;
        for seed in &ws_forms {
            if local_offs.contains_key(seed) {
                continue;
            }
            let sub = offsets_from(facts, seed, "inset seed", pairs, via_cluster);
            let sub_forms: BTreeSet<String> = ws_forms
                .iter()
                .filter(|f| sub.contains_key(*f) && !local_offs.contains_key(*f))
                .cloned()
                .collect();
            let mut min_x = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            let mut min_y = f32::INFINITY;
            for (_, f, pt) in &entries {
                if sub_forms.contains(f) {
                    let o = sub[f].offset;
                    let x = pt[0] + o[0];
                    let y = pt[1] + o[1];
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                }
            }
            let shift_x = if min_x.is_finite() {
                cursor_x - min_x
            } else {
                0.0
            };
            let shift_y = if min_y.is_finite() { -min_y } else { 0.0 };
            for f in sub_forms {
                let o = sub[&f].offset;
                local_offs.insert(f, [o[0] + shift_x, o[1] + shift_y]);
            }
            let span_x = if min_x.is_finite() && max_x.is_finite() {
                (max_x - min_x).max(CELL_UNITS)
            } else {
                CELL_UNITS
            };
            cursor_x += span_x + CELL_UNITS * 2.0;
        }
        let points: Vec<(usize, [f32; 2])> = entries
            .iter()
            .map(|(idx, f, pt)| {
                let o = local_offs.get(f).copied().unwrap_or([0.0, 0.0]);
                (*idx, [pt[0] + o[0], pt[1] + o[1]])
            })
            .collect();
        let worldspaces: Vec<String> = ws_forms
            .iter()
            .map(|f| {
                facts
                    .worlds
                    .get(f)
                    .map_or_else(|| f.clone(), |w| w.editor_id.clone())
            })
            .collect();
        groups.push(GroupLayout {
            group,
            worldspaces,
            points,
        });
    }

    // Allocate non-overlapping 2D inset boxes across the bottom band of the map.
    let x_lo = EDGE_MARGIN_PX;
    let x_hi = (world_px[0] - EDGE_MARGIN_PX).max(x_lo + AREA_GAP_PX * 2);
    let y_hi = world_px[1] - EDGE_MARGIN_PX / 2 - AREA_RADIUS_PX;
    let max_areas = groups.iter().map(|g| g.points.len()).max().unwrap_or(1);
    let target_rows = ((max_areas as f64).sqrt().ceil() as i32).clamp(2, 8);
    let band_h = (target_rows * (AREA_GAP_PX + 6)).clamp(64, 180);
    let y_lo = (y_hi - band_h).max(EDGE_MARGIN_PX);

    let gap = AREA_GAP_PX * 2;
    let total_gap = gap * (groups.len().saturating_sub(1) as i32);
    let avail_w = (x_hi - x_lo - total_gap).max(groups.len() as i32 * AREA_GAP_PX);
    let weights: Vec<f64> = groups
        .iter()
        .map(|g| (g.points.len() as f64).sqrt().max(1.0))
        .collect();
    let total_w: f64 = weights.iter().sum();

    let mut wanted_px: BTreeMap<usize, [i32; 2]> = BTreeMap::new();
    let mut reports: Vec<InsetReport> = Vec::new();
    let mut cur_x = x_lo;
    for (gi, g) in groups.into_iter().enumerate() {
        let bx0 = cur_x;
        let bx1 = if gi + 1 == weights.len() {
            x_hi
        } else {
            let w =
                ((f64::from(avail_w) * weights[gi] / total_w).round() as i32).max(AREA_GAP_PX * 2);
            (bx0 + w).min(x_hi)
        };
        cur_x = (bx1 + gap).min(x_hi);
        let box_px = [bx0, y_lo, bx1, y_hi];
        let bw = f64::from((bx1 - bx0).max(1));
        let bh = f64::from((y_hi - y_lo).max(1));
        let min_x = g
            .points
            .iter()
            .map(|(_, p)| p[0])
            .fold(f32::INFINITY, f32::min);
        let max_x = g
            .points
            .iter()
            .map(|(_, p)| p[0])
            .fold(f32::NEG_INFINITY, f32::max);
        let min_y = g
            .points
            .iter()
            .map(|(_, p)| p[1])
            .fold(f32::INFINITY, f32::min);
        let max_y = g
            .points
            .iter()
            .map(|(_, p)| p[1])
            .fold(f32::NEG_INFINITY, f32::max);
        let sx = f64::from((max_x - min_x).max(0.0));
        let sy = f64::from((max_y - min_y).max(0.0));
        for (idx, pt) in &g.points {
            let nx = if sx > 1e-3 {
                f64::from(pt[0] - min_x) / sx
            } else {
                0.5
            };
            let ny = if sy > 1e-3 {
                f64::from(max_y - pt[1]) / sy
            } else {
                0.5
            };
            let px = (f64::from(bx0) + nx * bw).round() as i32;
            let py = (f64::from(y_lo) + ny * bh).round() as i32;
            wanted_px.insert(*idx, [px, py]);
        }
        reports.push(InsetReport {
            group: g.group,
            worldspaces: g.worldspaces,
            areas: g.points.len(),
            box_px,
        });
    }
    (wanted_px, reports)
}

/// The least and the greatest pixel an area is moved to.
pub(super) fn bounds(world_px: [i32; 2]) -> ([i32; 2], [i32; 2]) {
    let edge = EDGE_MARGIN_PX / 2;
    ([edge, edge], [world_px[0] - edge, world_px[1] - edge])
}

/// The free pixel nearest to `wanted` (itself when free: inside the bounds
/// and [`AREA_GAP_PX`] from every one of `taken`), added to `taken`; `wanted`
/// when none is within [`SEARCH_REACH_PX`].
pub(super) fn place(wanted: [i32; 2], taken: &mut Vec<[i32; 2]>, world_px: [i32; 2]) -> [i32; 2] {
    let (lo, hi) = bounds(world_px);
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
    let mut best = wanted;
    if !free(wanted, taken) {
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
                if free(at, taken) {
                    found = Some(at);
                    break 'search;
                }
            }
        }
        best = found.unwrap_or(wanted);
    }
    taken.push(best);
    best
}

/// Sets every area's `world_xy` and `map_xy` (module notes).
pub fn project(p: &mut Partition, facts: &WorldFacts, world_px: [i32; 2]) -> Projection {
    let main = facts
        .world_by_editor_id(&p.main_worldspace)
        .map(|w| w.form.clone())
        .unwrap_or_default();
    let (pairs, via_cluster) = worldspace_links(facts);
    let offs = offsets_from(facts, &main, "the main worldspace", &pairs, &via_cluster);
    let mut report = Projection::default();
    for (form, o) in &offs {
        let name = facts
            .worlds
            .get(form)
            .map_or(form.clone(), |w| w.editor_id.clone());
        report.offsets.insert(name, (o.offset, o.from.clone()));
    }
    let world_form = |editor: &str| facts.world_by_editor_id(editor).map(|w| w.form.clone());
    // Source positions on the main worldspace's plane.
    for area in &mut p.areas {
        let Some(form) = world_form(&area.worldspace) else {
            continue;
        };
        let Some(o) = offs.get(&form) else {
            area.world_xy = None;
            continue;
        };
        let at = area_local_xy(area, &p.maps, facts);
        area.world_xy = at.map(|a| [a[0] + o.offset[0], a[1] + o.offset[1]]);
    }
    // Off-main worldspace groups (e.g. DLCs with no door path to the main
    // worldspace): project each group north-up into a dedicated 2D inset box
    // along the bottom band instead of collapsing every area into one row.
    let (inset_px, insets) = off_main_insets(
        &p.areas,
        &p.maps,
        facts,
        &offs,
        &pairs,
        &via_cluster,
        world_px,
    );
    report.insets = insets;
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
    let place_one = |wanted: [i32; 2], taken: &mut Vec<[i32; 2]>| -> ([i32; 2], f32) {
        let best = place(wanted, taken, world_px);
        let moved = (((best[0] - wanted[0]).pow(2) + (best[1] - wanted[1]).pow(2)) as f32).sqrt();
        (best, moved)
    };
    report.wanted = vec![[0, 0]; p.areas.len()];
    // Pass 1: main-plane areas first so their pixels never shift when off-main
    // worldspaces are added.
    let mut deferred: Vec<usize> = Vec::new();
    for (idx, area) in p.areas.iter_mut().enumerate() {
        let Some(q) = area.world_xy else {
            deferred.push(idx);
            continue;
        };
        if q[0] < rect[0] || q[0] > rect[2] || q[1] < rect[1] || q[1] > rect[3] {
            report.clamped.push(area.name.clone());
        }
        report.wanted[idx] = to_px(q);
        let (best, moved) = place_one(report.wanted[idx], &mut taken);
        area.map_xy = best;
        area.moved_px = moved;
        if moved > 0.0 {
            report.moved.push((area.name.clone(), moved));
        }
    }
    // Pass 2: off-main inset areas, then any area with no local position at all.
    for idx in deferred {
        let area = &mut p.areas[idx];
        let wanted = match inset_px.get(&idx).copied() {
            Some(px) => px,
            None => {
                report.unplaced.push(area.name.clone());
                let at = [bottom_x, world_px[1] - EDGE_MARGIN_PX / 2 - AREA_RADIUS_PX];
                bottom_x += AREA_GAP_PX + 4;
                at
            }
        };
        report.wanted[idx] = wanted;
        let (best, moved) = place_one(wanted, &mut taken);
        area.map_xy = best;
        area.moved_px = moved;
        if moved > 0.0 {
            report.moved.push((area.name.clone(), moved));
        }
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

    #[test]
    fn off_main_worldspaces_project_into_2d_insets_without_moving_main_areas() {
        use super::super::config::Kind;
        use super::super::facts::{MarkerRow, WorldRow};
        use super::super::partition::{LeftOut, Limits};

        let mut facts = WorldFacts::default();
        facts.worlds.insert(
            "base.esm:00003c".to_owned(),
            WorldRow {
                form: "base.esm:00003c".to_owned(),
                editor_id: "MainWorld".to_owned(),
                map_cells: Some([[-10, 10], [10, -10]]),
                ..WorldRow::default()
            },
        );
        facts.worlds.insert(
            "addon1.esm:000800".to_owned(),
            WorldRow {
                form: "addon1.esm:000800".to_owned(),
                editor_id: "AddonOne".to_owned(),
                ..WorldRow::default()
            },
        );
        facts.worlds.insert(
            "addon2.esm:000900".to_owned(),
            WorldRow {
                form: "addon2.esm:000900".to_owned(),
                editor_id: "AddonTwo".to_owned(),
                ..WorldRow::default()
            },
        );

        let mk_area = |name: &str, ws: &str, mform: &str| Area {
            name: name.to_owned(),
            markers: vec![mform.to_owned()],
            editor_id: name.to_owned(),
            worldspace: ws.to_owned(),
            kind: Kind::Open,
            kind_from: "test".to_owned(),
            measure: None,
            maps: Vec::new(),
            entrances: Vec::new(),
            no_entrance: Vec::new(),
            world_xy: None,
            map_xy: [0, 0],
            moved_px: 0.0,
            start_known: false,
            override_of: None,
            satellite_of: None,
            entrance_marker: None,
        };

        facts.markers.push(MarkerRow {
            form: "base.esm:001001".to_owned(),
            world: "base.esm:00003c".to_owned(),
            at: [0.0, 0.0],
            ..MarkerRow::default()
        });
        // Addon 1: four corners forming a 2D square (north/south/east/west).
        for (id, at) in [
            ("addon1.esm:001001", [0.0, 0.0]),
            ("addon1.esm:001002", [10_000.0, 0.0]),
            ("addon1.esm:001003", [0.0, 10_000.0]),
            ("addon1.esm:001004", [10_000.0, 10_000.0]),
        ] {
            facts.markers.push(MarkerRow {
                form: id.to_owned(),
                world: "addon1.esm:000800".to_owned(),
                at,
                ..MarkerRow::default()
            });
        }
        // Addon 2: two markers in a second disconnected plugin.
        for (id, at) in [
            ("addon2.esm:002001", [-5_000.0, 0.0]),
            ("addon2.esm:002002", [5_000.0, 5_000.0]),
        ] {
            facts.markers.push(MarkerRow {
                form: id.to_owned(),
                world: "addon2.esm:000900".to_owned(),
                at,
                ..MarkerRow::default()
            });
        }

        let mk_part = |areas: Vec<Area>| Partition {
            game: "fo3".to_owned(),
            main_worldspace: "MainWorld".to_owned(),
            name: "test-world".to_owned(),
            areas,
            maps: Vec::new(),
            start: String::new(),
            left_out: LeftOut::default(),
            stub_estimate: 0,
            limits: Limits {
                first_map: 65,
                base_areas: BTreeSet::new(),
                window_side: 14_000.0,
            },
            notes: Vec::new(),
            filter: Vec::new(),
            marker_areas: BTreeMap::new(),
            discovery_radius: 16_384.0,
            windows: Vec::new(),
        };

        // First project main-only to record exact baseline pixel.
        let mut base_part = mk_part(vec![mk_area("Center", "MainWorld", "base.esm:001001")]);
        let base_rep = project(&mut base_part, &facts, [1400, 1500]);
        assert!(base_rep.insets.is_empty());
        assert!(base_rep.unplaced.is_empty());
        let base_px = base_part.areas[0].map_xy;

        // Now project with both off-main add-ons present.
        let mut full_part = mk_part(vec![
            mk_area("Center", "MainWorld", "base.esm:001001"),
            mk_area("A1_SW", "AddonOne", "addon1.esm:001001"),
            mk_area("A1_SE", "AddonOne", "addon1.esm:001002"),
            mk_area("A1_NW", "AddonOne", "addon1.esm:001003"),
            mk_area("A1_NE", "AddonOne", "addon1.esm:001004"),
            mk_area("A2_W", "AddonTwo", "addon2.esm:002001"),
            mk_area("A2_NE", "AddonTwo", "addon2.esm:002002"),
        ]);
        let full_rep = project(&mut full_part, &facts, [1400, 1500]);
        assert_eq!(full_part.areas[0].map_xy, base_px, "main area never moves");
        assert!(
            full_rep.unplaced.is_empty(),
            "all off-main areas got insets"
        );
        assert_eq!(full_rep.insets.len(), 2);

        // Addon 1 preserves north-up 2D layout (NW above SW, SE east of SW).
        let a1_sw = full_part.areas[1].map_xy;
        let a1_se = full_part.areas[2].map_xy;
        let a1_nw = full_part.areas[3].map_xy;
        let a1_ne = full_part.areas[4].map_xy;
        assert!(
            a1_nw[1] < a1_sw[1],
            "north is smaller Y: {a1_nw:?} vs {a1_sw:?}"
        );
        assert!(
            a1_ne[1] < a1_se[1],
            "north is smaller Y: {a1_ne:?} vs {a1_se:?}"
        );
        assert!(
            a1_se[0] > a1_sw[0],
            "east is larger X: {a1_se:?} vs {a1_sw:?}"
        );

        // Addon 2 inset is strictly to the right of Addon 1 inset.
        let a2_w = full_part.areas[5].map_xy;
        assert!(
            full_rep.insets[1].box_px[0] > full_rep.insets[0].box_px[2],
            "separate non-overlapping inset boxes: {:?}",
            full_rep.insets
        );
        assert!(
            a2_w[0] > a1_se[0],
            "addon 2 sits east of addon 1: {a2_w:?} vs {a1_se:?}"
        );
    }
}
