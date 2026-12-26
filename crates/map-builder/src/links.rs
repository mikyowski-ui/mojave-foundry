//! Phase B (`DESIGN-levels.md` (c), (d)): exits between the plans.
//!
//! - **Stairs grids** first: each [`crate::StairLink`] end gets exit grids
//!   on the walkable hexes at its landing (the hex under the landing and
//!   its neighbours, on the side towards the other landing; the nearest
//!   ring further out, up to [`crate::BuildOptions::door_reach`] steps,
//!   when none is walkable): the one nearest the landing and its
//!   neighbours among those, so one to four grids. A hex already holding
//!   a door's grid is never taken.
//! - **Stub exits** next, as `build_map` makes them, their return hexes
//!   avoiding every grid of the elevation.
//! - **Door links** ([`crate::LayerOptions::link_doors`]): a door whose
//!   destination cell a map of the layer is built from leads there. The
//!   destination is the map and elevation the partner door is placed on,
//!   else the one whose band holds the arrival point's height (else the
//!   nearest band). The arrival hex is a walkable hex 2 to
//!   [`crate::exits::RETURN_RADIUS`] steps from the partner door (around
//!   the arrival point without one), never a grid hex, never hex 0 or the
//!   border; first in the component of the partner door's own grids, then
//!   in the largest component, then anywhere; nearest the arrival point
//!   (the source's teleport position), ties to the lower hex. It faces
//!   away from the partner door (the teleport's rotation without one).
//! - **Stairs links**: each end's grids lead to the other end's arrival
//!   hex: a walkable hex within [`crate::exits::RETURN_RADIUS`] steps of
//!   the other landing, 2 or more steps from that end's own grids, never a
//!   grid hex, by the same tiers and nearest the landing, facing away from
//!   it. A same-map stair leads to the map's own number, so the arrival
//!   hex is never 0 (the engine would keep the entrance).
//!
//! Whatever cannot be linked is a [`SkippedTeleport`] with the reason; the
//! other direction is still linked, one way.

use std::collections::{BTreeMap, BTreeSet};

use vault_formats::HexGrid;

use crate::exits::{self, DoorKind, RETURN_RADIUS, hexes_around, orientation_towards};
use crate::islands::{self, Components, on_border};
use crate::plan::{CellIndex, MapPlan, PlannedLink, PlannedTown};
use crate::walk::{Frame, HEXES};
use crate::{LayerInput, LinkKind, SkippedTeleport, StairLink};

/// The grids of a landing on one elevation (module notes): hexes and the
/// steps from the landing's hex to the nearest of them.
pub(crate) fn landing_grids(
    frame: &Frame,
    walkable: &[bool],
    landing: [f32; 3],
    other: [f32; 3],
    exclude: &BTreeSet<i32>,
    reach: i32,
) -> Option<(Vec<i32>, i32)> {
    let at = frame.tile_of_source(f64::from(landing[0]), f64::from(landing[1]));
    let centre = frame.hex_of_tile(at)?;
    let to = frame.tile_of_source(f64::from(other[0]), f64::from(other[1]));
    let d = [to[0] - at[0], to[1] - at[1]];
    let length = d[0].hypot(d[1]);
    let toward = (length > 1e-6).then(|| [d[0] / length, d[1] / length]);
    let offset = |hex: i32| {
        frame
            .hex_centre_tile(hex)
            .map(|c| [c[0] - at[0], c[1] - at[1]])
    };
    // A quarter of a tile of slack: the hex under the landing counts.
    let side = |hex: i32| match (toward, offset(hex)) {
        (Some(u), Some(o)) => o[0] * u[0] + o[1] * u[1] >= -0.25,
        (None, Some(_)) => true,
        (_, None) => false,
    };
    let usable = |hex: i32| {
        walkable.get(hex as usize).copied().unwrap_or(false)
            && !exclude.contains(&hex)
            && !on_border(hex)
    };
    let distance = |hex: i32| offset(hex).map_or(f64::INFINITY, |o| o[0].hypot(o[1]));
    let pick = |ring: Vec<i32>| -> Option<Vec<i32>> {
        let first = *ring
            .iter()
            .min_by(|a, b| distance(**a).total_cmp(&distance(**b)).then(a.cmp(b)))?;
        let mut out: Vec<i32> = ring
            .into_iter()
            .filter(|hex| *hex == first || HexGrid::lattice_distance(*hex, first) == Ok(1))
            .collect();
        out.sort_unstable();
        Some(out)
    };
    // The landing's hex and its neighbours, on the stair's side first.
    let near: Vec<i32> = hexes_around(centre, 1, false)
        .into_iter()
        .filter(|hex| usable(*hex))
        .collect();
    let sided: Vec<i32> = near.iter().copied().filter(|hex| side(*hex)).collect();
    for ring in [sided, near] {
        if let Some(grid) = pick(ring) {
            let steps = grid
                .iter()
                .filter_map(|hex| HexGrid::lattice_distance(centre, *hex).ok())
                .min()
                .unwrap_or(0);
            return Some((grid, steps));
        }
    }
    for steps in 2..=reach {
        let ring: Vec<i32> = hexes_around(centre, steps, true)
            .into_iter()
            .filter(|hex| usable(*hex))
            .collect();
        if let Some(grid) = pick(ring) {
            return Some((grid, steps));
        }
    }
    None
}

/// The arrival hex on an elevation (module notes).
struct Arrival<'a> {
    frame: &'a Frame,
    walkable: &'a [bool],
    components: &'a Components,
    /// Every grid hex of the elevation.
    grids: &'a BTreeSet<i32>,
    /// [`crate::LayerOptions::arrivals_in_view`].
    in_view: bool,
}

/// The farthest an arrival moves from its partner door (or landing) to
/// stand inside the engine's view border
/// ([`crate::LayerOptions::arrivals_in_view`]).
pub(crate) const VIEW_ARRIVAL_REACH: i32 = 64;

impl Arrival<'_> {
    /// The best hex among `around`'s disc of [`RETURN_RADIUS`] steps that
    /// is at least 2 steps from every hex of `keep_off`, nearest `target`
    /// (source point), preferring the components of `prefer`; with
    /// `in_view`, a hex inside the engine's view border before one outside
    /// it, and when the disc holds none inside, the nearest hex inside it
    /// within [`VIEW_ARRIVAL_REACH`] steps (the preferred components, then
    /// the largest), else the disc's best; and when the disc holds no
    /// arrival at all, the nearest walkable hex within that reach.
    fn find(&self, around: i32, keep_off: &[i32], target: [f32; 3], prefer: &[i32]) -> Option<i32> {
        let found = self.find_in(around, keep_off, target, prefer);
        let dead = self.dead_components();
        if !self.in_view || found.is_some_and(crate::plan::inside_view_border) {
            return found;
        }
        let preferred: BTreeSet<usize> = prefer
            .iter()
            .filter_map(|hex| self.components.of(*hex))
            .collect();
        let usable = |hex: i32| {
            hex > 0
                && (hex as usize) < HEXES
                && self.walkable[hex as usize]
                && !self.grids.contains(&hex)
                && !on_border(hex)
                && crate::plan::inside_view_border(hex)
                && !keep_off
                    .iter()
                    .any(|k| HexGrid::lattice_distance(*k, hex).unwrap_or(0) < 2)
        };
        // Inside the border (the preferred components, then the largest);
        // with no arrival in the disc at all, any walkable hex further out
        // (an arrival off the border beats none: the link is kept).
        let anywhere = |hex: i32| {
            hex > 0
                && (hex as usize) < HEXES
                && self.walkable[hex as usize]
                && !self.grids.contains(&hex)
                && !on_border(hex)
                && !keep_off
                    .iter()
                    .any(|k| HexGrid::lattice_distance(*k, hex).unwrap_or(0) < 2)
        };
        for wanted in [true, false] {
            for radius in 1..=VIEW_ARRIVAL_REACH {
                let ring = hexes_around(around, radius, true);
                let hit = ring.into_iter().filter(|h| usable(*h)).find(|h| {
                    let c = self.components.of(*h);
                    if wanted {
                        c.is_some_and(|c| preferred.contains(&c))
                    } else {
                        // The largest component only when a walker can
                        // leave it: never into a pocket without an exit.
                        c == Some(0) && !dead(0)
                    }
                });
                if hit.is_some() {
                    return hit;
                }
            }
        }
        if found.is_none() {
            return (RETURN_RADIUS + 1..=VIEW_ARRIVAL_REACH).find_map(|radius| {
                hexes_around(around, radius, true)
                    .into_iter()
                    .find(|h| anywhere(*h))
            });
        }
        found
    }

    fn find_in(
        &self,
        around: i32,
        keep_off: &[i32],
        target: [f32; 3],
        prefer: &[i32],
    ) -> Option<i32> {
        let point = self
            .frame
            .tile_of_source(f64::from(target[0]), f64::from(target[1]));
        let preferred: BTreeSet<usize> = prefer
            .iter()
            .filter_map(|hex| self.components.of(*hex))
            .collect();
        let dead = self.dead_components();
        let mut best: Option<(u8, u8, f64, i32)> = None;
        for hex in hexes_around(around, RETURN_RADIUS, false) {
            if hex <= 0
                || hex as usize >= HEXES
                || !self.walkable[hex as usize]
                || self.grids.contains(&hex)
                || on_border(hex)
                || keep_off
                    .iter()
                    .any(|k| HexGrid::lattice_distance(*k, hex).unwrap_or(0) < 2)
            {
                continue;
            }
            let Some(c) = self.frame.hex_centre_tile(hex) else {
                continue;
            };
            // A component no exit grid touches (a pocket a walker could
            // not leave but by the way it came, which is not here) last.
            let tier = match self.components.of(hex) {
                Some(id) if preferred.contains(&id) => 0,
                Some(id) if dead(id) => 3,
                Some(0) => 1,
                _ => 2,
            };
            let d = (c[0] - point[0]).powi(2) + (c[1] - point[1]).powi(2);
            // Inside the view border first (only with `in_view`: else every
            // hex ranks alike and the choice is as before).
            let outside = u8::from(self.in_view && !crate::plan::inside_view_border(hex));
            let better = match best {
                None => true,
                Some((bo, bt, bd, bh)) => (outside, tier, d, hex) < (bo, bt, bd, bh),
            };
            if better {
                best = Some((outside, tier, d, hex));
            }
        }
        best.map(|(_, _, _, hex)| hex)
    }
}

impl Arrival<'_> {
    /// Whether a component holds no exit grid and touches none: a walker
    /// arriving there could not leave (Wave N+7). On an elevation without
    /// any grid yet no component is dead (nothing to tell them apart).
    fn dead_components(&self) -> impl Fn(usize) -> bool {
        let live: BTreeSet<usize> = self
            .grids
            .iter()
            .flat_map(|&g| std::iter::once(g).chain(crate::walk::neighbours(g)))
            .filter_map(|h| self.components.of(h))
            .collect();
        move |id| !live.is_empty() && !live.contains(&id)
    }
}

/// Where a door placement is: map, elevation, hex.
type DoorAt = (usize, usize, i32);

/// The destination elevation of a map for a point at height `z`: the
/// elevation whose band holds it, else the nearest band; band-less
/// elevations hold every height. `None` when the map's frame does not
/// cover the point.
fn elevation_for(plan: &MapPlan, point: [f32; 3]) -> Option<(usize, f32)> {
    elevation_by(plan, point, |p| {
        plan.level_geometry.as_ref().and_then(|g| g.elevation_of(p))
    })
}

/// As [`elevation_for`], with the surface match before height bounds
/// ([`crate::plan::LegacyLevelGeometry`]); `None` too on a map without
/// levels. Only to report what the bounds change.
fn legacy_elevation_for(plan: &MapPlan, point: [f32; 3]) -> Option<usize> {
    let legacy = plan.legacy_level_geometry.as_ref()?;
    elevation_by(plan, point, |p| legacy.elevation_of(p)).map(|(e, _)| e)
}

/// [`elevation_for`] with the level surface match `surface`.
fn elevation_by(
    plan: &MapPlan,
    point: [f32; 3],
    surface: impl Fn([f32; 3]) -> Option<usize>,
) -> Option<(usize, f32)> {
    plan.frame
        .hex_of_source(f64::from(point[0]), f64::from(point[1]))?;
    // An exterior map of levels: the elevation whose surface the point is
    // on.
    if let Some(e) = surface(point) {
        return Some((e, 0.0));
    }
    plan.elevations
        .iter()
        .enumerate()
        .map(|(e, elevation)| {
            let distance = match &elevation.options.interior {
                None => 0.0,
                Some(band) => {
                    let [low, high] = band.band();
                    if point[2] < low {
                        low - point[2]
                    } else if point[2] > high {
                        point[2] - high
                    } else {
                        0.0
                    }
                }
            };
            (e, distance)
        })
        .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
}

/// Phase B over every plan (module notes).
/// A stair landing whose walkable component holds at most this many hexes,
/// and nothing else to go to, is a dead end
/// ([`crate::LayerOptions::prune_dead_end_stairs`]).
pub(crate) const DEAD_END_HEXES: usize = 60;

/// Drops the stairs with a dead-end landing (the option's notes).
fn prune_dead_end_stairs(plans: &mut [MapPlan], layer: &LayerInput) {
    let mut dead: BTreeMap<usize, String> = BTreeMap::new();
    for plan in plans.iter() {
        for (e, elevation) in plan.elevations.iter().enumerate() {
            if elevation.stair_grids.is_empty() {
                continue;
            }
            let walkable = &elevation.walkable;
            let comps = islands::components(|h| walkable[h as usize]);
            let bridge = plan.input.options.bridge_link_islands;
            let limit = plan.input.options.passage_max_length;
            let forbidden: Vec<bool> = if bridge {
                let mut f = vec![false; HEXES];
                for p in elevation.placements.iter() {
                    if p.role == crate::Role::Door {
                        f[p.hex as usize] = true;
                    }
                }
                for &hex in &elevation.options.protected_hexes {
                    if let Some(slot) = usize::try_from(hex).ok().and_then(|h| f.get_mut(h)) {
                        *slot = true;
                    }
                }
                f
            } else {
                Vec::new()
            };
            for (s, grid, _) in &elevation.stair_grids {
                let Some(id) = grid.iter().find_map(|h| comps.of(*h)) else {
                    continue;
                };
                // With `bridge_link_islands`, Phase C will merge any nearby
                // walkable island within `LINK_BRIDGE_MAX_LENGTH` non-border
                // hexes into this stair landing, so judge dead-end status on
                // the merged cluster rather than the pre-bridge fragment.
                let mut cluster: BTreeSet<usize> = [id].into_iter().collect();
                let stair_limit = limit.max(crate::passages::LINK_BRIDGE_MAX_LENGTH);
                if bridge && comps.sizes()[id] <= DEAD_END_HEXES && stair_limit > 0 {
                    let mut frontier: Vec<usize> = vec![id];
                    while let Some(seed) = frontier.pop() {
                        let mut dist = vec![usize::MAX; HEXES];
                        let mut queue = std::collections::VecDeque::new();
                        for h in comps.members(seed) {
                            dist[h as usize] = 0;
                            queue.push_back(h);
                        }
                        while let Some(u) = queue.pop_front() {
                            let d = dist[u as usize];
                            if d > stair_limit {
                                continue;
                            }
                            for v in crate::walk::neighbours(u) {
                                let vi = v as usize;
                                if let Some(other) = comps.of(v) {
                                    if cluster.insert(other) {
                                        frontier.push(other);
                                    }
                                    continue;
                                }
                                if d < stair_limit
                                    && dist[vi] == usize::MAX
                                    && !on_border(v)
                                    && !forbidden[vi]
                                {
                                    dist[vi] = d + 1;
                                    queue.push_back(v);
                                }
                            }
                        }
                    }
                }
                let size: usize = cluster.iter().map(|&c| comps.sizes()[c]).sum();
                if size > DEAD_END_HEXES {
                    continue;
                }
                let in_cluster = |h: i32| comps.of(h).is_some_and(|c| cluster.contains(&c));
                let other_stair = elevation
                    .stair_grids
                    .iter()
                    .any(|(t, g, _)| t != s && g.iter().any(|&h| in_cluster(h)));
                // A door beside the component, or whose grid (its doorstep
                // further out) stands in it, is a way out.
                let door = elevation.doors.iter().any(|d| {
                    std::iter::once(d.door_hex)
                        .chain(crate::walk::neighbours(d.door_hex))
                        .chain(d.grid.iter().copied())
                        .any(in_cluster)
                });
                // A seam into another district is a way out too.
                let seam = elevation.seam_grids.iter().any(|(h, _)| in_cluster(*h));
                // A pocket holding something to use (a usable object, a
                // container, an item to take) or a person, shown or hidden
                // (a script may enable them), is somewhere to go: its stair
                // stays (items and hidden people: Wave N+9, `layer-18`).
                let usable = elevation.placements.iter().any(|p| {
                    (p.role == crate::Role::Container
                        || p.role == crate::Role::Item
                        || (p.role == crate::Role::Scenery
                            && plan.input.options.interactive.contains(&p.reference)))
                        && std::iter::once(p.hex)
                            .chain(crate::walk::neighbours(p.hex))
                            .any(in_cluster)
                });
                let person = plan.input.critters.iter().enumerate().any(|(i, c)| {
                    plan.critter_elevation.get(i) == Some(&e)
                        && plan
                            .frame
                            .hex_of_source(f64::from(c.position[0]), f64::from(c.position[1]))
                            .is_some_and(in_cluster)
                });
                let used = plan.input.options.keep_used_pockets && (usable || person);
                if !other_stair && !door && !seam && !used {
                    dead.entry(*s).or_insert_with(|| {
                        format!(
                            "its landing on elevation {e} is a dead end ({size} walkable hexes, no other stair or door there)"
                        )
                    });
                }
            }
        }
    }
    if dead.is_empty() {
        return;
    }
    for plan in plans.iter_mut() {
        for elevation in &mut plan.elevations {
            let mut kept = Vec::new();
            for entry in std::mem::take(&mut elevation.stair_grids) {
                match dead.get(&entry.0) {
                    Some(why) => elevation.skipped.push(SkippedTeleport {
                        door: format!("stairs {}", layer.stairs[entry.0].label),
                        reason: format!("dropped: {why}"),
                    }),
                    None => kept.push(entry),
                }
            }
            elevation.stair_grids = kept;
        }
    }
}

pub(crate) fn resolve(
    plans: &mut [MapPlan],
    layer: &LayerInput,
    index: &CellIndex,
    collapsed: &BTreeMap<usize, String>,
) -> Result<(), crate::BuildError> {
    // Stairs grids.
    for (s, stair) in layer.stairs.iter().enumerate() {
        // Collapsed by the coherent-routes pass (crate::routes): no grid on
        // either end; its landings are ordinary ground.
        if let Some(why) = collapsed.get(&s) {
            let mut ends: Vec<(usize, usize)> = stair
                .ends
                .iter()
                .map(|end| (end.map, usize::from(end.elevation)))
                .collect();
            ends.dedup();
            for (m, e) in ends {
                plans[m].elevations[e].skipped.push(SkippedTeleport {
                    door: format!("stairs {}", stair.label),
                    reason: format!("collapsed by coherent routes: {why}"),
                });
            }
            continue;
        }
        for i in 0..2 {
            let end = stair.ends[i];
            let other = stair.ends[1 - i];
            let plan = &plans[end.map];
            let elevation = &plan.elevations[usize::from(end.elevation)];
            let exclude = elevation.candidate_grids();
            let found = landing_grids(
                &plan.frame,
                &elevation.walkable,
                end.point,
                other.point,
                &exclude,
                plan.input.options.door_reach.max(2),
            );
            let elevation = &mut plans[end.map].elevations[usize::from(end.elevation)];
            match found {
                Some((grid, steps)) => elevation.stair_grids.push((s, grid, steps)),
                None => elevation.skipped.push(SkippedTeleport {
                    door: format!("stairs {}", stair.label),
                    reason: format!(
                        "no walkable hex at its landing ({:.0}, {:.0}, {:.0}) on elevation {} \
                         within {} steps",
                        end.point[0],
                        end.point[1],
                        end.point[2],
                        end.elevation,
                        plans[end.map].input.options.door_reach.max(2)
                    ),
                }),
            }
        }
    }
    if layer.options.prune_dead_end_stairs {
        prune_dead_end_stairs(plans, layer);
    }
    // Town-map exits of hub maps (crate::hub), before the stub exits so
    // that no return lands on them.
    for plan in plans.iter_mut() {
        town_exits(plan);
    }
    // Stub exits, their returns avoiding every grid of the elevation.
    for plan in plans.iter_mut() {
        for elevation in &mut plan.elevations {
            let grids = elevation.candidate_grids();
            let mut skipped = std::mem::take(&mut elevation.skipped);
            elevation.door_exits = exits::stub_exits(
                &plan.frame,
                &elevation.walkable,
                &elevation.doors,
                &grids,
                &mut skipped,
            );
            elevation.skipped = skipped;
        }
    }
    let any_link = plans.iter().any(|p| {
        p.elevations
            .iter()
            .any(|e| e.doors.iter().any(|d| d.kind == DoorKind::Link))
    });
    let any_seam = plans
        .iter()
        .any(|p| p.elevations.iter().any(|e| !e.seam_grids.is_empty()));
    if !any_link && layer.stairs.is_empty() && !any_seam {
        relocate_unlinked_exterior_critters(plans);
        return Ok(());
    }
    // Per elevation: its grids and components (before passages).
    let mut grids: BTreeMap<(usize, usize), BTreeSet<i32>> = BTreeMap::new();
    let mut components: BTreeMap<(usize, usize), Components> = BTreeMap::new();
    for (m, plan) in plans.iter().enumerate() {
        for (e, elevation) in plan.elevations.iter().enumerate() {
            grids.insert((m, e), elevation.candidate_grids());
            let walkable = &elevation.walkable;
            // Hub maps: a room behind an inner door is its own component,
            // so an arrival lands where the partner door's grids are without
            // opening a door (crate notes, "Door links").
            let inner = &elevation.inner_doors;
            components.insert(
                (m, e),
                islands::components(|h| walkable[h as usize] && !inner.contains(&h)),
            );
        }
    }
    let mut doors_at: BTreeMap<String, Vec<DoorAt>> = BTreeMap::new();
    for (m, plan) in plans.iter().enumerate() {
        for (e, elevation) in plan.elevations.iter().enumerate() {
            // A hidden door counts when it has an exit.
            let late = elevation.hidden_placements.iter();
            let late = late.filter(|p| elevation.doors.iter().any(|d| d.door == p.reference));
            for placement in elevation.placements.iter().chain(late) {
                if placement.role == crate::Role::Door {
                    doors_at
                        .entry(placement.reference.clone())
                        .or_default()
                        .push((m, e, placement.hex));
                }
            }
        }
    }
    let arrival = |m: usize, e: usize| Arrival {
        frame: &plans[m].frame,
        walkable: &plans[m].elevations[e].walkable,
        components: &components[&(m, e)],
        grids: &grids[&(m, e)],
        in_view: layer.options.arrivals_in_view,
    };
    // Door links.
    let mut results: Vec<(usize, usize, Result<PlannedLink, SkippedTeleport>)> = Vec::new();
    let mut level_notes: Vec<(usize, String)> = Vec::new();
    for (m, plan) in plans.iter().enumerate() {
        for (e, elevation) in plan.elevations.iter().enumerate() {
            for door in elevation.doors.iter().filter(|d| d.kind == DoorKind::Link) {
                let skip = |reason: String| SkippedTeleport {
                    door: door.door.clone(),
                    reason,
                };
                let cell = door.cell.form.to_string();
                let point = door.teleport.position;
                // Of the districts of a split source, only the one owning
                // the arrival point.
                let owners: Vec<usize> = index
                    .cells
                    .get(&cell)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|om| {
                        plans[*om]
                            .district
                            .as_ref()
                            .is_none_or(|d| d.owns([f64::from(point[0]), f64::from(point[1])]))
                    })
                    .collect();
                let partner = doors_at
                    .get(&door.teleport.door.to_string())
                    .and_then(|places| places.iter().find(|(pm, _, _)| owners.contains(pm)))
                    .copied();
                let destination = match partner {
                    Some((pm, pe, _)) => Some((pm, pe)),
                    None => owners
                        .iter()
                        .filter_map(|om| {
                            elevation_for(&plans[*om], point).map(|(oe, d)| (d, *om, oe))
                        })
                        .min_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))))
                        .map(|(_, om, oe)| (om, oe)),
                };
                // An arrival elevation chosen by its point on a map of
                // levels: noted when the match before height bounds chose
                // another.
                if partner.is_none()
                    && let Some((dm, de)) = destination
                    && let Some(old) = legacy_elevation_for(&plans[dm], point)
                    && old != de
                {
                    level_notes.push((
                        dm,
                        format!(
                            "level assignment: arrival of {} (z {:.0}) moved from elevation \
                             {old} to elevation {de} (height-bounded surface match)",
                            door.door, point[2]
                        ),
                    ));
                }
                let Some((dm, de)) = destination else {
                    results.push((
                        m,
                        e,
                        Err(skip(format!(
                            "its arrival point ({:.0}, {:.0}) lies outside every map built from \
                             {cell}",
                            point[0], point[1]
                        ))),
                    ));
                    continue;
                };
                let target_plan = &plans[dm];
                let finite = point.iter().all(|v| v.is_finite());
                // A hub interior whose partner door opens the town map (the
                // way back is the town map, not this door): the arrival is the
                // interior's own entrance, the one the town map lands on, so
                // a traveller never starts in a side room the interior's
                // entrance does not share (crate notes, "Door links").
                let partner_key = door.teleport.door.to_string();
                let town_partner = partner.and_then(|_| {
                    // The partner opens the town map: named so, or it leads
                    // back to a pocket (a hub exterior cell).
                    let from_pocket = plan.elevations[e]
                        .options
                        .hub
                        .as_ref()
                        .is_some_and(|h| h.pocket.is_some());
                    let to_town =
                        target_plan.elevations[de]
                            .options
                            .hub
                            .as_ref()
                            .is_some_and(|h| {
                                h.pocket.is_none()
                                    && (from_pocket || h.town_doors.contains(&partner_key))
                            });
                    // Where the map's entrance is sought (its target, as
                    // the entrance rule takes it).
                    let at = target_plan
                        .entrance_near
                        .map(|(p, _)| p)
                        .unwrap_or(target_plan.window_centre);
                    let entrance = target_plan.frame.hex_of_source(at[0], at[1]);
                    entrance.filter(|_| to_town)
                });
                let (around, keep_off, prefer) = match (partner, town_partner) {
                    (Some((_, _, hex)), Some(entrance)) => {
                        (Some(entrance), vec![hex], vec![entrance])
                    }
                    (Some((_, _, hex)), None) => {
                        let partner_grids: Vec<i32> = target_plan.elevations[de]
                            .doors
                            .iter()
                            .filter(|d| d.door_hex == hex)
                            .flat_map(|d| d.grid.iter().copied())
                            .collect();
                        (Some(hex), vec![hex], partner_grids)
                    }
                    (None, _) => (
                        finite
                            .then(|| {
                                target_plan
                                    .frame
                                    .hex_of_source(f64::from(point[0]), f64::from(point[1]))
                            })
                            .flatten(),
                        Vec::new(),
                        Vec::new(),
                    ),
                };
                let target = if finite && town_partner.is_none() {
                    point
                } else {
                    match around.and_then(|h| target_plan.frame.hex_centre_tile(h)) {
                        Some(c) => {
                            let p = target_plan.frame.source_of_tile(c);
                            [p[0] as f32, p[1] as f32, 0.0]
                        }
                        None => [0.0; 3],
                    }
                };
                let found = around
                    .and_then(|around| arrival(dm, de).find(around, &keep_off, target, &prefer));
                let Some(hex) = found else {
                    results.push((
                        m,
                        e,
                        Err(skip(format!(
                            "no walkable hex for the arrival on {} elevation {de}{}",
                            target_plan.stem,
                            match partner {
                                Some((_, _, hex)) => format!(
                                    " 2 to {RETURN_RADIUS} steps from the partner door on hex \
                                     {hex}"
                                ),
                                None =>
                                    format!(" within {RETURN_RADIUS} steps of its arrival point"),
                            }
                        ))),
                    ));
                    continue;
                };
                let orientation = match partner {
                    Some((_, _, partner_hex)) => orientation_towards(partner_hex, hex),
                    None => target_plan
                        .frame
                        .orientation_of_yaw(door.teleport.rotation[2])
                        .unwrap_or(0),
                };
                results.push((
                    m,
                    e,
                    Ok(PlannedLink {
                        kind: LinkKind::Door,
                        from: door.door.clone(),
                        door_hex: Some(door.door_hex),
                        grid: door.grid.clone(),
                        steps: door.steps,
                        to: (dm, de as u8, hex, orientation),
                        to_entrance: town_partner.is_some(),
                    }),
                ));
            }
        }
    }
    // Stairs links. A stair's grids on one elevation are found by its
    // index; when both ends lie on the same elevation (a hub's ladder),
    // the grid of an end is the one nearest its landing.
    let grids_at = |m: usize, e: usize, s: usize, point: [f32; 3]| {
        let plan = &plans[m];
        let far = |g: &(usize, Vec<i32>, i32)| {
            g.1.iter()
                .filter_map(|h| plan.frame.hex_centre_tile(*h))
                .map(|t| {
                    let q = plan.frame.source_of_tile(t);
                    (q[0] - f64::from(point[0])).powi(2) + (q[1] - f64::from(point[1])).powi(2)
                })
                .fold(f64::INFINITY, f64::min)
        };
        plan.elevations[e]
            .stair_grids
            .iter()
            .filter(|g| g.0 == s)
            .min_by(|a, b| far(a).total_cmp(&far(b)))
            .cloned()
    };
    for (s, stair) in layer.stairs.iter().enumerate() {
        for i in 0..2 {
            let from = stair.ends[i];
            let to = stair.ends[1 - i];
            let (fm, fe) = (from.map, usize::from(from.elevation));
            let (tm, te) = (to.map, usize::from(to.elevation));
            let Some((_, grid, steps)) = grids_at(fm, fe, s, from.point) else {
                continue;
            };
            let skip = |reason: String| SkippedTeleport {
                door: format!("stairs {}", stair.label),
                reason,
            };
            let own: Vec<i32> = grids_at(tm, te, s, to.point)
                .map(|g| g.1)
                .unwrap_or_default();
            let landing = plans[tm]
                .frame
                .hex_of_source(f64::from(to.point[0]), f64::from(to.point[1]));
            let found = landing.and_then(|around| {
                arrival(tm, te)
                    .find(around, &own, to.point, &own)
                    .map(|hex| (hex, around))
            });
            results.push((
                fm,
                fe,
                match found {
                    Some((hex, around)) => Ok(PlannedLink {
                        kind: LinkKind::Stairs,
                        from: stair.label.clone(),
                        door_hex: None,
                        grid,
                        steps,
                        to: (tm, te as u8, hex, orientation_towards(around, hex)),
                        to_entrance: false,
                    }),
                    None => Err(skip(format!(
                        "no walkable hex for the arrival on {} elevation {te} within \
                         {RETURN_RADIUS} steps of its landing ({:.0}, {:.0}, {:.0}), 2 or more \
                         from its grids",
                        plans[tm].stem, to.point[0], to.point[1], to.point[2]
                    ))),
                },
            ));
        }
    }
    // Seams between the districts of a split source.
    let (seams, seam_notes) = seam_links(plans, &grids, &components)?;
    for (m, e, link) in seams {
        results.push((m, e, Ok(link)));
    }
    level_notes.extend(seam_notes);
    for (m, e, result) in results {
        match result {
            Ok(link) => {
                let (dm, de, hex, _) = link.to;
                let what = match link.kind {
                    LinkKind::Door => format!("arrival of {}", link.from),
                    LinkKind::Stairs => format!("arrival of stairs {}", link.from),
                    LinkKind::Seam => format!("arrival of seam {}", link.from),
                };
                plans[dm].elevations[usize::from(de)]
                    .arrivals
                    .push((hex, what));
                plans[m].elevations[e].links.push(link);
            }
            Err(skip) => plans[m].elevations[e].skipped.push(skip),
        }
    }
    for (m, note) in level_notes {
        plans[m].notes.push(note);
    }
    relocate_unlinked_exterior_critters(plans);
    Ok(())
}

/// On a whole-world multi-level exterior (`place_every_critter`), moves any
/// critter assigned to an exterior level that has no surviving stair, seam or
/// cross-map door link (and no incoming arrival) to the linked elevation
/// nearest its height, matching `assign_gameplay_levels` after stair pruning.
fn relocate_unlinked_exterior_critters(plans: &mut [MapPlan]) {
    for (m, plan) in plans.iter_mut().enumerate() {
        if !plan.input.options.place_every_critter
            || plan.elevations.len() <= 1
            || !plan.elevations.iter().any(|e| e.options.level.is_some())
        {
            continue;
        }
        let n = plan.elevations.len();
        let mut edges: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); n];
        let mut seeds: BTreeSet<usize> = BTreeSet::new();
        if plan.entrance_elevation < n {
            seeds.insert(plan.entrance_elevation);
        }
        for (e, elevation) in plan.elevations.iter().enumerate() {
            if !elevation.arrivals.is_empty() {
                seeds.insert(e);
            }
            for link in &elevation.links {
                let (dm, de, _, _) = link.to;
                let de = usize::from(de);
                if dm == m {
                    if de < n {
                        edges[e].insert(de);
                        edges[de].insert(e);
                    }
                } else {
                    seeds.insert(e);
                }
            }
        }
        let mut joined = BTreeSet::new();
        let mut stack: Vec<usize> = seeds.into_iter().collect();
        while let Some(cur) = stack.pop() {
            if joined.insert(cur) {
                for &next in &edges[cur] {
                    if !joined.contains(&next) {
                        stack.push(next);
                    }
                }
            }
        }
        if joined.is_empty() || joined.len() == n {
            continue;
        }
        let positions: BTreeMap<String, f32> = plan
            .input
            .cells
            .iter()
            .filter(|cell| !cell.is_interior())
            .flat_map(|cell| cell.references.iter())
            .map(|r| (r.form.to_string(), r.transform.position[2]))
            .collect();
        for (i, critter) in plan.input.critters.iter().enumerate() {
            let old = plan.critter_elevation[i];
            if joined.contains(&old) {
                continue;
            }
            let z = positions.get(&critter.reference).copied().or(critter.z);
            let target = match (z, plan.level_geometry.as_ref()) {
                (Some(z), Some(geom)) => joined
                    .iter()
                    .copied()
                    .min_by(|a, b| {
                        let gap = |e: usize| match geom.z_range(e) {
                            Some([lo, hi]) => (lo - z).max(z - hi).max(0.0),
                            None => f32::INFINITY,
                        };
                        gap(*a).total_cmp(&gap(*b)).then(a.cmp(b))
                    })
                    .unwrap_or(plan.entrance_elevation),
                _ => plan.entrance_elevation,
            };
            plan.critter_elevation[i] = target;
            plan.notes.push(format!(
                "level assignment: critter {} moved from unlinked elevation {old} to elevation \
                 {target}",
                critter.reference
            ));
        }
    }
}

/// Door links marked [`PlannedLink::to_entrance`] land on their target
/// map's entrance hex, once phase C has chosen it (on its entrance
/// elevation; elsewhere the arrival found before stays), and the target's
/// arrival list follows.
pub(crate) fn retarget_to_entrances(plans: &mut [MapPlan]) {
    let mut moves: Vec<(usize, usize, usize, i32)> = Vec::new();
    for (m, plan) in plans.iter().enumerate() {
        for (e, elevation) in plan.elevations.iter().enumerate() {
            for (k, link) in elevation.links.iter().enumerate() {
                let (dm, de, _, _) = link.to;
                if !link.to_entrance || usize::from(de) != plans[dm].entrance_elevation {
                    continue;
                }
                if let Some(hex) = plans[dm].entrance_hex() {
                    moves.push((m, e, k, hex));
                }
            }
        }
    }
    for (m, e, k, hex) in moves {
        let link = &mut plans[m].elevations[e].links[k];
        let (dm, de, old, facing) = link.to;
        link.to = (dm, de, hex, facing);
        let what = format!("arrival of {}", link.from);
        for arrival in &mut plans[dm].elevations[usize::from(de)].arrivals {
            if arrival.0 == old && arrival.1 == what {
                arrival.0 = hex;
            }
        }
    }
}

/// Hub maps: the fewest steps an arrival (an entrance, a link's or a
/// stair's landing) keeps from every exit grid of its elevation: not on
/// one, not beside one ([`crate::hub`] notes, "Arrivals").
pub const ARRIVAL_EXIT_CLEARANCE: u32 = 2;
/// Hub maps: the most of an arrival's free ground (per cent) the engine's
/// shortest way from it may reach sooner over an exit grid than around it
/// (the engine's paths do not avoid exit grids: an arrival behind a stair's
/// grids is walked back up the stair on its way anywhere).
pub const ARRIVAL_SHORTCUT_SHARE: usize = 5;
/// Hub maps: how far (steps) another arrival hex is sought.
pub const ARRIVAL_SEARCH: u32 = 12;

/// Prefix of the arrival check's lines that report a problem.
pub const ARRIVAL_PROBLEM: &str = "arrival check: problem:";

/// One exit patch of an elevation: its grid hexes, and where it leads
/// within the map (a stair: elevation and arrival hex) or `None` for a way
/// out (the town map, another map, a stub).
struct Patch {
    hexes: BTreeSet<i32>,
    within: Option<(usize, i32)>,
}

/// One elevation's facts for the arrival check.
struct ArrivalGround {
    walkable: Vec<bool>,
    locked: BTreeSet<i32>,
    patches: Vec<Patch>,
    /// Grid hex → patch index.
    grid: BTreeMap<i32, usize>,
    /// Steps to the nearest grid hex (capped at the clearance).
    clearance: Vec<u32>,
}

const FAR: u32 = u32::MAX;

/// Every hex within `radius` steps of `centre`, with its steps.
fn steps_around(centre: i32, radius: u32) -> BTreeMap<i32, u32> {
    let mut distance = BTreeMap::from([(centre, 0)]);
    let mut ring = vec![centre];
    for step in 1..=radius {
        let mut next = Vec::new();
        for h in ring {
            for n in crate::walk::neighbours(h) {
                if let std::collections::btree_map::Entry::Vacant(slot) = distance.entry(n) {
                    slot.insert(step);
                    next.push(n);
                }
            }
        }
        ring = next;
    }
    distance
}

impl ArrivalGround {
    fn new(plan: &MapPlan, m: usize, e: usize) -> Self {
        let elevation = &plan.elevations[e];
        let lock: BTreeSet<String> = plan
            .input
            .cells
            .iter()
            .flat_map(|c| c.references.iter())
            .filter(|r| r.lock.is_some())
            .map(|r| r.form.to_string())
            .collect();
        let locked: BTreeSet<i32> = elevation
            .placements
            .iter()
            .filter(|p| p.role == crate::Role::Door && lock.contains(&p.reference))
            .map(|p| p.hex)
            .collect();
        let mut patches: Vec<Patch> = Vec::new();
        for link in &elevation.links {
            let (dm, de, hex, _) = link.to;
            patches.push(Patch {
                hexes: link.grid.iter().copied().collect(),
                within: (dm == m).then_some((usize::from(de), hex)),
            });
        }
        for t in &elevation.town_exits {
            patches.push(Patch {
                hexes: t.grid.iter().copied().collect(),
                within: None,
            });
        }
        for x in &elevation.door_exits {
            patches.push(Patch {
                hexes: x.grid_hexes.iter().copied().collect(),
                within: None,
            });
        }
        patches.retain(|p| !p.hexes.is_empty());
        let mut grid = BTreeMap::new();
        for (k, p) in patches.iter().enumerate() {
            for &h in &p.hexes {
                grid.entry(h).or_insert(k);
            }
        }
        let mut clearance = vec![FAR; HEXES];
        let mut ring: Vec<i32> = grid.keys().copied().collect();
        for &h in &ring {
            clearance[h as usize] = 0;
        }
        for step in 1..=ARRIVAL_EXIT_CLEARANCE {
            let mut next = Vec::new();
            for h in ring {
                for n in crate::walk::neighbours(h) {
                    if clearance[n as usize] == FAR {
                        clearance[n as usize] = step;
                        next.push(n);
                    }
                }
            }
            ring = next;
        }
        ArrivalGround {
            walkable: elevation.walkable.clone(),
            locked,
            patches,
            grid,
            clearance,
        }
    }

    /// A walker may stand here: walkable, no grid, no locked door.
    fn free(&self, h: i32) -> bool {
        self.walkable[h as usize] && !self.grid.contains_key(&h) && !self.locked.contains(&h)
    }

    /// A walker's path may cross here (the engine walks over grids).
    fn crossable(&self, h: i32) -> bool {
        (self.walkable[h as usize] || self.grid.contains_key(&h)) && !self.locked.contains(&h)
    }

    /// Steps from `starts` over crossable ground, grids walked over as the
    /// engine's paths walk over them.
    fn steps(&self, starts: impl Iterator<Item = i32>) -> Vec<u32> {
        let mut distance = vec![FAR; HEXES];
        let mut queue = std::collections::VecDeque::new();
        for h in starts {
            if distance[h as usize] == FAR {
                distance[h as usize] = 0;
                queue.push_back(h);
            }
        }
        while let Some(x) = queue.pop_front() {
            for n in crate::walk::neighbours(x) {
                if distance[n as usize] == FAR && self.crossable(n) {
                    distance[n as usize] = distance[x as usize] + 1;
                    queue.push_back(n);
                }
            }
        }
        distance
    }

    /// The free ground reached from `h` without crossing a grid or a
    /// locked door, and the patches it touches.
    fn reach(&self, h: i32) -> (BTreeSet<i32>, BTreeSet<usize>) {
        let mut seen = BTreeSet::new();
        let mut touched = BTreeSet::new();
        if !self.free(h) {
            return (seen, touched);
        }
        seen.insert(h);
        let mut stack = vec![h];
        while let Some(x) = stack.pop() {
            for n in crate::walk::neighbours(x) {
                if let Some(&k) = self.grid.get(&n) {
                    touched.insert(k);
                } else if self.free(n) && seen.insert(n) {
                    stack.push(n);
                }
            }
        }
        (seen, touched)
    }

    /// The share (per cent) of the free ground reached from `h` (`own`)
    /// that the engine's shortest way from `h` reaches sooner over an exit
    /// grid than around it: a walk there would step on the grid and leave.
    fn shortcut_share(&self, h: i32, own: &BTreeSet<i32>) -> usize {
        if own.is_empty() {
            return 0;
        }
        let engine = self.steps(std::iter::once(h));
        let mut free = vec![FAR; HEXES];
        free[h as usize] = 0;
        let mut queue = std::collections::VecDeque::from([h]);
        while let Some(x) = queue.pop_front() {
            for n in crate::walk::neighbours(x) {
                if free[n as usize] == FAR && self.free(n) {
                    free[n as usize] = free[x as usize] + 1;
                    queue.push_back(n);
                }
            }
        }
        let over = own
            .iter()
            .filter(|&&x| engine[x as usize] < free[x as usize])
            .count();
        over * 100 / own.len()
    }
}

/// The arrival check's verdict on one hex: (no way out, the share of its
/// ground reached over a grid when above [`ARRIVAL_SHORTCUT_SHARE`],
/// clearance short of [`ARRIVAL_EXIT_CLEARANCE`]).
type ArrivalScore = (bool, usize, u32);

/// Whether a way out (the town map, another map, a stub) is reached from
/// `(e, h)` without crossing a locked door, taking the map's stairs.
fn way_out(grounds: &[ArrivalGround], e: usize, h: i32) -> bool {
    let mut seen: BTreeSet<(usize, i32)> = BTreeSet::from([(e, h)]);
    let mut todo = vec![(e, h)];
    while let Some((e, h)) = todo.pop() {
        let ground = &grounds[e];
        let (_, touched) = ground.reach(h);
        for k in touched {
            match ground.patches[k].within {
                None => return true,
                Some(next) => {
                    if next.0 < grounds.len() && seen.insert(next) {
                        todo.push(next);
                    }
                }
            }
        }
    }
    false
}

fn arrival_score(grounds: &[ArrivalGround], e: usize, h: i32) -> ArrivalScore {
    let ground = &grounds[e];
    let (own, _) = ground.reach(h);
    let share = ground.shortcut_share(h, &own);
    (
        !way_out(grounds, e, h),
        if share > ARRIVAL_SHORTCUT_SHARE {
            share
        } else {
            0
        },
        ARRIVAL_EXIT_CLEARANCE.saturating_sub(ground.clearance[h as usize]),
    )
}

/// Hub maps ([`crate::hub`] notes, "Arrivals"): every arrival (the
/// entrance, each link's and stair's landing) is checked, after the door
/// passages, for (1) a way out (a town-map grid, a link to another map, a
/// stub) reached without crossing a locked door, taking the map's stairs;
/// (2) at most [`ARRIVAL_SHORTCUT_SHARE`] per cent of the ground it
/// reaches lying sooner over an exit grid than around it; (3) at least
/// [`ARRIVAL_EXIT_CLEARANCE`] steps from every grid. One that fails is
/// moved to the free hex within [`ARRIVAL_SEARCH`] steps that fails least
/// (in that order), then nearest, then lowest; in its own walkable part
/// unless it has no way out. The links landing there follow, facing away
/// from the nearest grid. What cannot be mended is reported as a problem
/// (lines starting with [`ARRIVAL_PROBLEM`]). Other maps are untouched.
pub(crate) fn settle_hub_arrivals(plans: &mut [MapPlan]) {
    // (map, elevation, old hex, new hex, facing)
    let mut moves: Vec<(usize, usize, i32, i32, u8)> = Vec::new();
    let mut notes: Vec<(usize, Vec<String>)> = Vec::new();
    for (m, plan) in plans.iter().enumerate() {
        if plan.input.options.hub.is_none() {
            continue;
        }
        let grounds: Vec<ArrivalGround> = (0..plan.elevations.len())
            .map(|e| ArrivalGround::new(plan, m, e))
            .collect();
        let mut lines = Vec::new();
        for (e, ground) in grounds.iter().enumerate() {
            let mut arrivals: BTreeMap<i32, String> = BTreeMap::new();
            for (hex, what) in &plan.elevations[e].arrivals {
                arrivals.entry(*hex).or_insert_with(|| what.clone());
            }
            if e == plan.entrance_elevation
                && let Some(hex) = plan.entrance_hex()
            {
                arrivals.insert(hex, "the entrance".to_owned());
            }
            for (a, what) in arrivals {
                let now = arrival_score(&grounds, e, a);
                if now == (false, 0, 0) {
                    continue;
                }
                let (own, _) = ground.reach(a);
                let near = steps_around(a, ARRIVAL_SEARCH);
                let best = near
                    .iter()
                    .filter(|(h, _)| {
                        ground.free(**h)
                            && !on_border(**h)
                            && **h != 0
                            && (now.0 || own.contains(*h))
                    })
                    .map(|(h, steps)| (arrival_score(&grounds, e, *h), *steps, *h))
                    .min();
                let why = |s: ArrivalScore| {
                    let mut out = Vec::new();
                    if s.0 {
                        out.push("no way out without passing a locked door".to_owned());
                    }
                    if s.1 > 0 {
                        out.push(format!(
                            "{} % of its ground is reached sooner over an exit grid",
                            s.1
                        ));
                    }
                    if s.2 > 0 {
                        out.push(format!(
                            "{} steps from a grid",
                            ARRIVAL_EXIT_CLEARANCE - s.2
                        ));
                    }
                    out.join("; ")
                };
                match best {
                    Some((score, steps, h)) if score < now && h != a => {
                        let facing = (0..6u8)
                            .filter_map(|o| {
                                let n = HexGrid::neighbor(h, o).ok().flatten()?;
                                Some((std::cmp::Reverse(ground.clearance[n as usize]), o))
                            })
                            .min()
                            .map_or(0, |(_, o)| o);
                        moves.push((m, e, a, h, facing));
                        lines.push(format!(
                            "arrival check: elevation {e}: {what} moved from hex {a} to {h} \
                             ({steps} steps; it had {}){}",
                            why(now),
                            if score == (false, 0, 0) {
                                String::new()
                            } else {
                                format!("; still {}", why(score))
                            }
                        ));
                        if score.0 {
                            lines.push(format!(
                                "{ARRIVAL_PROBLEM} elevation {e}: {what} at hex {h}: {}",
                                why(score)
                            ));
                        }
                    }
                    _ => {
                        lines.push(format!(
                            "arrival check: elevation {e}: {what} kept at hex {a}: {}",
                            why(now)
                        ));
                        if now.0 {
                            lines.push(format!(
                                "{ARRIVAL_PROBLEM} elevation {e}: {what} at hex {a}: {}",
                                why(now)
                            ));
                        }
                    }
                }
            }
        }
        notes.push((m, lines));
    }
    for (m, lines) in notes {
        plans[m].notes.extend(lines);
    }
    // All at once: an arrival moved onto another's old hex is not moved
    // again.
    let moved: BTreeMap<(usize, usize, i32), (i32, u8)> = moves
        .iter()
        .map(|&(m, e, old, new, facing)| ((m, e, old), (new, facing)))
        .collect();
    for plan in plans.iter_mut() {
        for elevation in &mut plan.elevations {
            for link in &mut elevation.links {
                if let Some(&(new, facing)) =
                    moved.get(&(link.to.0, usize::from(link.to.1), link.to.2))
                {
                    link.to.2 = new;
                    link.to.3 = facing;
                }
            }
        }
    }
    for (m, plan) in plans.iter_mut().enumerate() {
        let entrance_elevation = plan.entrance_elevation;
        for (e, elevation) in plan.elevations.iter_mut().enumerate() {
            for arrival in &mut elevation.arrivals {
                if let Some(&(new, _)) = moved.get(&(m, e, arrival.0)) {
                    arrival.0 = new;
                }
            }
            if e == entrance_elevation
                && let Some(entrance) = elevation.entrance.as_mut()
                && let Some(&(new, _)) = moved.get(&(m, e, entrance.hex))
            {
                entrance.hex = new;
            }
        }
    }
}

/// The town-map exits of a hub map ([`crate::hub`] notes, "Exits"): the
/// door grids of its doors that open the town map; on the entrance
/// elevation, the landing grids of each crossing patch and of each portal
/// without a door placement here (turned towards the window centre). What
/// finds no walkable hex is noted on the elevation as a skipped teleport.
fn town_exits(plan: &mut MapPlan) {
    use crate::hub::TownExitKind;
    let Some(hub) = plan.input.options.hub.as_ref() else {
        if plan.input.options.world_exit {
            world_exit(plan);
        }
        return;
    };
    let reach = plan.input.options.door_reach.max(2);
    let portal = |reference: &str| hub.portals.iter().any(|p| p.reference == reference);
    for elevation in &mut plan.elevations {
        let town: Vec<PlannedTown> = elevation
            .doors
            .iter()
            .filter(|d| d.kind == DoorKind::Town)
            .map(|d| PlannedTown {
                kind: if portal(&d.door) || !hub.town_cells.contains(&d.cell.form.to_string()) {
                    TownExitKind::Portal
                } else {
                    TownExitKind::Door
                },
                from: d.door.clone(),
                door_hex: Some(d.door_hex),
                grid: d.grid.clone(),
                world: false,
            })
            .collect();
        elevation.town_exits = town;
    }
    let e = plan.entrance_elevation;
    let centre = plan.window_centre;
    let toward_centre = [centre[0] as f32, centre[1] as f32, 0.0];
    let mut wanted: Vec<(TownExitKind, String, [f32; 3], [f32; 3])> = hub
        .patches
        .iter()
        .map(|p| (TownExitKind::Crossing, p.label.clone(), p.point, p.toward))
        .collect();
    for p in &hub.portals {
        let placed = plan.elevations.iter().any(|el| {
            el.placements
                .iter()
                .any(|q| q.role == crate::Role::Door && q.reference == p.reference)
        });
        if !placed {
            wanted.push((
                TownExitKind::Portal,
                p.reference.clone(),
                p.point,
                toward_centre,
            ));
        } else if !plan
            .elevations
            .iter()
            .any(|el| el.town_exits.iter().any(|t| t.from == p.reference))
        {
            plan.elevations[e].skipped.push(SkippedTeleport {
                door: p.reference.clone(),
                reason: "a way out of the hub: no walkable hex in front of its door for a \
                         town-map exit"
                    .into(),
            });
        }
    }
    // A hub interior whose doors out all stand off its walkable ground (a
    // wreck's partial navmesh) would be a trap: it gets a town-map exit at
    // its entrance instead.
    let none_out = plan.elevations.iter().all(|el| el.town_exits.is_empty());
    // A door link to another map of the layer is a way out too.
    let no_links = plan
        .elevations
        .iter()
        .all(|el| el.doors.iter().all(|d| d.kind != DoorKind::Link));
    // Where the entrance is sought: its hex when chosen, else the walkable
    // hex of the entrance elevation nearest the point it is sought near.
    let source_of = |h: i32| {
        plan.frame
            .hex_centre_tile(h)
            .map(|t| plan.frame.source_of_tile(t))
    };
    let at_entrance = plan.entrance_hex().and_then(source_of).or_else(|| {
        let p = plan
            .entrance_near
            .map(|(p, _)| p)
            .or(plan.exterior_entrance)?;
        plan.elevations[e]
            .walkable
            .iter()
            .enumerate()
            .filter(|(_, w)| **w)
            .filter_map(|(h, _)| source_of(h as i32))
            .min_by(|a, b| {
                let d = |q: &[f64; 2]| (q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2);
                d(a).total_cmp(&d(b))
            })
    });
    // A pocket with no exit at all (a plaza vignette, whose doors and
    // way out stand outside it), or an interior with no door out and no
    // door link (its doors all lead to rooms the layer does not build),
    // gets one too: no map is a trap.
    if none_out
        && (hub.pocket.is_some() || !hub.town_doors.is_empty() || no_links)
        && let Some(p) = at_entrance
    {
        wanted.push((
            TownExitKind::Door,
            "entrance".to_owned(),
            [p[0] as f32, p[1] as f32, 0.0],
            toward_centre,
        ));
    }
    let entrance = plan.entrance_hex();
    for (kind, from, point, toward) in wanted {
        let elevation = &plan.elevations[e];
        let mut exclude = elevation.candidate_grids();
        // The entrance's fallback exit keeps off the arrival hex and its
        // ring: the traveller arrives beside it, not on it.
        if from == "entrance"
            && let Some(h) = entrance
        {
            exclude.insert(h);
            exclude.extend(crate::walk::neighbours(h));
        }
        let found = landing_grids(
            &plan.frame,
            &elevation.walkable,
            point,
            toward,
            &exclude,
            reach,
        );
        let elevation = &mut plan.elevations[e];
        match found {
            Some((grid, _)) => elevation.town_exits.push(PlannedTown {
                kind,
                from,
                door_hex: None,
                grid,
                world: false,
            }),
            None => elevation.skipped.push(SkippedTeleport {
                door: match kind {
                    TownExitKind::Crossing => format!("crossing {from}"),
                    _ => from,
                },
                reason: format!(
                    "no walkable hex for a town-map exit within {reach} steps of ({:.0}, {:.0}, \
                     {:.0})",
                    point[0], point[1], point[2]
                ),
            }),
        }
    }
}

/// A whole-world layer's map ([`crate::BuildOptions::world_exit`]): one
/// town-map exit on its entrance elevation, beside its entrance (its hex
/// when chosen, else the walkable hex nearest the point it is sought near),
/// off the entrance and its ring; a map with no walkable hex there gets
/// none and says so.
fn world_exit(plan: &mut MapPlan) {
    use crate::hub::TownExitKind;
    let reach = plan.input.options.door_reach.max(2);
    let e = usize::from(plan.entrance_elevation as u8).min(plan.elevations.len().saturating_sub(1));
    if plan.elevations.is_empty() {
        return;
    }
    if plan.input.options.world_exit_barred {
        plan.elevations[e].skipped.push(SkippedTeleport {
            door: "world map exit".into(),
            reason: "the source lets nobody fast travel from this worldspace".into(),
        });
        return;
    }
    let source_of = |h: i32| {
        plan.frame
            .hex_centre_tile(h)
            .map(|t| plan.frame.source_of_tile(t))
    };
    let at = plan.entrance_hex().and_then(source_of).or_else(|| {
        let p = plan
            .entrance_near
            .map(|(p, _)| p)
            .or(plan.exterior_entrance)?;
        plan.elevations[e]
            .walkable
            .iter()
            .enumerate()
            .filter(|(_, w)| **w)
            .filter_map(|(h, _)| source_of(h as i32))
            .min_by(|a, b| {
                let d = |q: &[f64; 2]| (q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2);
                d(a).total_cmp(&d(b))
            })
    });
    let Some(p) = at else {
        plan.elevations[e].skipped.push(SkippedTeleport {
            door: "world map exit".into(),
            reason: "no entrance point to put a town-map exit beside".into(),
        });
        return;
    };
    let point = [p[0] as f32, p[1] as f32, 0.0];
    let elevation = &plan.elevations[e];
    let mut exclude = elevation.candidate_grids();
    if let Some(h) = plan.entrance_hex() {
        exclude.insert(h);
        exclude.extend(crate::walk::neighbours(h));
    }
    let found = non_splitting_world_exit(&plan.frame, &elevation.walkable, point, &exclude, reach);
    let elevation = &mut plan.elevations[e];
    match found {
        Some((grid, _)) => elevation.town_exits.push(PlannedTown {
            kind: TownExitKind::Door,
            from: "world map exit".to_owned(),
            door_hex: None,
            grid,
            world: true,
        }),
        None => elevation.skipped.push(SkippedTeleport {
            door: "world map exit".into(),
            reason: format!(
                "no walkable hex for a town-map exit within {reach} steps of ({:.0}, {:.0})",
                point[0], point[1]
            ),
        }),
    }
}

/// World-map exit grids beside `point` that never seal off a narrow corridor:
/// takes [`landing_grids`] unchanged when its cluster does not split `ground`
/// ([`exits::splits`]), else shrinks to the nearest single non-splitting hex of
/// that cluster, else searches rings `2..=reach` for the nearest non-splitting
/// usable hex (falling back to the cluster's single nearest hex only if every
/// candidate splits).
fn non_splitting_world_exit(
    frame: &Frame,
    ground: &[bool],
    point: [f32; 3],
    exclude: &BTreeSet<i32>,
    reach: i32,
) -> Option<(Vec<i32>, i32)> {
    let (grid, steps) = landing_grids(frame, ground, point, point, exclude, reach)?;
    if grid.len() <= 1 || !exits::splits(ground, &grid) {
        return Some((grid, steps));
    }
    let at = frame.tile_of_source(f64::from(point[0]), f64::from(point[1]));
    let distance = |hex: i32| {
        frame
            .hex_centre_tile(hex)
            .map_or(f64::INFINITY, |c| (c[0] - at[0]).hypot(c[1] - at[1]))
    };
    let mut ordered = grid.clone();
    ordered.sort_by(|a, b| distance(*a).total_cmp(&distance(*b)).then(a.cmp(b)));
    if let Some(&hex) = ordered.iter().find(|&&h| !exits::splits(ground, &[h])) {
        return Some((vec![hex], steps));
    }
    if let Some(centre) = frame.hex_of_tile(at) {
        for r in 2..=reach {
            let mut ring: Vec<i32> = hexes_around(centre, r, true)
                .into_iter()
                .filter(|&h| {
                    ground.get(h as usize).copied().unwrap_or(false)
                        && !exclude.contains(&h)
                        && !on_border(h)
                        && !exits::splits(ground, &[h])
                })
                .collect();
            ring.sort_by(|a, b| distance(*a).total_cmp(&distance(*b)).then(a.cmp(b)));
            if let Some(&hex) = ring.first() {
                return Some((vec![hex], r));
            }
        }
    }
    Some((vec![ordered[0]], steps))
}

/// The grid of a world-map exit beside an arrival hex `entrance` (as
/// [`world_exit`] places it once the entrance is chosen): the landing grids
/// around the entrance, off it, its ring and `exclude`, kept to the
/// entrance's own walkable component so that the exit is reached from
/// where the traveller arrives, and never splitting a narrow corridor. `None`
/// when no such hex lies within `reach` steps.
pub(crate) fn world_exit_beside(
    frame: &Frame,
    walkable: &[bool],
    entrance: i32,
    exclude: &BTreeSet<i32>,
    reach: i32,
) -> Option<Vec<i32>> {
    let comps = islands::components(|h| walkable[h as usize]);
    let own = comps.of(entrance)?;
    let ground: Vec<bool> = (0..HEXES as i32)
        .map(|h| comps.of(h) == Some(own))
        .collect();
    let mut exclude = exclude.clone();
    exclude.insert(entrance);
    exclude.extend(crate::walk::neighbours(entrance));
    let p = frame
        .hex_centre_tile(entrance)
        .map(|t| frame.source_of_tile(t))?;
    let point = [p[0] as f32, p[1] as f32, 0.0];
    non_splitting_world_exit(frame, &ground, point, &exclude, reach).map(|(grid, _)| grid)
}

/// After `plan::reconnect` moved a whole-world exterior's arrival on
/// elevation `e` to another walkable component, its world-map exit (put
/// beside the old arrival in phase B) is put again beside the new one
/// ([`world_exit_beside`], off every other grid and arrival hex of the
/// elevation). `Ok(Some(grid))`: moved; `Ok(None)`: the map has no
/// world-map exit; `Err(why)`: it stays where it was.
pub(crate) fn follow_world_exit(plan: &mut MapPlan, e: usize) -> Result<Option<Vec<i32>>, String> {
    let Some(elevation) = plan.elevations.get(e) else {
        return Err(format!("no elevation {e}"));
    };
    let Some(i) = elevation.town_exits.iter().position(|t| t.world) else {
        return match plan
            .elevations
            .iter()
            .position(|el| el.town_exits.iter().any(|t| t.world))
        {
            Some(o) => Err(format!(
                "it stands on elevation {o}, not on the arrival's elevation {e}"
            )),
            None => Ok(None),
        };
    };
    let Some(entrance) = elevation.entrance.map(|r| r.hex) else {
        return Err("the elevation has no entrance".into());
    };
    // Every other grid and arrival of the elevation: what `world_exit`
    // kept off, and what phase B has put down since.
    let mut exclude: BTreeSet<i32> = elevation
        .doors
        .iter()
        .flat_map(|d| d.grid.iter().copied())
        .chain(
            elevation
                .stair_grids
                .iter()
                .flat_map(|s| s.1.iter().copied()),
        )
        .chain(elevation.seam_grids.iter().map(|(hex, _)| *hex))
        .chain(
            elevation
                .town_exits
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .flat_map(|(_, t)| t.grid.iter().copied()),
        )
        .chain(
            elevation
                .door_exits
                .iter()
                .flat_map(|x| x.grid_hexes.iter().copied()),
        )
        .chain(elevation.links.iter().flat_map(|l| l.grid.iter().copied()))
        .collect();
    exclude.extend(elevation.arrival_hexes());
    let reach = plan.input.options.door_reach.max(2);
    match world_exit_beside(&plan.frame, &elevation.walkable, entrance, &exclude, reach) {
        Some(grid) => {
            plan.elevations[e].town_exits[i].grid = grid.clone();
            Ok(Some(grid))
        }
        None => Err(format!(
            "no walkable hex of the new arrival's component within {reach} steps of hex \
             {entrance}"
        )),
    }
}

/// The seam links of every district map (crate::districts notes): per
/// crossing, the arrival on the same elevation of the other district,
/// checked to lead back. On whole-world layers (`bridge_link_islands`),
/// narrow corridors retry without the 2-step `keep_off` exclusion, and
/// uncrossable dead-end slivers along a cut are dropped with a report note
/// rather than aborting the layer.
#[allow(clippy::type_complexity)]
fn seam_links(
    plans: &[MapPlan],
    grids: &BTreeMap<(usize, usize), BTreeSet<i32>>,
    components: &BTreeMap<(usize, usize), Components>,
) -> Result<(Vec<(usize, usize, PlannedLink)>, Vec<(usize, String)>), crate::BuildError> {
    let error = crate::BuildError::Input;
    let mut districts: BTreeMap<(&str, usize), usize> = BTreeMap::new();
    for (m, plan) in plans.iter().enumerate() {
        if let Some(d) = &plan.district {
            let key = (d.build.split.name.as_str(), d.build.index);
            if let Some(other) = districts.insert(key, m) {
                return Err(error(format!(
                    "maps {} and {} are both district {} of {}",
                    plans[other].input.map_name, plan.input.map_name, key.1, key.0
                )));
            }
        }
    }
    // Every district of one split shares its regions.
    for plan in plans {
        let Some(d) = &plan.district else { continue };
        for other in plans.iter().filter_map(|p| p.district.as_ref()) {
            if other.build.split.name == d.build.split.name && other.build.split != d.build.split {
                return Err(error(format!(
                    "the districts of {} disagree on the split's regions or margin",
                    d.build.split.name
                )));
            }
        }
    }
    let mut out = Vec::new();
    let mut notes = Vec::new();
    for (m, plan) in plans.iter().enumerate() {
        let Some(d) = &plan.district else { continue };
        let sliver_tolerant = plan.input.options.bridge_link_islands;
        for (e, elevation) in plan.elevations.iter().enumerate() {
            if elevation.seam_grids.is_empty() {
                continue;
            }
            for (to, chunks) in crate::districts::crossings(&elevation.seam_grids) {
                let Some(&dm) = districts.get(&(d.build.split.name.as_str(), to)) else {
                    return Err(error(format!(
                        "map {} elevation {e}: walkable ground crosses into district {to} of {}, \
                         which is not a map of the layer",
                        plan.input.map_name, d.build.split.name
                    )));
                };
                let target = &plans[dm];
                if e >= target.elevations.len() {
                    return Err(error(format!(
                        "map {} elevation {e}: walkable ground crosses into district {to} \
                         ({}), which has no elevation {e}; give every district the same levels",
                        plan.input.map_name, target.input.map_name
                    )));
                }
                let seams_there: Vec<i32> = target.elevations[e]
                    .seam_grids
                    .iter()
                    .map(|(h, _)| *h)
                    .collect();
                let arrival = Arrival {
                    frame: &target.frame,
                    walkable: &target.elevations[e].walkable,
                    components: &components[&(dm, e)],
                    grids: &grids[&(dm, e)],
                    in_view: false,
                };
                for chunk in chunks {
                    let points: Vec<[f64; 2]> = chunk
                        .iter()
                        .filter_map(|h| crate::districts::hex_source(&plan.frame, *h))
                        .collect();
                    let n = points.len().max(1) as f64;
                    let centre = points
                        .iter()
                        .fold([0.0, 0.0], |a, p| [a[0] + p[0] / n, a[1] + p[1] / n]);
                    let label = format!(
                        "{} {}-{to} elevation {e} hex {}",
                        d.build.split.name, d.build.index, chunk[0]
                    );
                    let around = target.frame.hex_of_source(centre[0], centre[1]);
                    let keep_off: Vec<i32> = match around {
                        Some(a) => seams_there
                            .iter()
                            .copied()
                            .filter(|h| {
                                HexGrid::lattice_distance(a, *h)
                                    .is_ok_and(|s| s <= RETURN_RADIUS + 2)
                            })
                            .collect(),
                        None => Vec::new(),
                    };
                    let target_point = [centre[0] as f32, centre[1] as f32, 0.0];
                    let found = around.and_then(|a| {
                        arrival
                            .find(a, &keep_off, target_point, &[])
                            .or_else(|| {
                                sliver_tolerant
                                    .then(|| arrival.find(a, &[], target_point, &[]))
                                    .flatten()
                            })
                            .map(|h| (a, h))
                    });
                    let Some((around, hex)) = found else {
                        if sliver_tolerant {
                            notes.push((
                                m,
                                format!(
                                    "seam {label}: dropped dead-end sliver (no safe walkable hex \
                                     on {} within {RETURN_RADIUS} steps)",
                                    target.input.map_name
                                ),
                            ));
                            continue;
                        }
                        return Err(error(format!(
                            "seam {label} of map {}: no safe walkable hex on {} within \
                             {RETURN_RADIUS} steps of the crossing; the crossing would be one way",
                            plan.input.map_name, target.input.map_name
                        )));
                    };
                    out.push((
                        m,
                        e,
                        PlannedLink {
                            kind: LinkKind::Seam,
                            from: label,
                            door_hex: None,
                            grid: chunk,
                            steps: 0,
                            to: (dm, e as u8, hex, orientation_towards(around, hex)),
                            to_entrance: false,
                        },
                    ));
                }
            }
        }
    }
    // Every crossing leads back: a seam of the destination leads to this
    // map near the arrival. On sliver-tolerant whole-world splits, prune any
    // one-way sliver crossings iteratively so every kept seam returns.
    loop {
        let mut keep = Vec::with_capacity(out.len());
        let mut dropped_any = false;
        for (i, (m, e, link)) in out.iter().enumerate() {
            let (dm, de, hex, _) = link.to;
            let back = out.iter().any(|(bm, be, b)| {
                *bm == dm
                    && *be == usize::from(de)
                    && b.to.0 == *m
                    && b.grid.iter().any(|g| {
                        HexGrid::lattice_distance(*g, hex)
                            .is_ok_and(|s| s <= crate::districts::SEAM_RETURN_REACH)
                    })
            });
            if back {
                keep.push(i);
            } else if plans[*m].input.options.bridge_link_islands {
                dropped_any = true;
                notes.push((
                    *m,
                    format!(
                        "seam {} (elevation {e}): dropped one-way sliver (arrival hex {hex} on {} \
                         has no return seam within {} steps)",
                        link.from,
                        plans[dm].input.map_name,
                        crate::districts::SEAM_RETURN_REACH
                    ),
                ));
            } else {
                return Err(error(format!(
                    "seam {} of map {} elevation {e} is one way: it arrives on hex {hex} of {} \
                     and no seam there leads back within {} steps",
                    link.from,
                    plans[*m].input.map_name,
                    plans[dm].input.map_name,
                    crate::districts::SEAM_RETURN_REACH
                )));
            }
        }
        if !dropped_any {
            break;
        }
        let mut kept = Vec::with_capacity(keep.len());
        let mut iter = keep.into_iter().peekable();
        for (i, item) in out.into_iter().enumerate() {
            if iter.peek() == Some(&i) {
                iter.next();
                kept.push(item);
            }
        }
        out = kept;
    }
    Ok((out, notes))
}

/// Check the stairs' ends against the maps (indices, elevations).
pub(crate) fn validate_stairs(
    stairs: &[StairLink],
    maps: &[crate::MapInput],
) -> Result<(), crate::BuildError> {
    for stair in stairs {
        for end in &stair.ends {
            let Some(map) = maps.get(end.map) else {
                return Err(crate::BuildError::Input(format!(
                    "stairs {} name map {}; the layer has {}",
                    stair.label,
                    end.map,
                    maps.len()
                )));
            };
            if usize::from(end.elevation) >= map.elevations.len()
                || !end.point.iter().all(|v| v.is_finite())
            {
                return Err(crate::BuildError::Input(format!(
                    "stairs {} name elevation {} of map {} (it has {}) or a point that is not \
                     finite",
                    stair.label,
                    end.elevation,
                    map.map_name,
                    map.elevations.len()
                )));
            }
        }
        // One elevation to itself is a ladder up to a perch, which only a
        // hub pocket takes (the converter's join rule, contracts 12.6).
        if stair.ends[0].map == stair.ends[1].map
            && stair.ends[0].elevation == stair.ends[1].elevation
            && maps[stair.ends[0].map].options.hub.is_none()
        {
            return Err(crate::BuildError::Input(format!(
                "stairs {} join an elevation to itself",
                stair.label
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> Frame {
        let projection = foundry_render::Projection::new(&foundry_render::Calibration::default())
            .expect("projection");
        let window = mir::MapWindow::from_center([1300.0, 1300.0], projection.tile_units());
        Frame::new(&window, &projection).expect("frame")
    }

    #[test]
    fn an_arrival_never_takes_a_pocket_no_exit_grid_touches_over_ground_one_does() {
        let frame = frame();
        // The largest component, a pocket round the landing that no exit
        // grid touches, and a smaller strip six columns away holding a grid.
        let mut walkable = vec![false; HEXES];
        for row in 95..106 {
            for column in 98..103 {
                walkable[row * 200 + column] = true;
            }
        }
        for row in 98..105 {
            walkable[row * 200 + 108] = true;
        }
        let around = 100 * 200 + 100;
        let grid = 98 * 200 + 108;
        let components = islands::components(|h| walkable[h as usize]);
        assert_eq!(components.of(around), Some(0));
        let target = {
            let p = frame.source_of_tile(frame.hex_centre_tile(around).expect("centre"));
            [p[0] as f32, p[1] as f32, 0.0]
        };
        let with = |grids: &BTreeSet<i32>, in_view: bool| {
            Arrival {
                frame: &frame,
                walkable: &walkable,
                components: &components,
                grids,
                in_view,
            }
            .find(around, &[], target, &[])
            .expect("an arrival")
        };
        let grids = BTreeSet::from([grid]);
        for in_view in [false, true] {
            let hex = with(&grids, in_view);
            assert_eq!(components.of(hex), components.of(grid), "{hex}");
        }
        // With no grid on the elevation, nothing tells the components apart:
        // the landing's own hex, as before.
        assert_eq!(with(&BTreeSet::new(), false), around);
        // A grid touching the pocket: it is live, and nearest.
        let grids = BTreeSet::from([grid, 94 * 200 + 100]);
        assert_eq!(with(&grids, false), around);
    }

    #[test]
    fn with_arrivals_in_view_an_arrival_leaves_the_outer_band_for_the_border() {
        let frame = frame();
        // A corridor from row 20 (outside the border) down column 100 to
        // row 70 (inside it), the partner door at its top.
        let mut walkable = vec![false; HEXES];
        for row in 15..70 {
            for column in 99..102 {
                walkable[row * 200 + column] = true;
            }
        }
        let door = 20 * 200 + 100;
        let components = islands::components(|h| walkable[h as usize]);
        let grids = BTreeSet::new();
        let target = {
            let p = frame.source_of_tile(frame.hex_centre_tile(door).expect("centre"));
            [p[0] as f32, p[1] as f32, 0.0]
        };
        let arrival = |in_view: bool| Arrival {
            frame: &frame,
            walkable: &walkable,
            components: &components,
            grids: &grids,
            in_view,
        };
        let before = arrival(false)
            .find(door, &[door], target, &[])
            .expect("an arrival");
        assert!(!crate::plan::inside_view_border(before));
        assert!(HexGrid::lattice_distance(before, door).unwrap() <= RETURN_RADIUS);
        let after = arrival(true)
            .find(door, &[door], target, &[])
            .expect("an arrival");
        assert!(crate::plan::inside_view_border(after), "{after}");
        assert!(walkable[after as usize]);
        // Nearest the door among the hexes inside: by the border's first row.
        assert!(
            after / 200 <= crate::plan::VIEW_BORDER_ROWS.0 + 2,
            "{after}"
        );
    }

    #[test]
    fn world_exit_beside_shrinks_when_cluster_splits_a_narrow_room() {
        let frame = frame();
        let entrance = 100 * 200 + 100;

        // Open ground around entrance: multi-hex cluster does not split and is kept.
        let mut open = vec![false; HEXES];
        for row in 94..=106 {
            for col in 94..=106 {
                open[row * 200 + col] = true;
            }
        }
        let open_grid = world_exit_beside(&frame, &open, entrance, &BTreeSet::new(), 8)
            .expect("open world exit");
        assert!(
            open_grid.len() >= 2,
            "open exterior keeps multi-hex world-map exit: {open_grid:?}"
        );
        assert!(!exits::splits(&open, &open_grid));

        // Narrow 3-column corridor (cols 98..=100) from row 96..=102 where the
        // 3-hex cluster [19700, 19898, 19899] spans wall-to-wall and splits
        // the north end (row 96) from entrance (row 100).
        let mut narrow = vec![false; HEXES];
        for row in 96..=102 {
            for col in 98..=100 {
                narrow[row * 200 + col] = true;
            }
        }
        // Confirm the raw 3-hex cluster would indeed split the corridor.
        assert!(exits::splits(&narrow, &[19700, 19898, 19899]));
        let grid = world_exit_beside(&frame, &narrow, entrance, &BTreeSet::new(), 8)
            .expect("narrow world exit");
        assert_eq!(
            grid.len(),
            1,
            "splitting cluster must shrink to 1 hex: {grid:?}"
        );
        assert!(
            !exits::splits(&narrow, &grid),
            "shrunk world-map exit must not split the corridor: {grid:?}"
        );
        // Walking from entrance (20100) to north end (19299) without stepping on grid[0] stays connected.
        let reached =
            crate::walk::reachable(entrance, |h| narrow[h as usize] && !grid.contains(&h));
        assert!(
            reached[96 * 200 + 99],
            "north end of corridor must remain reachable around {grid:?}"
        );
    }
}
