//! The whole-world partition: which exterior windows, interiors, areas and
//! entrances a world layer has (module notes of `crate::world`).
//!
//! Pure: [`partition`] reads [`WorldFacts`], the world file and the
//! limits, and returns the [`Partition`]; the same inputs give the same
//! partition.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::config::{Kind, WorldConfig, glob};
use super::facts::{CELL_UNITS, ClusterRow, ExteriorRef, WorldFacts};

/// The least distance, as a share of the window side, a window's markers
/// keep from its edges.
pub const MARKER_MARGIN_SHARE: f32 = 0.08;
/// The least distance, as a share of the window side, an exterior teleport
/// door already inside the camera-visible margin keeps from the window's edges
/// when `nudge` shifts the window (`32` hexes on a `200`-hex grid, staying
/// within camera reach of the engine's `45..154` view border).
pub const DOOR_KEEP_SHARE: f32 = 0.16;
/// How far, as a share, a marker's window centre moves from the marker
/// towards the mean of the doors and quest references around it.
pub const CENTRE_PULL: f32 = 0.5;

/// The most a window moves on each axis, as a share of its side, to take
/// a quest anchor standing past its edge (`nudge`).
pub const NUDGE_SHARE: f32 = 0.5;
/// Smallest exterior anchor window side, source units (`200 * 20`, matching
/// `Readability`'s lowest `units_per_hex = 20`).
pub const MIN_ANCHOR_WINDOW_SIDE: f32 = 4_000.0;

/// The engine's highest map number and area number (SPEC-018 §4.2, §4.3;
/// `vault_formats::fallout2::maps::MAX_MAP`, `city::MAX_AREA`).
pub const MAX_MAP: u32 = 999;
pub const MAX_AREA: u32 = 999;
/// The most entrances of one area (`vault_formats::fallout2::city::MAX_ENTRANCES`).
pub const MAX_ENTRANCES: usize = 32;

/// What the partition must fit in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Limits {
    /// The first map number the layer may use: the base `maps.txt`'s
    /// highest record plus one.
    pub first_map: u32,
    /// The area numbers the base `city.txt` uses.
    pub base_areas: BTreeSet<u32>,
    /// The side of an exterior map's window, source units.
    pub window_side: f32,
}

impl Limits {
    /// Area numbers free for the layer, 0 to [`MAX_AREA`].
    pub fn free_areas(&self) -> usize {
        (0..=MAX_AREA)
            .filter(|n| !self.base_areas.contains(n))
            .count()
    }

    /// Map numbers free for the layer.
    pub fn free_maps(&self) -> usize {
        (MAX_MAP + 1).saturating_sub(self.first_map) as usize
    }
}

/// A hand-tuned layer an override plugs in: its maps as slice tables.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OverrideLayer {
    /// The layer file (as the world file names it).
    pub file: String,
    /// Its exteriors: stem, worldspace editor id, map centre, the slice
    /// table.
    pub exteriors: Vec<(String, String, [f32; 2], toml::Table)>,
    /// Its interiors: stem, interior editor id, the slice table.
    pub interiors: Vec<(String, String, toml::Table)>,
    /// `hub = true` in the file.
    pub hub: bool,
    /// `[hub_options]` in the file, when set.
    pub hub_options: Option<toml::Table>,
    /// Top-level `render_target` in the file, when set.
    pub render_target: Option<toml::Value>,
    /// Top-level `[backdrop]` in the file, when set.
    pub backdrop: Option<toml::Table>,
    /// Top-level `[routes]` in the file, when set.
    pub routes: Option<toml::Table>,
    /// What of the file is not applied in a world layer.
    pub not_applied: Vec<String>,
    /// Its `[sim_options] team_factions`.
    pub team_factions: Vec<String>,
}

/// The hub or open measure of an exterior window.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Measure {
    /// Sample points with navmesh under them.
    pub walk_samples: u64,
    /// Of them, points with two or more walk levels.
    pub covered_samples: u64,
    pub covered_share: f64,
    /// The most walk levels at one point.
    pub max_levels: u32,
    /// Interior cells whose exterior door stands in the window.
    pub interiors_in_window: usize,
    /// Interior clusters entered from the window.
    pub clusters_in_window: usize,
    /// The rule's verdict before any override.
    pub measured: Option<Kind>,
}

/// Where an interior map is entered from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Entry {
    /// A door of a built exterior window leads to it.
    Door,
    /// Its exterior doors stand outside every window: the town map.
    Remote,
    /// No door to a worldspace: reached by script only.
    Isolated,
}

/// One map of the partition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlannedMap {
    pub stem: String,
    /// The area (index into [`Partition::areas`]); `None`: isolated.
    pub area: Option<usize>,
    /// Exterior: worldspace editor id, window centre and cell range
    /// `[x0, x1, y0, y1]`. Interior: `None`.
    pub worldspace: Option<String>,
    pub centre: Option<[f32; 2]>,
    pub cells: Option<[i32; 4]>,
    /// Exterior window side, source units, when narrower than
    /// [`Limits::window_side`] (an anchor window fitted into a gap between
    /// windows). `None`: uses [`Limits::window_side`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_side: Option<f32>,
    /// Interior: the cell's form key, extract id and editor id.
    pub interior_form: Option<String>,
    pub interior_id: Option<String>,
    pub interior_editor_id: Option<String>,
    pub entry: Option<Entry>,
    /// The cluster's root form key.
    pub cluster: Option<String>,
    /// A display label: the area's name, or the cell's display name.
    pub label: String,
    /// Slice keys an override layer gives the map (laid over the
    /// generated ones).
    #[serde(skip)]
    pub table: Option<toml::Table>,
    /// Built on one elevation (an earlier build of it failed).
    #[serde(default)]
    pub flat: bool,
    /// An interior's navmesh centre (its own coordinates): where its
    /// entrance is sought when it is built flat.
    #[serde(default)]
    pub interior_centre: Option<[f32; 2]>,
}

impl PlannedMap {
    pub fn is_exterior(&self) -> bool {
        self.worldspace.is_some()
    }
}

/// One area of the partition (one `[Area NN]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Area {
    pub name: String,
    /// Its markers (form keys), the first the one it is named after.
    pub markers: Vec<String>,
    pub editor_id: String,
    /// Worldspace editor id.
    pub worldspace: String,
    pub kind: Kind,
    /// Why the kind is what it is.
    pub kind_from: String,
    pub measure: Option<Measure>,
    /// Map stems in order: exteriors, then interiors.
    pub maps: Vec<String>,
    /// Entrance map stems (1 to 32), in slot order.
    pub entrances: Vec<String>,
    /// Interiors given no entrance, and why.
    pub no_entrance: Vec<(String, String)>,
    /// Source position on the main worldspace's plane; `None`: unplaced.
    pub world_xy: Option<[f32; 2]>,
    /// World map pixel; set by `project`.
    pub map_xy: [i32; 2],
    /// How far the pixel was moved off its projected place.
    pub moved_px: f32,
    pub start_known: bool,
    /// The override that settled it, if any.
    pub override_of: Option<String>,
    /// A marker's own area on another area's exterior map (its marker
    /// stands in that area's window): the primary area's index. Its one
    /// entrance is that map, at the marker (`entrance_marker`); the
    /// window's interiors stay the primary's.
    #[serde(default)]
    pub satellite_of: Option<usize>,
    /// The marker whose place on the entrance map is this area's entrance
    /// (a satellite's own marker); `None`: the map's own entrance.
    #[serde(default)]
    pub entrance_marker: Option<String>,
}

/// Something left out of the world, and why.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct LeftOut {
    /// Exterior references (in kept worldspaces) outside every window.
    pub exterior_references: u64,
    pub exterior_quest: u64,
    pub exterior_named_people: u64,
    pub exterior_doors: u64,
    /// The same by worldspace editor id: (references, quest, named, doors).
    pub by_world: BTreeMap<String, [u64; 4]>,
    /// Quest anchors outside every window (`ExteriorRef::quests`): form key,
    /// worldspace editor id, the quests naming it.
    #[serde(default)]
    pub quest_anchors: Vec<(String, String, Vec<String>)>,
    /// Worldspaces skipped (editor id, references).
    pub worlds_skipped: Vec<(String, u64)>,
    /// Interior cells not built: (editor id or form, reason).
    pub interiors: Vec<(String, String)>,
    /// Markers standing in another marker's window (form, the window's
    /// area): each has its own area, entered on that window's map.
    pub markers_sharing: Vec<(String, String)>,
    /// Markers of skipped worldspaces.
    pub markers_skipped: u64,
    /// Areas dropped (name, reason).
    pub areas: Vec<(String, String)>,
}

/// The partition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Partition {
    pub game: String,
    /// The main worldspace's editor id.
    pub main_worldspace: String,
    pub name: String,
    pub areas: Vec<Area>,
    /// Every map in layer order: the start map first.
    pub maps: Vec<PlannedMap>,
    /// The start map's stem.
    pub start: String,
    pub left_out: LeftOut,
    /// Doors of built windows and interiors leading to a cell no map is
    /// built from: each becomes a stub map.
    pub stub_estimate: usize,
    pub limits: Limits,
    pub notes: Vec<String>,
    /// The area filter given (`--areas`), empty for the whole world.
    pub filter: Vec<String>,
    /// Map markers to the area that holds them (index), every marker of
    /// every kept area.
    pub marker_areas: BTreeMap<String, usize>,
    /// The world file's `discovery_radius` (source units).
    #[serde(default)]
    pub discovery_radius: f32,
    /// Every exterior window, in planning order: what a load of more
    /// masters starts from ([`Request::base_windows`]). Not written.
    #[serde(skip)]
    pub windows: Vec<BaseWindow>,
}

/// Which pass made an exterior window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WindowPass {
    /// An override's fixed window or a marker's window.
    #[default]
    Marker,
    /// A window of a worldspace with no marker.
    NoMarker,
    /// A quest window or a quest-anchor window.
    Quest,
}

/// An exterior window of the base master's own plan, kept as it is when
/// more masters load (module notes of `crate::world::masters`, "Base
/// windows").
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BaseWindow {
    /// The worldspace's form key.
    pub world: String,
    pub centre: [f32; 2],
    pub side: f32,
    /// Its markers' form keys, the one its area is named after first.
    pub markers: Vec<String>,
    pub from_override: Option<usize>,
    pub stem: Option<String>,
    pub table: Option<toml::Table>,
    /// The window (index in the list) whose area a quest window joins.
    pub attach: Option<usize>,
    pub pass: WindowPass,
}

/// A partition error: a limit the world does not fit, or a bad input.
#[derive(Debug, Clone, PartialEq)]
pub enum PartitionError {
    /// A cap of the engine's tables.
    Cap {
        limit: &'static str,
        constant: &'static str,
        needed: usize,
        available: usize,
        detail: String,
    },
    Input(String),
}

impl std::fmt::Display for PartitionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cap {
                limit,
                constant,
                needed,
                available,
                detail,
            } => write!(
                f,
                "the world does not fit {limit} ({constant}): {needed} needed, {available} \
                 available; {detail}"
            ),
            Self::Input(m) => write!(f, "{m}"),
        }
    }
}

/// An exterior window during planning.
#[derive(Debug, Clone)]
struct Window {
    world: String,
    centre: [f32; 2],
    side: f32,
    /// Marker indices into the facts' list.
    seeds: Vec<usize>,
    /// The override index, for a fixed window.
    from_override: Option<usize>,
    /// The override's stem and table.
    stem: Option<String>,
    table: Option<toml::Table>,
    /// A quest window: the marker window whose area it joins.
    attach: Option<usize>,
    /// The pass that made it.
    pass: WindowPass,
    /// A window of the base master's plan ([`Request::base_windows`]): it
    /// never moves, and its first `base_seeds` seeds keep their order.
    base: bool,
    base_seeds: usize,
}

fn windows_meet(ac: [f32; 2], as_: f32, bc: [f32; 2], bs: f32) -> bool {
    let half = (as_ + bs) * 0.5;
    (ac[0] - bc[0]).abs() < half && (ac[1] - bc[1]).abs() < half
}

/// Checks whether moving window `k` from its current centre to `moved` (with
/// optional simultaneous move of window `partner`) keeps every marker, door,
/// quest reference, named person and quest anchor it held, and keeps any
/// exterior teleport door already inside [`DOOR_KEEP_SHARE`] within that
/// camera-visible margin.
#[allow(clippy::too_many_arguments)]
fn keeps_window_contents(
    windows: &[Window],
    k: usize,
    moved: [f32; 2],
    partner: Option<(usize, [f32; 2])>,
    world: &str,
    anchors: &[[f32; 2]],
    content: &[[f32; 2]],
    markers_of_world: &[[f32; 2]],
    doors_of_world: &[[f32; 2]],
    facts: &WorldFacts,
) -> bool {
    let c = windows[k].centre;
    let w_side = windows[k].side;
    let margin_reach = w_side * (0.5 - MARKER_MARGIN_SHARE);
    let within = |centre: [f32; 2], p: [f32; 2]| {
        (p[0] - centre[0]).abs() <= margin_reach && (p[1] - centre[1]).abs() <= margin_reach
    };
    let markers_kept = windows[k].seeds.iter().all(|&i| {
        let m = facts.markers[i].at;
        (!contains(c, w_side, m) || contains(moved, w_side, m))
            && (!within(c, m) || within(moved, m))
    }) && markers_of_world
        .iter()
        .all(|m| !contains(c, w_side, *m) || contains(moved, w_side, *m));
    if !markers_kept {
        return false;
    }
    let within_door = |centre: [f32; 2], s: f32, p: [f32; 2]| {
        let r = s * (0.5 - DOOR_KEEP_SHARE);
        (p[0] - centre[0]).abs() <= r && (p[1] - centre[1]).abs() <= r
    };
    let held_door_elsewhere = |p: [f32; 2]| {
        windows.iter().enumerate().any(|(j, w)| {
            if j == k || w.world != world {
                return false;
            }
            let jc = match partner {
                Some((pj, pc)) if pj == j => pc,
                _ => w.centre,
            };
            within_door(jc, w.side, p)
        })
    };
    if doors_of_world.iter().any(|d| {
        within_door(c, w_side, *d) && !within_door(moved, w_side, *d) && !held_door_elsewhere(*d)
    }) {
        return false;
    }
    let held_elsewhere = |p: [f32; 2]| {
        windows.iter().enumerate().any(|(j, w)| {
            if j == k || w.world != world {
                return false;
            }
            let jc = match partner {
                Some((pj, pc)) if pj == j => pc,
                _ => w.centre,
            };
            contains(jc, w.side, p)
        })
    };
    !anchors
        .iter()
        .chain(content.iter())
        .any(|p| contains(c, w_side, *p) && !contains(moved, w_side, *p) && !held_elsewhere(*p))
}

/// A marker's display name, else its editor id, else its form.
fn marker_name(facts: &WorldFacts, i: usize) -> String {
    let m = &facts.markers[i];
    m.name
        .clone()
        .or_else(|| m.editor_id.clone())
        .unwrap_or_else(|| m.form.clone())
}

/// The name of the first interior (by form) behind a door in a window: what
/// an area is called whose only marker the player never sees (contracts
/// 14.107).
fn door_name(facts: &WorldFacts, w: &Window) -> Option<String> {
    facts
        .clusters
        .iter()
        .flat_map(|c| &c.exits)
        .filter(|e| e.world == w.world && contains(w.centre, w.side, e.at))
        .filter_map(|e| Some((&e.cell, facts.interiors.get(&e.cell)?.name.clone()?)))
        .min()
        .map(|(_, name)| name)
}

/// Moves a window of `world` beside `at` so that it holds `at` (contracts
/// 14.2, "Anchor windows"): tries the marker margin first, then tighter edge
/// clearances (`2%`, `0.5%` of the side); first moving one non-override window
/// without meeting any other, then shifting a single movable neighbour out of
/// its way when both windows keep every marker, door, quest reference, named
/// person and quest anchor they held and stay within [`NUDGE_SHARE`] of their
/// side. The moved window's index.
#[allow(clippy::too_many_arguments)]
fn nudge(
    windows: &mut [Window],
    world: &str,
    at: [f32; 2],
    anchors: &[[f32; 2]],
    content: &[[f32; 2]],
    facts: &WorldFacts,
    side: f32,
    margin: f32,
) -> Option<usize> {
    let movable =
        |w: &Window| w.world == world && w.from_override.is_none() && w.stem.is_none() && !w.base;
    let mut order: Vec<usize> = (0..windows.len())
        .filter(|&k| movable(&windows[k]))
        .collect();
    let distance = |c: [f32; 2]| (c[0] - at[0]).hypot(c[1] - at[1]);
    order.sort_by(|&a, &b| {
        distance(windows[a].centre)
            .total_cmp(&distance(windows[b].centre))
            .then(a.cmp(&b))
    });
    let markers_of_world: Vec<[f32; 2]> = facts
        .markers
        .iter()
        .filter(|m| m.world == world)
        .map(|m| m.at)
        .collect();
    let doors_of_world: Vec<[f32; 2]> = facts
        .exterior_refs
        .iter()
        .filter(|r| r.world == world && r.door)
        .map(|r| r.at)
        .collect();
    let base_share = if side > 0.0 {
        margin / side
    } else {
        MARKER_MARGIN_SHARE
    };
    let shares = [base_share, 0.02, 0.005];
    let shift_to_hold = |c: [f32; 2], w_side: f32, share: f32| -> Option<[f32; 2]> {
        let reach = w_side * (0.5 - share);
        let shift = |p: f32, c: f32| -> f32 {
            let d = p - c;
            if d > reach {
                d - reach
            } else if d < -reach {
                d + reach
            } else {
                0.0
            }
        };
        let moved = [c[0] + shift(at[0], c[0]), c[1] + shift(at[1], c[1])];
        if (moved[0] - c[0]).abs() > w_side * NUDGE_SHARE
            || (moved[1] - c[1]).abs() > w_side * NUDGE_SHARE
            || !contains(moved, w_side, at)
        {
            return None;
        }
        Some(moved)
    };
    // Pass 1: single-window moves (strict margin before looser margins).
    for share in shares {
        for &k in &order {
            let w_side = windows[k].side;
            let Some(moved) = shift_to_hold(windows[k].centre, w_side, share) else {
                continue;
            };
            let meets = windows.iter().enumerate().any(|(j, w)| {
                j != k && w.world == world && windows_meet(w.centre, w.side, moved, w_side)
            });
            if meets {
                continue;
            }
            if !keeps_window_contents(
                windows,
                k,
                moved,
                None,
                world,
                anchors,
                content,
                &markers_of_world,
                &doors_of_world,
                facts,
            ) {
                continue;
            }
            windows[k].centre = moved;
            return Some(k);
        }
    }
    // Pass 2: 1-hop coupled move when `k` meets exactly one movable neighbour.
    for share in shares {
        for &k in &order {
            let k_side = windows[k].side;
            let c_k = windows[k].centre;
            let Some(moved_k) = shift_to_hold(c_k, k_side, share) else {
                continue;
            };
            let blockers: Vec<usize> = windows
                .iter()
                .enumerate()
                .filter(|&(j, w)| {
                    j != k && w.world == world && windows_meet(w.centre, w.side, moved_k, k_side)
                })
                .map(|(j, _)| j)
                .collect();
            if blockers.len() != 1 {
                continue;
            }
            let j = blockers[0];
            if !movable(&windows[j]) {
                continue;
            }
            let j_side = windows[j].side;
            let c_j = windows[j].centre;
            let sep = (k_side + j_side) * 0.5 + 1.0;
            let dir = |a: f32, b: f32, fallback: f32| {
                let d = a - b;
                if d.abs() > 1e-3 {
                    d.signum()
                } else if fallback >= 0.0 {
                    1.0
                } else {
                    -1.0
                }
            };
            let sx = dir(c_j[0], moved_k[0], c_j[0] - c_k[0]);
            let sy = dir(c_j[1], moved_k[1], c_j[1] - c_k[1]);
            let mut candidates = [
                [moved_k[0] + sx * sep, c_j[1]],
                [c_j[0], moved_k[1] + sy * sep],
            ];
            candidates.sort_by(|a, b| {
                let da = (a[0] - c_j[0]).hypot(a[1] - c_j[1]);
                let db = (b[0] - c_j[0]).hypot(b[1] - c_j[1]);
                da.total_cmp(&db)
            });
            for moved_j in candidates {
                if (moved_j[0] - c_j[0]).abs() > j_side * NUDGE_SHARE
                    || (moved_j[1] - c_j[1]).abs() > j_side * NUDGE_SHARE
                {
                    continue;
                }
                if windows_meet(moved_k, k_side, moved_j, j_side) {
                    continue;
                }
                let j_meets = windows.iter().enumerate().any(|(m, w)| {
                    m != k
                        && m != j
                        && w.world == world
                        && windows_meet(w.centre, w.side, moved_j, j_side)
                });
                if j_meets {
                    continue;
                }
                if !keeps_window_contents(
                    windows,
                    k,
                    moved_k,
                    Some((j, moved_j)),
                    world,
                    anchors,
                    content,
                    &markers_of_world,
                    &doors_of_world,
                    facts,
                ) || !keeps_window_contents(
                    windows,
                    j,
                    moved_j,
                    Some((k, moved_k)),
                    world,
                    anchors,
                    content,
                    &markers_of_world,
                    &doors_of_world,
                    facts,
                ) {
                    continue;
                }
                windows[k].centre = moved_k;
                windows[j].centre = moved_j;
                return Some(k);
            }
        }
    }
    None
}

/// Fits the largest square anchor window narrower than `side` (down to
/// [`MIN_ANCHOR_WINDOW_SIDE`], quantized to multiples of `200` units so
/// `units_per_hex = s / 200` is exact) that holds `at` and meets no window of
/// `world`.
fn fit_smaller_anchor_window(
    windows: &[Window],
    world: &str,
    at: [f32; 2],
    anchors: &[[f32; 2]],
    side: f32,
) -> Option<([f32; 2], f32)> {
    let quantize = side >= MIN_ANCHOR_WINDOW_SIDE;
    let min_side = if quantize {
        MIN_ANCHOR_WINDOW_SIDE
    } else {
        (side * 0.25).max(1.0)
    };
    let max_side = if quantize {
        ((side / 200.0).floor() - 1.0) * 200.0
    } else {
        side * 0.95
    };
    if max_side < min_side {
        return None;
    }
    let world_windows: Vec<&Window> = windows.iter().filter(|w| w.world == world).collect();
    let mut raw_sides: Vec<f32> = [0.85, 0.75, 0.65, 0.55, 0.50, 0.45, 0.40, 0.35, 0.30]
        .iter()
        .map(|f| side * f)
        .collect();
    raw_sides.push(min_side);
    // Exact horizontal and vertical gap widths between windows straddling `at`.
    let mut left_edge = f32::NEG_INFINITY;
    let mut right_edge = f32::INFINITY;
    let mut bot_edge = f32::NEG_INFINITY;
    let mut top_edge = f32::INFINITY;
    for w in &world_windows {
        let wh = w.side * 0.5;
        if (w.centre[1] - at[1]).abs() < wh + side {
            let r = w.centre[0] + wh;
            let l = w.centre[0] - wh;
            if r <= at[0] {
                left_edge = left_edge.max(r);
            }
            if l >= at[0] {
                right_edge = right_edge.min(l);
            }
        }
        if (w.centre[0] - at[0]).abs() < wh + side {
            let t = w.centre[1] + wh;
            let b = w.centre[1] - wh;
            if t <= at[1] {
                bot_edge = bot_edge.max(t);
            }
            if b >= at[1] {
                top_edge = top_edge.min(b);
            }
        }
    }
    if left_edge.is_finite() && right_edge.is_finite() && right_edge > left_edge + 2.0 {
        raw_sides.push(right_edge - left_edge - 2.0);
    }
    if bot_edge.is_finite() && top_edge.is_finite() && top_edge > bot_edge + 2.0 {
        raw_sides.push(top_edge - bot_edge - 2.0);
    }
    let mut cand_sides: Vec<f32> = raw_sides
        .into_iter()
        .map(|s| {
            if quantize {
                (s / 200.0).floor() * 200.0
            } else {
                s
            }
        })
        .filter(|&s| s >= min_side && s <= max_side)
        .collect();
    cand_sides.sort_by(|a, b| b.total_cmp(a));
    cand_sides.dedup_by(|a, b| (*a - *b).abs() < 1.0);

    for s in cand_sides {
        let near_anchors: Vec<[f32; 2]> = anchors
            .iter()
            .copied()
            .filter(|q| contains(at, s, *q))
            .collect();
        let wanted = if near_anchors.is_empty() {
            at
        } else {
            let k = near_anchors.len() as f32;
            [
                near_anchors.iter().map(|q| q[0]).sum::<f32>() / k,
                near_anchors.iter().map(|q| q[1]).sum::<f32>() / k,
            ]
        };
        let near_windows: Vec<&Window> = world_windows
            .iter()
            .copied()
            .filter(|w| {
                let reach_w = w.side * 0.5 + s + 10.0;
                (w.centre[0] - at[0]).abs() < reach_w && (w.centre[1] - at[1]).abs() < reach_w
            })
            .collect();
        for share in [MARKER_MARGIN_SHARE, 0.02, 0.005, 0.0] {
            let r = s * (0.5 - share);
            let mut xs = vec![at[0], wanted[0]];
            let mut ys = vec![at[1], wanted[1]];
            for w in &near_windows {
                let half = (w.side + s) * 0.5;
                for pad in [1.0f32, 0.5f32] {
                    xs.push(w.centre[0] - half - pad);
                    xs.push(w.centre[0] + half + pad);
                    ys.push(w.centre[1] - half - pad);
                    ys.push(w.centre[1] + half + pad);
                }
            }
            for step in -4..=4 {
                let d = r * step as f32 / 4.0;
                xs.push(at[0] + d);
                ys.push(at[1] + d);
            }
            xs.retain(|&x| (at[0] - x).abs() <= r);
            ys.retain(|&y| (at[1] - y).abs() <= r);
            let mut pick: Option<(usize, f32, [f32; 2])> = None;
            for &x in &xs {
                for &y in &ys {
                    let c = [x, y];
                    if !contains(c, s, at) {
                        continue;
                    }
                    if world_windows
                        .iter()
                        .any(|w| windows_meet(w.centre, w.side, c, s))
                    {
                        continue;
                    }
                    let holds = anchors.iter().filter(|q| contains(c, s, **q)).count();
                    let d = (c[0] - wanted[0]).hypot(c[1] - wanted[1]);
                    let better = match pick {
                        None => true,
                        Some((bh, bd, _)) => holds > bh || (holds == bh && d < bd),
                    };
                    if better {
                        pick = Some((holds, d, c));
                    }
                }
            }
            if let Some((_, _, c)) = pick {
                return Some((c, s));
            }
        }
    }
    None
}

fn contains(centre: [f32; 2], side: f32, at: [f32; 2]) -> bool {
    let h = side * 0.5;
    at[0] >= centre[0] - h
        && at[0] < centre[0] + h
        && at[1] > centre[1] - h
        && at[1] <= centre[1] + h
}

/// The cells `[x0, x1, y0, y1]` a window touches, with one cell of margin
/// (the map stage reads the window's cells and their neighbours).
pub fn window_cells(centre: [f32; 2], side: f32) -> [i32; 4] {
    let h = side * 0.5;
    [
        ((centre[0] - h) / CELL_UNITS).floor() as i32 - 1,
        ((centre[0] + h) / CELL_UNITS).floor() as i32 + 1,
        ((centre[1] - h) / CELL_UNITS).floor() as i32 - 1,
        ((centre[1] + h) / CELL_UNITS).floor() as i32 + 1,
    ]
}

/// The hub or open measure (module notes of `crate::world`, "Kind") over
/// the navmesh of the window.
pub fn measure(
    facts: &WorldFacts,
    world: &str,
    centre: [f32; 2],
    side: f32,
    config: &super::config::Classify,
) -> (u64, u64, u32) {
    let step = config.sample_spacing.max(8.0);
    let n = (side / step).ceil() as usize;
    let x0 = centre[0] - side * 0.5;
    let y0 = centre[1] - side * 0.5;
    let mut heights: Vec<Vec<f32>> = vec![Vec::new(); n * n];
    for t in facts.triangles_near(world, centre, side) {
        let xs = [t[0][0], t[1][0], t[2][0]];
        let ys = [t[0][1], t[1][1], t[2][1]];
        let (minx, maxx) = (
            xs.iter().copied().fold(f32::MAX, f32::min),
            xs.iter().copied().fold(f32::MIN, f32::max),
        );
        let (miny, maxy) = (
            ys.iter().copied().fold(f32::MAX, f32::min),
            ys.iter().copied().fold(f32::MIN, f32::max),
        );
        let i0 = (((minx - x0) / step).ceil().max(0.0)) as usize;
        let i1 = (((maxx - x0) / step).floor()) as i64;
        let j0 = (((miny - y0) / step).ceil().max(0.0)) as usize;
        let j1 = (((maxy - y0) / step).floor()) as i64;
        if i1 < 0 || j1 < 0 {
            continue;
        }
        let (i1, j1) = ((i1 as usize).min(n - 1), (j1 as usize).min(n - 1));
        let (ax, ay, az) = (t[0][0], t[0][1], t[0][2]);
        let (bx, by, bz) = (t[1][0], t[1][1], t[1][2]);
        let (cx, cy, cz) = (t[2][0], t[2][1], t[2][2]);
        let d = (by - cy) * (ax - cx) + (cx - bx) * (ay - cy);
        if d.abs() < 1e-6 {
            continue;
        }
        for i in i0..=i1 {
            for j in j0..=j1 {
                let px = x0 + i as f32 * step;
                let py = y0 + j as f32 * step;
                let l1 = ((by - cy) * (px - cx) + (cx - bx) * (py - cy)) / d;
                let l2 = ((cy - ay) * (px - cx) + (ax - cx) * (py - cy)) / d;
                let l3 = 1.0 - l1 - l2;
                if l1 < -1e-4 || l2 < -1e-4 || l3 < -1e-4 {
                    continue;
                }
                heights[j * n + i].push(l1 * az + l2 * bz + l3 * cz);
            }
        }
    }
    let mut walk = 0u64;
    let mut covered = 0u64;
    let mut most = 0u32;
    for h in &mut heights {
        if h.is_empty() {
            continue;
        }
        walk += 1;
        h.sort_by(f32::total_cmp);
        let mut levels = 1u32;
        let mut last = h[0];
        for z in h.iter().skip(1) {
            if *z - last > config.level_gap {
                levels += 1;
            }
            last = *z;
        }
        most = most.max(levels);
        if levels >= 2 {
            covered += 1;
        }
    }
    (walk, covered, most)
}

/// A stem from a name: lowercase letters and digits, at most eight, the
/// worldspace's name (less a trailing `world`) dropped from its head,
/// unique in `taken` (two digits appended).
fn stem_for(name: &str, worldspace: &str, taken: &mut BTreeSet<String>) -> String {
    let stem = crate::layer::auto_stem(name, worldspace, taken);
    // Never the shape of a stub stem (`head_NNN`): auto stems have no `_`.
    let stem: String = stem.chars().filter(char::is_ascii_alphanumeric).collect();
    let stem = if stem.is_empty() {
        "map".to_owned()
    } else {
        stem
    };
    let stem = if taken.contains(&stem) {
        crate::layer::auto_stem(&format!("{stem}x"), "", taken)
    } else {
        stem
    };
    taken.insert(stem.clone());
    stem
}

/// The area filter `pattern` against an area.
pub fn area_matches(pattern: &str, area: &Area, facts: &WorldFacts) -> bool {
    if glob(pattern, &area.name)
        || glob(pattern, &area.worldspace)
        || glob(pattern, &area.editor_id)
    {
        return true;
    }
    area.markers.iter().any(|m| {
        glob(pattern, m)
            || facts
                .markers
                .iter()
                .find(|r| &r.form == m)
                .is_some_and(|r| {
                    r.editor_id.as_deref().is_some_and(|e| glob(pattern, e))
                        || r.name.as_deref().is_some_and(|n| glob(pattern, n))
                })
    })
}

/// Every input of [`partition`].
pub struct Request<'a> {
    pub facts: &'a WorldFacts,
    pub config: &'a WorldConfig,
    pub limits: &'a Limits,
    /// The resolved layer of each `[[override]]` with a `layer` key, by
    /// override index.
    pub override_layers: &'a BTreeMap<usize, OverrideLayer>,
    /// `--areas` filters; empty builds the whole world.
    pub filter: &'a [String],
    /// When more masters than the base load: the base master's own plan's
    /// windows ([`Partition::windows`]). They stand as they are, first;
    /// the other masters' markers and quest content take windows only
    /// where none of them stands (module notes of
    /// `crate::world::masters`, "Base windows").
    pub base_windows: Option<&'a [BaseWindow]>,
}

/// The partition (module notes of `crate::world`).
///
/// # Errors
///
/// [`PartitionError::Cap`] when the maps or areas do not fit the engine's
/// tables, [`PartitionError::Input`] for a world file naming nothing.
#[allow(clippy::too_many_lines)]
pub fn partition(request: &Request<'_>) -> Result<Partition, PartitionError> {
    let facts = request.facts;
    let config = request.config;
    let side = request.limits.window_side;
    let margin = side * MARKER_MARGIN_SHARE;
    let mut left = LeftOut::default();
    let mut notes: Vec<String> = Vec::new();

    let main = facts
        .world_by_editor_id(&config.main_worldspace)
        .ok_or_else(|| {
            PartitionError::Input(format!(
                "main_worldspace {} is not a worldspace of the plugin",
                config.main_worldspace
            ))
        })?
        .form
        .clone();
    // Worldspaces kept: not skipped, with references.
    let mut kept: BTreeSet<String> = BTreeSet::new();
    for (form, w) in &facts.worlds {
        let refs = facts
            .exterior_refs
            .iter()
            .filter(|r| &r.world == form)
            .count() as u64;
        if config.skips_world(&w.editor_id) {
            left.worlds_skipped.push((w.editor_id.clone(), refs));
        } else if refs > 0 {
            kept.insert(form.clone());
        }
    }
    let editor_of = |form: &str| -> String {
        facts
            .worlds
            .get(form)
            .map_or_else(|| form.to_owned(), |w| w.editor_id.clone())
    };

    // Quest content by worldspace: doors, quest references, named people.
    let mut content: BTreeMap<&str, Vec<&ExteriorRef>> = BTreeMap::new();
    for r in &facts.exterior_refs {
        if kept.contains(&r.world) && (r.door || r.quest || r.named_person) {
            content.entry(r.world.as_str()).or_default().push(r);
        }
    }

    // Overrides: which markers each claims, and their fixed windows.
    let mut windows: Vec<Window> = Vec::new();
    let mut claimed: BTreeMap<usize, usize> = BTreeMap::new(); // marker -> override
    for (o, over) in config.overrides.iter().enumerate() {
        let hits: Vec<usize> = facts
            .markers
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                glob(&over.area, &m.form)
                    || m.editor_id.as_deref().is_some_and(|e| glob(&over.area, e))
                    || m.name.as_deref().is_some_and(|n| glob(&over.area, n))
            })
            .map(|(i, _)| i)
            .collect();
        for &i in &hits {
            claimed.entry(i).or_insert(o);
        }
        if let Some(layer) = request.override_layers.get(&o) {
            for (stem, world, centre, table) in &layer.exteriors {
                let Some(w) = facts.world_by_editor_id(world) else {
                    return Err(PartitionError::Input(format!(
                        "override {}: layer {} names worldspace {world}, which the plugin lacks",
                        over.area, layer.file
                    )));
                };
                windows.push(Window {
                    world: w.form.clone(),
                    centre: *centre,
                    side,
                    seeds: hits
                        .iter()
                        .copied()
                        .filter(|&i| facts.markers[i].world == w.form)
                        .collect(),
                    from_override: Some(o),
                    stem: Some(stem.clone()),
                    table: Some(table.clone()),
                    attach: None,
                    pass: WindowPass::Marker,
                    base: false,
                    base_seeds: 0,
                });
            }
        }
    }
    // More masters than the base: the base master's own windows stand as
    // they are, first and in their order, its override windows among them
    // (module notes of `crate::world::masters`, "Base windows").
    if let Some(base) = request.base_windows {
        let mut index: BTreeMap<&str, usize> = BTreeMap::new();
        for (i, m) in facts.markers.iter().enumerate() {
            index.entry(m.form.as_str()).or_insert(i);
        }
        windows = base
            .iter()
            .map(|b| {
                let seeds: Vec<usize> = b
                    .markers
                    .iter()
                    .filter_map(|f| index.get(f.as_str()).copied())
                    .collect();
                Window {
                    world: b.world.clone(),
                    centre: b.centre,
                    side: b.side,
                    base_seeds: seeds.len(),
                    seeds,
                    from_override: b.from_override,
                    stem: b.stem.clone(),
                    table: b.table.clone(),
                    attach: b.attach,
                    pass: b.pass,
                    base: true,
                }
            })
            .collect();
    }
    // A marker an override window holds is that window's.
    let in_fixed: BTreeSet<usize> = windows
        .iter()
        .flat_map(|w| w.seeds.iter().copied())
        .collect();

    // One window per remaining marker of a kept worldspace, placed in
    // order of importance (the interior clusters hanging off the marker,
    // then the quest content around it, then form): a window that would
    // overlap one placed before moves to the nearest place abutting the
    // placed windows that keeps its marker inside by the margin; when there
    // is none, the marker joins the placed window holding it (else the
    // nearest) as an alias.
    let reach = side * 0.5 - margin;
    let anchored: BTreeMap<&str, usize> = {
        let mut m: BTreeMap<&str, usize> = BTreeMap::new();
        for c in &facts.clusters {
            if let Some(a) = c.anchor_marker.as_deref() {
                *m.entry(a).or_default() += 1;
            }
        }
        m
    };
    let mut order: Vec<(usize, [f32; 2], usize)> = Vec::new();
    for (i, m) in facts.markers.iter().enumerate() {
        if !kept.contains(&m.world) {
            left.markers_skipped += 1;
            continue;
        }
        if in_fixed.contains(&i) {
            continue;
        }
        let near: Vec<&&ExteriorRef> = content
            .get(m.world.as_str())
            .map(|list| list.iter().filter(|r| contains(m.at, side, r.at)).collect())
            .unwrap_or_default();
        let mut centre = m.at;
        if !near.is_empty() {
            let n = near.len() as f32;
            let mean = [
                near.iter().map(|r| r.at[0]).sum::<f32>() / n,
                near.iter().map(|r| r.at[1]).sum::<f32>() / n,
            ];
            centre = [
                m.at[0] + (mean[0] - m.at[0]) * CENTRE_PULL,
                m.at[1] + (mean[1] - m.at[1]) * CENTRE_PULL,
            ];
        }
        let keep_marker = |c: [f32; 2]| {
            [
                c[0].clamp(m.at[0] - reach, m.at[0] + reach),
                c[1].clamp(m.at[1] - reach, m.at[1] + reach),
            ]
        };
        centre = keep_marker(centre);
        // The points its override says it holds, by the least move.
        if let Some(over) = claimed.get(&i).map(|&o| &config.overrides[o])
            && !over.hold.is_empty()
        {
            for p in &over.hold {
                centre = [
                    centre[0].clamp(p[0] - reach, p[0] + reach),
                    centre[1].clamp(p[1] - reach, p[1] + reach),
                ];
            }
            centre = keep_marker(centre);
            let out: Vec<String> = over
                .hold
                .iter()
                .filter(|p| !contains(centre, side, **p))
                .map(|p| format!("({}, {})", p[0], p[1]))
                .collect();
            if !out.is_empty() {
                return Err(PartitionError::Input(format!(
                    "override {}: one window cannot hold its marker and {}",
                    over.area,
                    out.join(", ")
                )));
            }
        }
        let weight = anchored.get(m.form.as_str()).copied().unwrap_or(0) * 1000 + near.len();
        order.push((i, centre, weight));
    }
    // Markers the player never sees come last (contracts 14.107): one gets a
    // window only where a door stands that no other window has, and joins
    // none. One an override names is as good as shown.
    let never_shown = |i: usize| facts.markers[i].never_shown && !claimed.contains_key(&i);
    order.sort_by(|a, b| {
        (never_shown(a.0).cmp(&never_shown(b.0)))
            .then(b.2.cmp(&a.2))
            .then(a.0.cmp(&b.0))
    });
    let mut unseen: Vec<String> = Vec::new();
    let overlaps = |windows: &[Window], world: &str, c: [f32; 2]| -> bool {
        windows.iter().any(|w| {
            w.world == world
                && (w.centre[0] - c[0]).abs() < side
                && (w.centre[1] - c[1]).abs() < side
        })
    };
    // A marker that may join a window as an alias: a marker or override
    // window, never a base window no marker of the base master stands in.
    let joinable = |w: &Window| w.pass == WindowPass::Marker && (!w.base || !w.seeds.is_empty());
    let mut joined_base = 0usize;
    for (i, wanted, _) in order {
        let m = &facts.markers[i];
        let holds = |w: &Window, at: [f32; 2]| w.world == m.world && contains(w.centre, w.side, at);
        if never_shown(i) && windows.iter().any(|w| holds(w, m.at)) {
            unseen.push(marker_name(facts, i));
            continue;
        }
        // Standing in a base window: it joins it, which stays as it is.
        if let Some(k) = windows.iter().position(|w| {
            w.base && joinable(w) && w.world == m.world && contains(w.centre, w.side, m.at)
        }) {
            windows[k].seeds.push(i);
            joined_base += 1;
            continue;
        }
        let keeps =
            |c: [f32; 2]| (m.at[0] - c[0]).abs() <= reach && (m.at[1] - c[1]).abs() <= reach;
        let mut place = (!overlaps(&windows, &m.world, wanted)).then_some(wanted);
        if place.is_none() {
            // Candidate centres: abutting each placed window of the
            // worldspace on each side, on one axis or both.
            let near: Vec<[f32; 2]> = windows
                .iter()
                .filter(|w| w.world == m.world)
                .filter(|w| {
                    (w.centre[0] - wanted[0]).abs() < 2.0 * side
                        && (w.centre[1] - wanted[1]).abs() < 2.0 * side
                })
                .map(|w| w.centre)
                .collect();
            let mut xs = vec![wanted[0]];
            let mut ys = vec![wanted[1]];
            for c in &near {
                xs.push(c[0] - side - 1.0);
                xs.push(c[0] + side + 1.0);
                ys.push(c[1] - side - 1.0);
                ys.push(c[1] + side + 1.0);
            }
            let mut best: Option<(f32, [f32; 2])> = None;
            for &x in &xs {
                for &y in &ys {
                    let c = [x, y];
                    if !keeps(c) || overlaps(&windows, &m.world, c) {
                        continue;
                    }
                    let d = (c[0] - wanted[0]).hypot(c[1] - wanted[1]);
                    if best.is_none_or(|(b, _)| d < b) {
                        best = Some((d, c));
                    }
                }
            }
            place = best.map(|(_, c)| c);
        }
        if never_shown(i) {
            let door = place.is_some_and(|centre| {
                content.get(m.world.as_str()).is_some_and(|list| {
                    list.iter().any(|r| {
                        r.door
                            && contains(centre, side, r.at)
                            && !windows.iter().any(|w| holds(w, r.at))
                    })
                })
            });
            if !door {
                unseen.push(marker_name(facts, i));
                continue;
            }
        }
        match place {
            Some(centre) => windows.push(Window {
                world: m.world.clone(),
                centre,
                side,
                seeds: vec![i],
                from_override: claimed.get(&i).copied(),
                stem: None,
                table: None,
                attach: None,
                pass: WindowPass::Marker,
                base: false,
                base_seeds: 0,
            }),
            None => {
                let host = windows
                    .iter()
                    .position(|w| {
                        joinable(w) && w.world == m.world && contains(w.centre, side, m.at)
                    })
                    .or_else(|| {
                        (0..windows.len())
                            .filter(|&k| joinable(&windows[k]) && windows[k].world == m.world)
                            .min_by(|&a, &b| {
                                let d = |k: usize| {
                                    let c = windows[k].centre;
                                    (c[0] - m.at[0]).hypot(c[1] - m.at[1])
                                };
                                d(a).total_cmp(&d(b)).then(a.cmp(&b))
                            })
                    });
                if let Some(k) = host {
                    windows[k].seeds.push(i);
                    if windows[k].from_override.is_none() && !windows[k].base {
                        windows[k].from_override = claimed.get(&i).copied();
                    }
                }
            }
        }
    }
    if !unseen.is_empty() {
        notes.push(format!(
            "{} markers the player never sees in the source get no area: {}",
            unseen.len(),
            unseen.join(", ")
        ));
    }
    if joined_base > 0 {
        notes.push(format!(
            "{joined_base} markers of the other masters stand in a base window and join its area, the window unmoved"
        ));
    }
    // Worldspaces with no marker: windows over their quest content (a base
    // worldspace's base windows stand).
    let marked: BTreeSet<String> = windows
        .iter()
        .filter(|w| w.pass == WindowPass::Marker)
        .map(|w| w.world.clone())
        .collect();
    let mut no_marker_windows: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (k, w) in windows.iter().enumerate() {
        if w.pass == WindowPass::NoMarker {
            no_marker_windows
                .entry(w.world.clone())
                .or_default()
                .push(k);
        }
    }
    let base_no_marker: BTreeSet<String> = no_marker_windows.keys().cloned().collect();
    for world in &kept {
        if marked.contains(world) || base_no_marker.contains(world) {
            continue;
        }
        let points: Vec<[f32; 2]> = match content.get(world.as_str()) {
            Some(list) if !list.is_empty() => list.iter().map(|r| r.at).collect(),
            _ => facts
                .exterior_refs
                .iter()
                .filter(|r| &r.world == world)
                .map(|r| r.at)
                .collect(),
        };
        let mut left_points = points.clone();
        let mut made = 0usize;
        while !left_points.is_empty() && made < config.max_windows_per_worldspace.max(1) {
            // The point whose window holds the most points left; ties to
            // the first.
            let mut best = (0usize, 0usize);
            for (i, p) in left_points.iter().enumerate() {
                let n = left_points
                    .iter()
                    .filter(|q| contains(*p, side, **q))
                    .count();
                if n > best.1 {
                    best = (i, n);
                }
            }
            let at = left_points[best.0];
            let held: Vec<[f32; 2]> = left_points
                .iter()
                .copied()
                .filter(|q| contains(at, side, *q))
                .collect();
            let n = held.len() as f32;
            let mut centre = [
                held.iter().map(|q| q[0]).sum::<f32>() / n,
                held.iter().map(|q| q[1]).sum::<f32>() / n,
            ];
            // Not over an earlier window of this worldspace.
            let earlier: Vec<[f32; 2]> = no_marker_windows
                .get(world)
                .map(|v| v.iter().map(|&k| windows[k].centre).collect())
                .unwrap_or_default();
            for e in &earlier {
                let (dx, dy) = (centre[0] - e[0], centre[1] - e[1]);
                if dx.abs() < side && dy.abs() < side {
                    let sign = |d: f32| if d >= 0.0 { 1.0 } else { -1.0 };
                    if dx.abs() >= dy.abs() {
                        centre[0] = e[0] + sign(dx) * (side + 1.0);
                    } else {
                        centre[1] = e[1] + sign(dy) * (side + 1.0);
                    }
                }
            }
            left_points.retain(|q| !contains(centre, side, *q) && !contains(at, side, *q));
            windows.push(Window {
                world: world.clone(),
                centre,
                side,
                seeds: Vec::new(),
                from_override: None,
                stem: None,
                table: None,
                attach: None,
                pass: WindowPass::NoMarker,
                base: false,
                base_seeds: 0,
            });
            no_marker_windows
                .entry(world.clone())
                .or_default()
                .push(windows.len() - 1);
            made += 1;
        }
        if !left_points.is_empty() {
            notes.push(format!(
                "worldspace {}: {} windows (max_windows_per_worldspace) leave {} quest points out",
                editor_of(world),
                made,
                left_points.len()
            ));
        }
    }
    // Quest windows: where quest content no window holds gathers (at
    // least `quest_window_min_points` doors, quest references and unique
    // named people in one window), a window joins the area of the nearest
    // marker window of its worldspace. Never one per wilderness cell:
    // only where the content is.
    // The cap counts the base windows of both kinds.
    let base_quest_windows = windows
        .iter()
        .filter(|w| w.pass == WindowPass::Quest)
        .count();
    let mut quest_windows = base_quest_windows;
    if config.quest_window_min_points > 0 {
        for world in &kept {
            let Some(list) = content.get(world.as_str()) else {
                continue;
            };
            let owners: Vec<usize> = (0..windows.len())
                .filter(|&k| &windows[k].world == world && !windows[k].seeds.is_empty())
                .collect();
            if owners.is_empty() {
                continue;
            }
            let held = |at: [f32; 2], windows: &[Window]| {
                windows
                    .iter()
                    .any(|w| &w.world == world && contains(w.centre, side, at))
            };
            let mut points: Vec<[f32; 2]> = list
                .iter()
                .map(|r| r.at)
                .filter(|p| !held(*p, &windows))
                .collect();
            while quest_windows < config.max_quest_windows {
                let mut best: Option<(usize, usize)> = None;
                for (i, p) in points.iter().enumerate() {
                    let n = points.iter().filter(|q| contains(*p, side, **q)).count();
                    if best.is_none_or(|(_, b)| n > b) {
                        best = Some((i, n));
                    }
                }
                let Some((i, n)) = best else { break };
                if n < config.quest_window_min_points {
                    break;
                }
                let at = points[i];
                let inside: Vec<[f32; 2]> = points
                    .iter()
                    .copied()
                    .filter(|q| contains(at, side, *q))
                    .collect();
                let k = inside.len() as f32;
                let mut centre = [
                    inside.iter().map(|q| q[0]).sum::<f32>() / k,
                    inside.iter().map(|q| q[1]).sum::<f32>() / k,
                ];
                // Off every window it meets, along the smaller overlap.
                for _ in 0..4 {
                    let hit = windows.iter().find(|w| {
                        &w.world == world
                            && (w.centre[0] - centre[0]).abs() < side
                            && (w.centre[1] - centre[1]).abs() < side
                    });
                    let Some(w) = hit else { break };
                    let (dx, dy) = (centre[0] - w.centre[0], centre[1] - w.centre[1]);
                    let sign = |d: f32| if d >= 0.0 { 1.0 } else { -1.0 };
                    if (side - dx.abs()) <= (side - dy.abs()) {
                        centre[0] = w.centre[0] + sign(dx) * (side + 1.0);
                    } else {
                        centre[1] = w.centre[1] + sign(dy) * (side + 1.0);
                    }
                }
                let clear = !windows.iter().any(|w| {
                    &w.world == world
                        && (w.centre[0] - centre[0]).abs() < side
                        && (w.centre[1] - centre[1]).abs() < side
                });
                let gained = points
                    .iter()
                    .filter(|q| contains(centre, side, **q))
                    .count();
                if !clear || gained < config.quest_window_min_points {
                    // This seed point is spent; the others stay candidates.
                    points.retain(|q| *q != at);
                    continue;
                }
                points.retain(|q| !contains(centre, side, *q));
                let owner = owners
                    .iter()
                    .copied()
                    .min_by(|&a, &b| {
                        let d = |k: usize| {
                            let c = windows[k].centre;
                            (c[0] - centre[0]).hypot(c[1] - centre[1])
                        };
                        d(a).total_cmp(&d(b)).then(a.cmp(&b))
                    })
                    .unwrap_or(owners[0]);
                windows.push(Window {
                    world: world.clone(),
                    centre,
                    side,
                    seeds: Vec::new(),
                    from_override: None,
                    stem: None,
                    table: None,
                    attach: Some(owner),
                    pass: WindowPass::Quest,
                    base: false,
                    base_seeds: 0,
                });
                quest_windows += 1;
            }
        }
    }
    if quest_windows > base_quest_windows {
        let made = quest_windows - base_quest_windows;
        notes.push(format!(
            "{made} quest windows (at least {} doors, quest references or named people no marker window holds) joined the nearest area",
            config.quest_window_min_points
        ));
    }
    // Anchor windows: where at least `quest_anchor_min_points` quest
    // anchors (references a quest's own data names, `facts::quest_anchors`)
    // stand that no window holds, a window joins the nearest marker
    // window's area, as a quest window does: a step of a quest is never
    // left in the wilderness while windows remain. Each is centred on the
    // anchors around its seed, else at the centre (abutting the windows it
    // meets, or on a lattice of quarter reaches about the seed) that keeps
    // the seed inside by the marker margin, overlaps no window and holds
    // the most anchors; a seed no such window takes is spent (and reported
    // with its quests).
    let mut anchor_windows = 0usize;
    let mut narrow_anchor_windows = 0usize;
    let mut anchor_moves = 0usize;
    if config.quest_anchor_min_points > 0 {
        for world in &kept {
            let owners: Vec<usize> = (0..windows.len())
                .filter(|&k| &windows[k].world == world && !windows[k].seeds.is_empty())
                .collect();
            if owners.is_empty() {
                continue;
            }
            let held = |at: [f32; 2], windows: &[Window]| {
                windows
                    .iter()
                    .any(|w| &w.world == world && contains(w.centre, w.side, at))
            };
            let mut anchors: Vec<[f32; 2]> = facts
                .exterior_refs
                .iter()
                .filter(|r| &r.world == world && !r.quests.is_empty())
                .map(|r| r.at)
                .filter(|p| !held(*p, &windows))
                .collect();
            let others: Vec<[f32; 2]> = content
                .get(world.as_str())
                .map(|list| list.iter().map(|r| r.at).collect())
                .unwrap_or_default();
            let all_anchors: Vec<[f32; 2]> = facts
                .exterior_refs
                .iter()
                .filter(|r| &r.world == world && !r.quests.is_empty())
                .map(|r| r.at)
                .collect();
            while quest_windows < config.max_quest_windows && !anchors.is_empty() {
                // The seed: the anchor whose window holds the most anchors,
                // then the most other content, then the first.
                let mut best: Option<(usize, usize, usize)> = None;
                for (i, p) in anchors.iter().enumerate() {
                    let n = anchors.iter().filter(|q| contains(*p, side, **q)).count();
                    let c = others
                        .iter()
                        .filter(|q| contains(*p, side, **q) && !held(**q, &windows))
                        .count();
                    if best.is_none_or(|(_, bn, bc)| (n, c) > (bn, bc)) {
                        best = Some((i, n, c));
                    }
                }
                let Some((i, n, _)) = best else { break };
                if n < config.quest_anchor_min_points {
                    break;
                }
                let at = anchors[i];
                let near: Vec<[f32; 2]> = anchors
                    .iter()
                    .copied()
                    .filter(|q| contains(at, side, *q))
                    .collect();
                let k = near.len() as f32;
                let wanted = [
                    near.iter().map(|q| q[0]).sum::<f32>() / k,
                    near.iter().map(|q| q[1]).sum::<f32>() / k,
                ];
                let keeps =
                    |c: [f32; 2]| (at[0] - c[0]).abs() <= reach && (at[1] - c[1]).abs() <= reach;
                let overlaps = |c: [f32; 2]| {
                    windows
                        .iter()
                        .any(|w| &w.world == world && windows_meet(w.centre, w.side, c, side))
                };
                let mut xs = vec![wanted[0], at[0]];
                let mut ys = vec![wanted[1], at[1]];
                for w in windows.iter().filter(|w| {
                    let span = w.side * 0.5 + side * 1.5;
                    &w.world == world
                        && (w.centre[0] - at[0]).abs() < span
                        && (w.centre[1] - at[1]).abs() < span
                }) {
                    let half = (w.side + side) * 0.5 + 1.0;
                    xs.push(w.centre[0] - half);
                    xs.push(w.centre[0] + half);
                    ys.push(w.centre[1] - half);
                    ys.push(w.centre[1] + half);
                }
                // And a lattice of centres around the seed, every quarter
                // of the reach, that keep it inside.
                for step in -4..=4 {
                    let d = reach * step as f32 / 4.0;
                    xs.push(at[0] + d);
                    ys.push(at[1] + d);
                }
                let mut pick: Option<(usize, f32, [f32; 2], f32)> = None;
                for &x in &xs {
                    for &y in &ys {
                        let c = [x, y];
                        if !keeps(c) || overlaps(c) {
                            continue;
                        }
                        let holds = anchors.iter().filter(|q| contains(c, side, **q)).count();
                        let d = (c[0] - wanted[0]).hypot(c[1] - wanted[1]);
                        let better = match pick {
                            None => true,
                            Some((bh, bd, _, _)) => holds > bh || (holds == bh && d < bd),
                        };
                        if better {
                            pick = Some((holds, d, c, side));
                        }
                    }
                }
                let nudged = if pick.is_none() {
                    nudge(
                        &mut windows,
                        world,
                        at,
                        &all_anchors,
                        &others,
                        facts,
                        side,
                        margin,
                    )
                } else {
                    None
                };
                if nudged.is_some() {
                    anchors.retain(|q| !held(*q, &windows));
                    anchor_moves += 1;
                    continue;
                }
                if pick.is_none() {
                    // Abutting the windows it meets, the seed near the edge
                    // (2% then 0.5% of the side).
                    let mut lx = vec![at[0]];
                    let mut ly = vec![at[1]];
                    for w in windows.iter().filter(|w| {
                        let span = w.side * 0.5 + side * 1.5;
                        &w.world == world
                            && (w.centre[0] - at[0]).abs() < span
                            && (w.centre[1] - at[1]).abs() < span
                    }) {
                        let half = (w.side + side) * 0.5 + 1.0;
                        lx.push(w.centre[0] - half);
                        lx.push(w.centre[0] + half);
                        ly.push(w.centre[1] - half);
                        ly.push(w.centre[1] + half);
                    }
                    let overlaps = |c: [f32; 2]| {
                        windows
                            .iter()
                            .any(|w| &w.world == world && windows_meet(w.centre, w.side, c, side))
                    };
                    for share in [0.02f32, 0.005f32] {
                        let loose = side * (0.5 - share);
                        for &x in &lx {
                            for &y in &ly {
                                let c = [x, y];
                                if (at[0] - c[0]).abs() > loose
                                    || (at[1] - c[1]).abs() > loose
                                    || !contains(c, side, at)
                                    || overlaps(c)
                                {
                                    continue;
                                }
                                let holds =
                                    anchors.iter().filter(|q| contains(c, side, **q)).count();
                                let d = (c[0] - at[0]).hypot(c[1] - at[1]);
                                let better = match pick {
                                    None => true,
                                    Some((bh, bd, _, _)) => holds > bh || (holds == bh && d < bd),
                                };
                                if better {
                                    pick = Some((holds, d, c, side));
                                }
                            }
                        }
                        if pick.is_some() {
                            break;
                        }
                    }
                }
                if pick.is_none()
                    && let Some((c, w_side)) =
                        fit_smaller_anchor_window(&windows, world, at, &anchors, side)
                {
                    let holds = anchors.iter().filter(|q| contains(c, w_side, **q)).count();
                    pick = Some((holds, 0.0, c, w_side));
                }
                let Some((_, _, centre, w_side)) = pick else {
                    // No window takes it (it stands between windows that
                    // neither move nor leave room): the seed is spent; the
                    // others stay candidates.
                    anchors.remove(i);
                    continue;
                };
                anchors.retain(|q| !contains(centre, w_side, *q));
                let owner = owners
                    .iter()
                    .copied()
                    .min_by(|&a, &b| {
                        let d = |k: usize| {
                            let c = windows[k].centre;
                            (c[0] - centre[0]).hypot(c[1] - centre[1])
                        };
                        d(a).total_cmp(&d(b)).then(a.cmp(&b))
                    })
                    .unwrap_or(owners[0]);
                windows.push(Window {
                    world: world.clone(),
                    centre,
                    side: w_side,
                    seeds: Vec::new(),
                    from_override: None,
                    stem: None,
                    table: None,
                    attach: Some(owner),
                    pass: WindowPass::Quest,
                    base: false,
                    base_seeds: 0,
                });
                quest_windows += 1;
                anchor_windows += 1;
                if (w_side - side).abs() > 1.0 {
                    narrow_anchor_windows += 1;
                }
            }
        }
    }
    if anchor_moves > 0 {
        notes.push(format!(
            "{anchor_moves} windows moved (by at most half their side, every marker, door, quest reference, named person and quest anchor they held kept) to take a quest anchor standing just past their edge"
        ));
    }
    if anchor_windows > 0 {
        let narrow = if narrow_anchor_windows > 0 {
            format!(" ({narrow_anchor_windows} fitted narrower into gaps between windows)")
        } else {
            String::new()
        };
        notes.push(format!(
            "{anchor_windows} anchor windows{narrow} (at least {} quest anchors, references a quest's own stages, objectives, script, dialogue or packages name, no window held) joined the nearest area",
            config.quest_anchor_min_points
        ));
    }

    // A quest or anchor window holding doors into interiors joins the area
    // of the marker those interiors anchor to (the one nearest their doors),
    // as an interior without a window does: its own centre can lie nearer to
    // a place that has nothing to do with them.
    let mut by_doors = 0usize;
    for k in 0..windows.len() {
        let w = &windows[k];
        let Some(owner) = w.attach.filter(|_| w.pass == WindowPass::Quest && !w.base) else {
            continue;
        };
        let mut votes: BTreeMap<usize, usize> = BTreeMap::new();
        for cluster in &facts.clusters {
            let doors = cluster
                .exits
                .iter()
                .filter(|e| e.world == w.world && contains(w.centre, w.side, e.at))
                .count();
            if doors == 0 || cluster.anchor_world.as_ref() != Some(&w.world) {
                continue;
            }
            let home = cluster.anchor_marker.as_ref().and_then(|m| {
                windows
                    .iter()
                    .position(|o| o.seeds.iter().any(|&i| &facts.markers[i].form == m))
            });
            if let Some(home) = home {
                *votes.entry(home).or_default() += doors;
            }
        }
        // The most doors; on a tie the area it has, else the first window.
        let Some((&home, _)) = votes
            .iter()
            .max_by_key(|&(&h, &n)| (n, h == owner, std::cmp::Reverse(h)))
        else {
            continue;
        };
        if home != owner {
            windows[k].attach = Some(home);
            by_doors += 1;
        }
    }
    if by_doors > 0 {
        notes.push(format!(
            "{by_doors} quest and anchor windows joined the area their interiors anchor to, not the nearest one"
        ));
    }

    // Areas: one per marker window; one per marker-less worldspace.
    let mut areas: Vec<Area> = Vec::new();
    let mut window_area: Vec<usize> = vec![usize::MAX; windows.len()];
    // Each window's markers, its area's name first (`Partition::windows`).
    let mut ordered_seeds: Vec<Vec<usize>> = windows.iter().map(|w| w.seeds.clone()).collect();
    // Fixed windows of one override share one area.
    let mut override_area: BTreeMap<usize, usize> = BTreeMap::new();
    // (marker, primary area, window) of every marker standing in another
    // marker's window: one area each, made after the primaries.
    let mut satellites: Vec<(usize, usize, usize)> = Vec::new();
    for (k, w) in windows.iter().enumerate() {
        if w.seeds.is_empty() {
            continue;
        }
        if let Some(o) = w.from_override
            && let Some(&a) = override_area.get(&o)
        {
            window_area[k] = a;
            for &s in &w.seeds {
                if !areas[a].markers.contains(&facts.markers[s].form) {
                    satellites.push((s, a, k));
                }
            }
            continue;
        }
        // Named after its named marker with the most interior clusters
        // hanging off it (the door graph's anchors), then the one nearest
        // the window's centre.
        // A base window's own markers keep their order, its area's name
        // first; markers joining it follow.
        let mut seeds = w.seeds.clone();
        seeds[w.base_seeds.min(w.seeds.len())..].sort_by(|&a, &b| {
            let named = |i: usize| (never_shown(i), facts.markers[i].name.is_none());
            let anchored = |i: usize| {
                std::cmp::Reverse(
                    facts
                        .clusters
                        .iter()
                        .filter(|c| {
                            c.anchor_marker.as_deref() == Some(facts.markers[i].form.as_str())
                        })
                        .count(),
                )
            };
            let d = |i: usize| {
                let at = facts.markers[i].at;
                (at[0] - w.centre[0]).hypot(at[1] - w.centre[1])
            };
            named(a)
                .cmp(&named(b))
                .then(anchored(a).cmp(&anchored(b)))
                .then(d(a).total_cmp(&d(b)))
                .then(a.cmp(&b))
        });
        let first = seeds[0];
        ordered_seeds[k].clone_from(&seeds);
        let over = w.from_override.map(|o| &config.overrides[o]);
        let name = over
            .and_then(|o| o.name.clone())
            .or_else(|| never_shown(first).then(|| door_name(facts, w)).flatten())
            .unwrap_or_else(|| marker_name(facts, first));
        let area = Area {
            name,
            markers: vec![facts.markers[first].form.clone()],
            editor_id: facts.markers[first]
                .editor_id
                .clone()
                .unwrap_or_else(|| facts.markers[first].form.clone()),
            worldspace: editor_of(&w.world),
            kind: Kind::Open,
            kind_from: String::new(),
            measure: None,
            maps: Vec::new(),
            entrances: Vec::new(),
            no_entrance: Vec::new(),
            world_xy: None,
            map_xy: [0, 0],
            moved_px: 0.0,
            start_known: false,
            override_of: over.map(|o| o.area.clone()),
            satellite_of: None,
            entrance_marker: None,
        };
        areas.push(area);
        window_area[k] = areas.len() - 1;
        for &s in &seeds[1..] {
            satellites.push((s, areas.len() - 1, k));
        }
        if let Some(o) = w.from_override {
            override_area.insert(o, areas.len() - 1);
        }
    }
    for (world, list) in &no_marker_windows {
        let w = &facts.worlds[world];
        let over = config.overrides.iter().position(|o| {
            glob(&o.area, &w.editor_id) || w.name.as_deref().is_some_and(|n| glob(&o.area, n))
        });
        let name = over
            .and_then(|o| config.overrides[o].name.clone())
            .or_else(|| w.name.clone())
            .unwrap_or_else(|| w.editor_id.clone());
        areas.push(Area {
            name,
            markers: Vec::new(),
            editor_id: w.editor_id.clone(),
            worldspace: w.editor_id.clone(),
            kind: Kind::Open,
            kind_from: String::new(),
            measure: None,
            maps: Vec::new(),
            entrances: Vec::new(),
            no_entrance: Vec::new(),
            world_xy: None,
            map_xy: [0, 0],
            moved_px: 0.0,
            start_known: false,
            override_of: over.map(|o| config.overrides[o].area.clone()),
            satellite_of: None,
            entrance_marker: None,
        });
        for &k in list {
            window_area[k] = areas.len() - 1;
        }
    }
    // Quest windows join their owner's area.
    for k in 0..windows.len() {
        if let Some(owner) = windows[k].attach
            && window_area[owner] != usize::MAX
        {
            window_area[k] = window_area[owner];
        }
    }
    // Fixed windows with no marker: their override's area, else a new one.
    for k in 0..windows.len() {
        if window_area[k] != usize::MAX {
            continue;
        }
        let o = windows[k].from_override.unwrap_or(usize::MAX);
        if let Some(&a) = override_area.get(&o) {
            window_area[k] = a;
            continue;
        }
        let over = config.overrides.get(o);
        areas.push(Area {
            name: over
                .and_then(|x| x.name.clone())
                .unwrap_or_else(|| editor_of(&windows[k].world)),
            markers: Vec::new(),
            editor_id: editor_of(&windows[k].world),
            worldspace: editor_of(&windows[k].world),
            kind: Kind::Open,
            kind_from: String::new(),
            measure: None,
            maps: Vec::new(),
            entrances: Vec::new(),
            no_entrance: Vec::new(),
            world_xy: None,
            map_xy: [0, 0],
            moved_px: 0.0,
            start_known: false,
            override_of: over.map(|x| x.area.clone()),
            satellite_of: None,
            entrance_marker: None,
        });
        window_area[k] = areas.len() - 1;
        override_area.insert(o, areas.len() - 1);
    }

    // One area per marker: a marker standing in another marker's window
    // gets its own area, named after it, at its own place on the world
    // map, its `ShowMap` marking it; its one entrance is the window's map
    // at the marker's own place. The window's interiors stay its primary
    // area's (the area the window was made for). Satellites come after
    // every primary, so a shared map belongs to its primary (the lowest
    // area naming a map owns it, SPEC-018 5.2).
    satellites.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
    let mut satellite_window: Vec<(usize, usize)> = Vec::new();
    for (s, primary, k) in satellites {
        let m = &facts.markers[s];
        // A marker no window holds (it joined the nearest window, which may
        // stand far off): when a door to another worldspace stands near it
        // (a town's gate), its area enters on the map holding that door's
        // far side, at the map's own entrance.
        let mut k = k;
        let mut at_marker = true;
        if !contains(windows[k].centre, windows[k].side, m.at) {
            let gate = facts
                .crossings
                .iter()
                .filter(|c| c.from_world == m.world)
                .map(|c| ((c.from[0] - m.at[0]).hypot(c.from[1] - m.at[1]), c))
                .filter(|(d, _)| *d <= side * 0.5)
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .and_then(|(_, c)| {
                    windows
                        .iter()
                        .position(|w| w.world == c.to_world && contains(w.centre, w.side, c.to))
                });
            if let Some(far) = gate {
                k = far;
                at_marker = false;
            }
        }
        left.markers_sharing
            .push((m.form.clone(), areas[primary].name.clone()));
        areas.push(Area {
            name: marker_name(facts, s),
            markers: vec![m.form.clone()],
            editor_id: m.editor_id.clone().unwrap_or_else(|| m.form.clone()),
            worldspace: editor_of(&windows[k].world),
            kind: Kind::Open,
            kind_from: format!(
                "its marker stands on the exterior map of {}",
                areas[primary].name
            ),
            measure: None,
            maps: Vec::new(),
            entrances: Vec::new(),
            no_entrance: Vec::new(),
            world_xy: None,
            map_xy: [0, 0],
            moved_px: 0.0,
            start_known: false,
            override_of: None,
            satellite_of: Some(primary),
            entrance_marker: at_marker.then(|| m.form.clone()),
        });
        satellite_window.push((areas.len() - 1, k));
    }

    // Exterior maps, with stems.
    let mut taken: BTreeSet<String> = BTreeSet::new();
    for w in &windows {
        if let Some(stem) = &w.stem
            && !taken.insert(stem.clone())
        {
            return Err(PartitionError::Input(format!(
                "two override maps share the stem {stem}"
            )));
        }
    }
    for layer in request.override_layers.values() {
        for (stem, _, _) in &layer.interiors {
            if !taken.insert(stem.clone()) {
                return Err(PartitionError::Input(format!(
                    "override layer {} names the stem {stem} twice or over another map",
                    layer.file
                )));
            }
        }
    }
    let mut maps: Vec<PlannedMap> = Vec::new();
    for (k, w) in windows.iter().enumerate() {
        let a = window_area[k];
        let stem = match &w.stem {
            Some(s) => s.clone(),
            None => {
                let base = if w.seeds.is_empty() {
                    areas[a].name.clone()
                } else {
                    facts.markers[w.seeds[0]]
                        .editor_id
                        .clone()
                        .map(|e| {
                            let lower = e.to_ascii_lowercase();
                            [
                                "mapmarkerref",
                                "mapmarker",
                                "markerref",
                                "marker",
                                "mm",
                                "ref",
                            ]
                            .iter()
                            .find_map(|t| lower.strip_suffix(t).map(str::to_owned))
                            .filter(|s| s.len() >= 3)
                            .unwrap_or(lower)
                        })
                        .unwrap_or_else(|| areas[a].name.clone())
                };
                stem_for(&base, &editor_of(&w.world), &mut taken)
            }
        };
        maps.push(PlannedMap {
            stem: stem.clone(),
            area: Some(a),
            worldspace: Some(editor_of(&w.world)),
            centre: Some(w.centre),
            cells: Some(window_cells(w.centre, w.side)),
            window_side: ((w.side - side).abs() > 1.0).then_some(w.side),
            interior_form: None,
            interior_id: None,
            interior_editor_id: None,
            entry: None,
            cluster: None,
            label: areas[a].name.clone(),
            table: w.table.clone(),
            flat: false,
            interior_centre: None,
        });
        areas[a].maps.push(stem);
    }

    // Interiors.
    let window_of_point = |world: &str, at: [f32; 2]| -> Option<usize> {
        windows
            .iter()
            .position(|w| w.world == world && contains(w.centre, w.side, at))
    };
    let area_of_marker: BTreeMap<&str, usize> = areas
        .iter()
        .enumerate()
        .flat_map(|(a, area)| area.markers.iter().map(move |m| (m.as_str(), a)))
        .collect();
    let area_of_world: BTreeMap<String, usize> = no_marker_windows
        .iter()
        .filter_map(|(w, list)| list.first().map(|&k| (w.clone(), window_area[k])))
        .collect();
    // Override interiors by editor id (case folded): (override, stem, table).
    let mut override_interiors: BTreeMap<String, (usize, String, toml::Table)> = BTreeMap::new();
    for (&o, layer) in request.override_layers {
        for (stem, id, table) in &layer.interiors {
            override_interiors.insert(id.to_ascii_lowercase(), (o, stem.clone(), table.clone()));
        }
    }
    let mut cluster_area: Vec<(usize, Option<usize>, Entry)> = Vec::new();
    for (c, cluster) in facts.clusters.iter().enumerate() {
        // An override naming any of its cells takes it.
        let claimed_by = cluster.cells.iter().find_map(|cell| {
            let e = facts
                .interiors
                .get(cell)?
                .editor_id
                .as_deref()?
                .to_ascii_lowercase();
            override_interiors.get(&e).map(|(o, _, _)| *o)
        });
        if let Some(o) = claimed_by
            && let Some(&a) = override_area.get(&o)
        {
            let door = cluster
                .exits
                .iter()
                .any(|e| window_of_point(&e.world, e.at).is_some_and(|k| window_area[k] == a));
            cluster_area.push((c, Some(a), if door { Entry::Door } else { Entry::Remote }));
            continue;
        }
        let mut votes: BTreeMap<usize, usize> = BTreeMap::new();
        for e in &cluster.exits {
            if let Some(k) = window_of_point(&e.world, e.at) {
                *votes.entry(k).or_default() += 1;
            }
        }
        if let Some((&k, _)) = votes.iter().max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0))) {
            cluster_area.push((c, Some(window_area[k]), Entry::Door));
            continue;
        }
        if cluster.exits.is_empty() {
            cluster_area.push((c, None, Entry::Isolated));
            continue;
        }
        let by_marker = cluster
            .anchor_marker
            .as_deref()
            .and_then(|m| area_of_marker.get(m).copied());
        let by_world = cluster
            .anchor_world
            .as_deref()
            .and_then(|w| area_of_world.get(w).copied());
        match by_marker.or(by_world) {
            Some(a) => cluster_area.push((c, Some(a), Entry::Remote)),
            None => cluster_area.push((c, None, Entry::Isolated)),
        }
    }
    let world_of_area: Vec<String> = areas.iter().map(|a| a.worldspace.clone()).collect();
    for (c, area, entry) in &cluster_area {
        let cluster: &ClusterRow = &facts.clusters[*c];
        for cell in &cluster.cells {
            let Some(row) = facts.interiors.get(cell) else {
                continue;
            };
            let what = row.editor_id.clone().unwrap_or_else(|| row.form.clone());
            if config.skips_interior(row.editor_id.as_deref()) {
                left.interiors.push((what, "skip_interiors".to_owned()));
                continue;
            }
            if row.navmesh_triangles == 0 {
                left.interiors.push((
                    what,
                    "no navmesh: the map stage has no floor to build it on".to_owned(),
                ));
                continue;
            }
            let over = row
                .editor_id
                .as_deref()
                .and_then(|e| override_interiors.get(&e.to_ascii_lowercase()));
            let stem = match over {
                Some((_, stem, _)) => stem.clone(),
                None => {
                    let base = row.editor_id.clone().unwrap_or_else(|| row.id.clone());
                    let world = area.map_or("", |a| world_of_area[a].as_str());
                    stem_for(&base, world, &mut taken)
                }
            };
            let label = row
                .name
                .clone()
                .or_else(|| row.editor_id.clone())
                .unwrap_or_else(|| stem.clone());
            maps.push(PlannedMap {
                stem: stem.clone(),
                area: *area,
                worldspace: None,
                centre: None,
                cells: None,
                window_side: None,
                interior_form: Some(row.form.clone()),
                interior_id: Some(row.id.clone()),
                interior_editor_id: row.editor_id.clone(),
                entry: Some(*entry),
                cluster: Some(cluster.root.clone()),
                label,
                table: over.map(|(_, _, t)| t.clone()),
                flat: false,
                interior_centre: row.navmesh_centre,
            });
            if let Some(a) = area {
                areas[*a].maps.push(stem);
            }
        }
    }

    // Kinds.
    for (a, area) in areas.iter_mut().enumerate() {
        if area.satellite_of.is_some() {
            continue;
        }
        let first = maps.iter().find(|m| m.area == Some(a) && m.is_exterior());
        let over = area
            .override_of
            .as_ref()
            .and_then(|o| config.overrides.iter().position(|x| &x.area == o));
        let over_kind = over.and_then(|o| config.overrides[o].kind);
        let Some(first) = first else {
            area.kind = Kind::Interior;
            area.kind_from = "no exterior map".to_owned();
            continue;
        };
        let world = facts
            .world_by_editor_id(first.worldspace.as_deref().unwrap_or(""))
            .map(|w| w.form.clone())
            .unwrap_or_default();
        let centre = first.centre.unwrap_or_default();
        let first_side = first.window_side.unwrap_or(side);
        let (walk, covered, levels) = measure(facts, &world, centre, first_side, &config.classify);
        let mut cells_in: BTreeSet<&str> = BTreeSet::new();
        let mut clusters_in: BTreeSet<&str> = BTreeSet::new();
        for cluster in &facts.clusters {
            for e in &cluster.exits {
                if e.world == world && contains(centre, first_side, e.at) {
                    cells_in.insert(e.cell.as_str());
                    clusters_in.insert(cluster.root.as_str());
                }
            }
        }
        let share = if walk == 0 {
            0.0
        } else {
            covered as f64 / walk as f64
        };
        let measured = if share >= config.classify.hub_min_covered_share
            && cells_in.len() >= config.classify.hub_min_interiors
        {
            Kind::Hub
        } else {
            Kind::Open
        };
        area.measure = Some(Measure {
            walk_samples: walk,
            covered_samples: covered,
            covered_share: share,
            max_levels: levels,
            interiors_in_window: cells_in.len(),
            clusters_in_window: clusters_in.len(),
            measured: Some(measured),
        });
        // An override's layer file gives maps and dials, never the kind:
        // only `kind` in the world file overrides the measure.
        (area.kind, area.kind_from) = match over_kind {
            Some(k) => (k, format!("override kind = {}", k.name())),
            None => (
                measured,
                format!(
                    "measured: {:.1} % of {walk} walk samples covered (hub from {:.1} %), {} \
                     interiors at the window's doors (hub from {})",
                    share * 100.0,
                    config.classify.hub_min_covered_share * 100.0,
                    cells_in.len(),
                    config.classify.hub_min_interiors
                ),
            ),
        };
    }

    // Entrances.
    for (a, area) in areas.iter_mut().enumerate() {
        let mine: Vec<&PlannedMap> = maps.iter().filter(|m| m.area == Some(a)).collect();
        let mut entrances: Vec<String> = mine
            .iter()
            .filter(|m| m.is_exterior())
            .map(|m| m.stem.clone())
            .collect();
        let mut no_entrance: Vec<(String, String)> = Vec::new();
        for m in mine.iter().filter(|m| !m.is_exterior()) {
            let cell = m.interior_form.as_deref().unwrap_or("");
            let cluster = facts
                .clusters
                .iter()
                .find(|c| Some(c.root.as_str()) == m.cluster.as_deref());
            let own: Vec<_> = cluster
                .map(|c| c.exits.iter().filter(|e| e.cell == cell).collect())
                .unwrap_or_default();
            let wanted = matches!(
                (area.kind, m.entry),
                (Kind::Hub | Kind::Interior, _) | (Kind::Open, Some(Entry::Remote))
            );
            if !wanted {
                continue;
            }
            if own.is_empty() {
                no_entrance.push((m.stem.clone(), "entered from another interior".to_owned()));
                continue;
            }
            if own.iter().all(|e| e.locked || e.key) {
                no_entrance.push((
                    m.stem.clone(),
                    "its doors to the outside are locked: a town-map entrance would pass the \
                     lock"
                        .to_owned(),
                ));
                continue;
            }
            if entrances.len() >= MAX_ENTRANCES {
                no_entrance.push((
                    m.stem.clone(),
                    format!("the area has {MAX_ENTRANCES} entrances already"),
                ));
                continue;
            }
            entrances.push(m.stem.clone());
        }
        area.entrances = entrances;
        area.no_entrance = no_entrance;
    }
    // A satellite is entered on its window's map, and behind that at its own
    // interiors whose doors stand on no map (contracts 14.138).
    for (a, k) in &satellite_window {
        let window = maps[*k].stem.clone();
        let own = std::mem::take(&mut areas[*a].entrances);
        let own = own.into_iter().filter(|stem| {
            let map = maps.iter().find(|m| &m.stem == stem);
            map.is_some_and(|m| m.entry == Some(Entry::Remote))
        });
        areas[*a].entrances = std::iter::once(window)
            .chain(own)
            .take(MAX_ENTRANCES)
            .collect();
    }
    // An area without an entrance cannot be a city: its maps stay, as
    // maps of no area.
    let mut keep_area: Vec<bool> = areas.iter().map(|a| !a.entrances.is_empty()).collect();
    for (a, area) in areas.iter().enumerate() {
        if !keep_area[a] {
            left.areas.push((
                area.name.clone(),
                "no entrance: every interior's door is locked, and no exterior map".to_owned(),
            ));
        }
    }

    // The --areas subset.
    if !request.filter.is_empty() {
        for (a, area) in areas.iter().enumerate() {
            if !request.filter.iter().any(|f| area_matches(f, area, facts)) {
                keep_area[a] = false;
            }
        }
        if !keep_area.iter().any(|k| *k) {
            return Err(PartitionError::Input(format!(
                "--areas {} matches no area",
                request.filter.join(", ")
            )));
        }
    }
    // A kept satellite keeps its primary: its entrance is the primary's
    // map.
    for a in 0..areas.len() {
        if keep_area[a]
            && let Some(p) = areas[a].satellite_of
        {
            keep_area[p] = true;
        }
    }
    let subset = !request.filter.is_empty();
    // A subset keeps the isolated maps its kept maps' scripts lead to
    // (`isolated_reached`).
    let reached = if subset {
        isolated_reached(&maps, &keep_area, facts, side)
    } else {
        BTreeSet::new()
    };
    // Renumber the kept areas; maps of dropped areas go (a subset), or stay
    // as maps of no area (no entrance).
    let mut new_index: Vec<Option<usize>> = vec![None; areas.len()];
    let mut kept_areas: Vec<Area> = Vec::new();
    for (a, area) in areas.into_iter().enumerate() {
        if keep_area[a] {
            new_index[a] = Some(kept_areas.len());
            kept_areas.push(area);
        } else if !subset {
            // No entrance: the maps stay, of no area.
        }
    }
    let mut areas = kept_areas;
    for area in &mut areas {
        area.satellite_of = area.satellite_of.and_then(|p| new_index[p]);
    }
    let mut kept_maps: Vec<PlannedMap> = Vec::new();
    for mut m in maps {
        match m.area {
            Some(a) => match new_index[a] {
                Some(n) => {
                    m.area = Some(n);
                    kept_maps.push(m);
                }
                None if !subset => {
                    m.area = None;
                    kept_maps.push(m);
                }
                None => {}
            },
            None if !subset || reached.contains(&m.stem) => kept_maps.push(m),
            None => {}
        }
    }
    let mut maps = kept_maps;

    // Start and the areas known at a new game.
    let matches_any =
        |area: &Area, list: &[String]| list.iter().any(|f| area_matches(f, area, facts));
    for area in &mut areas {
        area.start_known = matches_any(area, &config.start_known);
    }
    let start_area = config
        .start
        .as_ref()
        .and_then(|s| areas.iter().position(|a| area_matches(s, a, facts)));
    let start_area = match (start_area, &config.start) {
        (Some(a), _) => a,
        (None, Some(s)) if !subset => {
            return Err(PartitionError::Input(format!(
                "start = {s:?} matches no area of the world"
            )));
        }
        (None, _) => {
            if let Some(s) = &config.start {
                notes.push(format!(
                    "start = {s:?} is outside the subset; the subset starts in its first area"
                ));
            }
            0
        }
    };
    if !subset
        || config
            .start
            .as_ref()
            .is_some_and(|s| area_matches(s, &areas[start_area], facts))
    {
        areas[start_area].start_known |= config.start.is_some();
    }
    let start = areas
        .get(start_area)
        .and_then(|a| a.entrances.first().cloned())
        .ok_or_else(|| PartitionError::Input("the world has no area with an entrance".into()))?;

    // Layer order: the start map, then area by area, then the rest.
    maps.sort_by_key(|m| {
        (
            m.stem != start,
            m.area.unwrap_or(usize::MAX),
            !m.is_exterior(),
            m.interior_form.clone().unwrap_or_default(),
        )
    });

    // Every marker of a kept area.
    let marker_areas: BTreeMap<String, usize> = areas
        .iter()
        .enumerate()
        .flat_map(|(a, area)| area.markers.iter().map(move |m| (m.clone(), a)))
        .collect();

    // What is left out of the exterior windows.
    let built_windows: Vec<(String, [f32; 2], f32)> = maps
        .iter()
        .filter_map(|m| {
            let w = facts.world_by_editor_id(m.worldspace.as_deref()?)?;
            Some((w.form.clone(), m.centre?, m.window_side.unwrap_or(side)))
        })
        .collect();
    let in_window = |world: &str, at: [f32; 2]| {
        built_windows
            .iter()
            .any(|(w, c, s)| w == world && contains(*c, *s, at))
    };
    for r in &facts.exterior_refs {
        if !kept.contains(&r.world) || in_window(&r.world, r.at) {
            continue;
        }
        left.exterior_references += 1;
        let row = left.by_world.entry(editor_of(&r.world)).or_default();
        row[0] += 1;
        if r.quest {
            left.exterior_quest += 1;
            row[1] += 1;
        }
        if r.named_person {
            left.exterior_named_people += 1;
            row[2] += 1;
        }
        if r.door {
            left.exterior_doors += 1;
            row[3] += 1;
        }
        if !r.quests.is_empty() {
            left.quest_anchors
                .push((r.form.clone(), editor_of(&r.world), r.quests.clone()));
        }
    }
    // Stubs: doors of built maps whose far side no map is built from.
    let built_cells: BTreeSet<&str> = maps
        .iter()
        .filter_map(|m| m.interior_form.as_deref())
        .collect();
    let mut stub_estimate = 0usize;
    for cluster in &facts.clusters {
        for e in &cluster.exits {
            let outer_built = in_window(&e.world, e.at);
            let inner_built = built_cells.contains(e.cell.as_str());
            if outer_built != inner_built {
                stub_estimate += 1;
            }
        }
    }
    for c in &facts.crossings {
        if in_window(&c.from_world, c.from) && !in_window(&c.to_world, c.to) {
            stub_estimate += 1;
        }
    }

    let windows = windows
        .iter()
        .zip(&ordered_seeds)
        .map(|(w, seeds)| BaseWindow {
            world: w.world.clone(),
            centre: w.centre,
            side: w.side,
            markers: seeds
                .iter()
                .map(|&i| facts.markers[i].form.clone())
                .collect(),
            from_override: w.from_override,
            stem: w.stem.clone(),
            table: w.table.clone(),
            attach: w.attach,
            pass: w.pass,
        })
        .collect();
    let partition = Partition {
        main_worldspace: editor_of(&main),
        game: facts.game.clone(),
        name: config.name.clone(),
        areas,
        maps,
        start,
        left_out: left,
        stub_estimate,
        limits: request.limits.clone(),
        notes,
        filter: request.filter.to_vec(),
        marker_areas,
        discovery_radius: config.discovery_radius.max(0.0),
        windows,
    };
    check_caps(&partition)?;
    Ok(partition)
}

/// The engine's table caps against the partition.
///
/// # Errors
///
/// [`PartitionError::Cap`] naming the first limit the partition exceeds.
pub fn check_caps(p: &Partition) -> Result<(), PartitionError> {
    let maps = p.maps.len() + p.stub_estimate;
    let free = p.limits.free_maps();
    if maps > free {
        return Err(PartitionError::Cap {
            limit: "data/maps.txt map numbers 0 to 999",
            constant: "vault_formats::fallout2::maps::MAX_MAP = 999 (SPEC-018 4.2)",
            needed: maps,
            available: free,
            detail: format!(
                "{} maps and about {} stub maps from map {}; group more markers per area or \
                 build a subset with --areas",
                p.maps.len(),
                p.stub_estimate,
                p.limits.first_map
            ),
        });
    }
    let free = p.limits.free_areas();
    if p.areas.len() > free {
        return Err(PartitionError::Cap {
            limit: "data/city.txt area numbers 0 to 999",
            constant: "vault_formats::fallout2::city::MAX_AREA = 999 (SPEC-018 4.3)",
            needed: p.areas.len(),
            available: free,
            detail: format!(
                "the base table uses {} area numbers",
                p.limits.base_areas.len()
            ),
        });
    }
    for area in &p.areas {
        if area.entrances.len() > MAX_ENTRANCES {
            return Err(PartitionError::Cap {
                limit: "entrances of one area",
                constant: "vault_formats::fallout2::city::MAX_ENTRANCES = 32 (SPEC-018 4.3)",
                needed: area.entrances.len(),
                available: MAX_ENTRANCES,
                detail: format!("area {}", area.name),
            });
        }
    }
    Ok(())
}

/// The isolated maps (of no area) a subset keeps: the clusters holding a
/// cell that a script of a reference standing on a kept map names
/// ([`WorldFacts::script_links`]: an elevator's or a pod's `MoveTo` into a
/// cell no door leads to), repeatedly (a kept isolated map's scripts count
/// too). `keep_area` by area index; `side` the window's side (an
/// exterior's reach about its centre). Stems.
pub fn isolated_reached(
    maps: &[PlannedMap],
    keep_area: &[bool],
    facts: &WorldFacts,
    side: f32,
) -> BTreeSet<String> {
    let mut reached: BTreeSet<String> = BTreeSet::new();
    let stands_on = |link: &crate::world::facts::ScriptLink, m: &PlannedMap| match (
        &link.from_interior,
        &link.from_world,
    ) {
        (Some(cell), _) => m.interior_form.as_deref() == Some(cell.as_str()),
        (None, Some(world)) => {
            let w_side = m.window_side.unwrap_or(side);
            m.worldspace
                .as_deref()
                .is_some_and(|w| w.eq_ignore_ascii_case(world))
                && m.centre.is_some_and(|c| {
                    (link.at[0] - c[0]).abs() <= w_side / 2.0
                        && (link.at[1] - c[1]).abs() <= w_side / 2.0
                })
        }
        (None, None) => false,
    };
    loop {
        let kept = |m: &PlannedMap| match m.area {
            Some(a) => keep_area.get(a).copied().unwrap_or(false),
            None => reached.contains(&m.stem),
        };
        let mut clusters: BTreeSet<String> = BTreeSet::new();
        for link in &facts.script_links {
            if !maps.iter().any(|m| kept(m) && stands_on(link, m)) {
                continue;
            }
            for m in maps.iter().filter(|m| {
                m.area.is_none() && m.interior_form.as_deref() == Some(link.to_interior.as_str())
            }) {
                clusters.insert(m.cluster.clone().unwrap_or_else(|| m.stem.clone()));
            }
        }
        let before = reached.len();
        for m in maps.iter().filter(|m| m.area.is_none()) {
            let cluster = m.cluster.clone().unwrap_or_else(|| m.stem.clone());
            if clusters.contains(&cluster) {
                reached.insert(m.stem.clone());
            }
        }
        if reached.len() == before {
            return reached;
        }
    }
}
