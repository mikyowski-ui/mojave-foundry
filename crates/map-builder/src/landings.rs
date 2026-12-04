//! Stair landings joined to their floor (Target B, crate notes "Stair
//! landings").
//!
//! A painted elevation lays a wall blocker on every hex its walls cover. At
//! the top or the foot of a flight of stairs the walls of the stairwell
//! often cover the mouth onto the floor, so the hexes the landing's exit
//! grids take become an island of a few hexes the floor never reaches: the
//! stair is written and works from below, but nobody on the floor can walk
//! to it. [`join_landings`] gives each such landing a way out: of the
//! hexes the navmesh covers under the tolerance rule with nothing blocked
//! (the ground itself, [`crate::walk::NavmeshCoverage::Tolerance`]), those
//! only a painted wall keeps from walking (no blocking object, no furniture
//! footprint, none of the slicer's blocked hexes, no door, on the grid,
//! owned by the district) may open, at most [`LANDING_PASSAGE_MAX`] of them,
//! along the fewest such hexes from the landing's component to the largest
//! component of the elevation, for a landing component of at most
//! [`crate::links::DEAD_END_HEXES`] hexes (a landing pocket, not a room).
//! A landing already on the largest component, a larger one, or one no
//! such way joins, is left as it is (the last is noted).

use std::collections::{BTreeMap, BTreeSet};

use crate::islands::{self, on_border};
use crate::walk::{self, NavmeshCoverage, Verdict, neighbours};
use crate::{LinkKind, Role};

/// The most hexes opened to join one landing to its floor.
pub const LANDING_PASSAGE_MAX: usize = 4;

/// What [`join_landings`] did for one stair end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LandingJoin {
    pub elevation: usize,
    /// The stair's label.
    pub stair: String,
    /// The landing component's size before.
    pub size: usize,
    /// The hexes opened (ascending); empty when no way was found.
    pub opened: Vec<i32>,
}

impl LandingJoin {
    /// The map note.
    pub fn line(&self) -> String {
        if self.opened.is_empty() {
            format!(
                "elevation {}: the landing of stairs {} ({} walkable hexes) stays apart from the \
                 floor: no way of at most {LANDING_PASSAGE_MAX} hexes over navmesh ground that \
                 only painted walls block",
                self.elevation, self.stair, self.size
            )
        } else {
            format!(
                "elevation {}: the landing of stairs {} ({} walkable hexes) joined to the floor \
                 through {} painted wall hexes {:?}",
                self.elevation,
                self.stair,
                self.size,
                self.opened.len(),
                self.opened
            )
        }
    }
}

/// The module notes, over every painted elevation of `plan`. Returns what
/// was done per stair end that stood apart.
/// `m` is the plan's map index: a stair whose other end is on this map's
/// own elevation (a hub's ladder between two parts of one floor) is left to
/// itself.
pub(crate) fn join_landings(plan: &mut crate::plan::MapPlan, m: usize) -> Vec<LandingJoin> {
    let mut out = Vec::new();
    for e in 0..plan.elevations.len() {
        if plan.elevations[e].input.backdrop.is_none() {
            continue;
        }
        let mut stairs: Vec<(String, Vec<i32>)> = plan.elevations[e]
            .links
            .iter()
            .filter(|l| l.kind == LinkKind::Stairs && (l.to.0, usize::from(l.to.1)) != (m, e))
            .map(|l| (l.from.clone(), l.grid.clone()))
            .collect();
        stairs.sort();
        stairs.dedup();
        if stairs.is_empty() {
            continue;
        }
        let ground = {
            let elevation = &plan.elevations[e];
            let loose = crate::BuildOptions {
                navmesh_coverage: NavmeshCoverage::Tolerance,
                ..elevation.options.clone()
            };
            walk::verdicts(
                &plan.frame,
                elevation.input.sampler,
                plan.input.cells,
                &[],
                &loose,
            )
            .0
        };
        let elevation = &mut plan.elevations[e];
        let blocking: BTreeSet<i32> = elevation
            .placements
            .iter()
            .filter(|p| p.role == Role::Door || crate::plan::effective_blocking(p.role, p.blocking))
            .map(|p| p.hex)
            .collect();
        let slicer: BTreeSet<i32> = elevation.input.blocked_hexes.iter().copied().collect();
        let mut walls: BTreeSet<i32> = elevation.wall_hexes.iter().copied().collect();
        let mut changed = false;
        for (stair, grid) in stairs {
            let comps = islands::components(|h| elevation.walkable[h as usize]);
            let Some(island) = grid.iter().find_map(|h| comps.of(*h)) else {
                continue;
            };
            // A landing pocket, not a room of its own.
            if island == 0 || comps.sizes()[island] > crate::links::DEAD_END_HEXES {
                continue;
            }
            let owned = |h: i32| elevation.owned.as_ref().is_none_or(|o| o[h as usize]);
            let openable = |h: i32| {
                !elevation.walkable[h as usize]
                    && walls.contains(&h)
                    && ground[h as usize] == Verdict::Walkable
                    && !blocking.contains(&h)
                    && !elevation.footprints.hexes.contains(&h)
                    && !slicer.contains(&h)
                    && !elevation.door_hexes.contains(&h)
                    && !on_border(h)
                    && owned(h)
            };
            // Breadth first from the island over openable hexes, layer by
            // layer in hex order, to the first hex of the largest component.
            let mut parent: BTreeMap<i32, i32> = BTreeMap::new();
            let mut frontier: Vec<i32> = comps.members(island).collect();
            for h in &frontier {
                parent.insert(*h, *h);
            }
            let mut reached: Option<i32> = None;
            for _ in 0..=LANDING_PASSAGE_MAX {
                let mut next = Vec::new();
                for &h in &frontier {
                    for n in neighbours(h) {
                        if parent.contains_key(&n) {
                            continue;
                        }
                        if comps.of(n) == Some(0) {
                            if reached.is_none_or(|r| n < r) {
                                reached = Some(n);
                                parent.insert(n, h);
                            }
                        } else if openable(n) {
                            parent.insert(n, h);
                            next.push(n);
                        }
                    }
                }
                if reached.is_some() {
                    break;
                }
                next.sort_unstable();
                next.dedup();
                if next.is_empty() {
                    break;
                }
                frontier = next;
            }
            let mut opened = Vec::new();
            if let Some(end) = reached {
                let mut at = parent[&end];
                while comps.of(at) != Some(island) {
                    opened.push(at);
                    at = parent[&at];
                }
            }
            opened.sort_unstable();
            if opened.len() > LANDING_PASSAGE_MAX {
                opened.clear();
            }
            for &h in &opened {
                let i = h as usize;
                elevation.walkable[i] = true;
                elevation.verdicts[i] = Verdict::Walkable;
                elevation.engine_blocked[i] = false;
                elevation.placement_blocks[i] = false;
                elevation.opened.insert(h);
                walls.remove(&h);
                changed = true;
            }
            out.push(LandingJoin {
                elevation: e,
                stair,
                size: comps.sizes()[island],
                opened,
            });
        }
        if changed {
            elevation.wall_hexes = walls.into_iter().collect();
            elevation.border = walk::sealing_border(
                &elevation.walkable,
                &elevation.engine_blocked,
                &elevation.open,
            );
        }
    }
    out
}
