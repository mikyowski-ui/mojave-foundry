//! Exit grids that would part the ground they stand on (contracts 14.29,
//! [`crate::BuildOptions::exits_keep_ways`]).
//!
//! The engine's walker never crosses an exit grid: stepping onto one leaves
//! the map. A door's grid takes the walkable hexes around the door, so one
//! that stands across the only way between two parts of a floor closes that
//! way. A passage opened after the grids were laid ([`crate::passages`]) can
//! run over a grid hex too, which was harmless when the grid was laid.
//!
//! [`keep_ways`] therefore runs once every passage is open. A door's grid
//! *parts* the ground ([`parts`]) when, on the walkable ground off every
//! other exit grid, taking its hexes out
//!
//! - cuts off a piece of at least [`FAR_DOORSTEP_GROUND`] hexes, or one
//!   holding an arrival or the entrance, from the largest piece left, or
//! - leaves another exit that touched this ground without a hex beside the
//!   largest piece left.
//!
//! Such a door keeps the hexes that part nothing, as many as go together
//! ([`grid_keeping_ways`]), and at least one on each component its grid
//! stood on, so whoever arrives beside the door can leave through it again.
//! When every hex of a component parts the ground, the door keeps its whole
//! grid and the map's notes say so. The hexes given back are ordinary ground
//! that no person may stand on ([`crate::plan::ElevationPlan::ways`]).
//! Arrivals and return hexes stay valid: they lie on no grid, and grids only
//! shrink here.
//!
//! The engine's way to a thing does not avoid exit grids either: whoever
//! clicks a switch behind a stair's landing is sent down the stair. So,
//! once every thing stands where it stays, [`off_walks`] takes the grids off
//! those ways (contracts 14.110): from every arrival and every thing to use
//! or speak to, the engine's way ([`crate::route`]) to each thing in view is
//! walked, and a door's or a stair's grid keeps the hexes none of them runs
//! over. When there is none, the exit steps aside to a hex beside them that
//! is free of ways, objects and arrivals and parts no ground, or keeps the
//! hex the fewest run over. The ways to a door do not count against its own
//! exit; those from an arrival, which everybody starts, weigh most. A stair
//! never steps aside to a hex beside a loose thing: what lay beside it was
//! moved away before ([`crate::clearance`]), and stays away.

use std::collections::{BTreeMap, BTreeSet};

use vault_formats::HexGrid;

use crate::exits::FAR_DOORSTEP_GROUND;
use crate::islands::{components, on_border};
use crate::plan::MapPlan;
use crate::walk::neighbours;
use crate::{LinkKind, Role, route};

/// What became of a door's grid that parts the ground.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Kept {
    /// The grid it has now: a subset that parts nothing.
    Shrunk(Vec<i32>),
    /// Every hex it has on some component parts the ground: unchanged.
    Parts,
}

/// Whether the exit grid `grid` parts the ground (module notes). `others`
/// are the grids of the elevation's other exits, `keep` the hexes someone
/// arrives on.
pub(crate) fn parts(
    walkable: &[bool],
    grid: &[i32],
    others: &[&[i32]],
    keep: &BTreeSet<i32>,
) -> bool {
    let taken: BTreeSet<i32> = others.iter().flat_map(|g| g.iter().copied()).collect();
    let ground = |h: i32| walkable.get(h as usize).copied().unwrap_or(false) && !taken.contains(&h);
    let inside: BTreeSet<i32> = grid.iter().copied().collect();
    let before = components(ground);
    let after = components(|h| ground(h) && !inside.contains(&h));
    // Each component the grid stands on, with the pieces of it left beside
    // the grid (every piece the grid cuts off lies beside it).
    let mut pieces: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for hex in &inside {
        let Some(whole) = before.of(*hex) else {
            continue;
        };
        let left = pieces.entry(whole).or_default();
        left.extend(
            neighbours(*hex)
                .filter(|n| before.of(*n) == Some(whole))
                .filter_map(|n| after.of(n)),
        );
    }
    pieces.iter().any(|(whole, left)| {
        // Components are numbered largest first.
        let main = left.first().copied();
        let cut_off = left.iter().skip(1).any(|piece| {
            after.sizes()[*piece] >= FAR_DOORSTEP_GROUND
                || keep.iter().any(|h| after.of(*h) == Some(*piece))
        });
        cut_off
            || others.iter().any(|other| {
                let beside =
                    |of: &dyn Fn(i32) -> bool| other.iter().any(|h| neighbours(*h).any(of));
                beside(&|n| before.of(n) == Some(*whole))
                    && !beside(&|n| main.is_some() && after.of(n) == main)
            })
    })
}

/// What a door with the exit grid `grid` keeps of it (module notes); `None`
/// when the grid parts nothing.
pub(crate) fn grid_keeping_ways(
    walkable: &[bool],
    grid: &[i32],
    others: &[&[i32]],
    keep: &BTreeSet<i32>,
) -> Option<Kept> {
    if !parts(walkable, grid, others, keep) {
        return None;
    }
    let mut kept: Vec<i32> = Vec::new();
    for hex in grid {
        kept.push(*hex);
        if parts(walkable, &kept, others, keep) {
            kept.pop();
        }
    }
    let comps = components(|h| walkable.get(h as usize).copied().unwrap_or(false));
    let on =
        |hexes: &[i32]| -> BTreeSet<Option<usize>> { hexes.iter().map(|h| comps.of(*h)).collect() };
    Some(if !kept.is_empty() && on(&kept) == on(grid) {
        Kept::Shrunk(kept)
    } else {
        Kept::Parts
    })
}

/// Which exit of an elevation a grid belongs to.
#[derive(Clone, Copy)]
enum Exit {
    Stub(usize),
    Link(usize),
    Town(usize),
}

/// Shrinks every door's exit grid that parts the ground (module notes), on
/// every elevation of a map with [`crate::BuildOptions::exits_keep_ways`],
/// and notes each on the map.
pub(crate) fn keep_ways(plan: &mut MapPlan) {
    if !plan.input.options.exits_keep_ways {
        return;
    }
    let entrance = plan.entrance_hex();
    for e in 0..plan.elevations.len() {
        let elevation = &plan.elevations[e];
        let mut keep = elevation.arrival_hexes();
        if e == plan.entrance_elevation {
            keep.extend(entrance);
        }
        // Every exit of the elevation, the doors' marked.
        let mut exits: Vec<(Exit, bool, String, Vec<i32>)> = Vec::new();
        for (i, x) in elevation.door_exits.iter().enumerate() {
            exits.push((Exit::Stub(i), true, x.door.clone(), x.grid_hexes.clone()));
        }
        for (i, l) in elevation.links.iter().enumerate() {
            let door = l.kind == LinkKind::Door;
            exits.push((Exit::Link(i), door, l.from.clone(), l.grid.clone()));
        }
        for (i, t) in elevation.town_exits.iter().enumerate() {
            let door = t.door_hex.is_some();
            exits.push((Exit::Town(i), door, t.from.clone(), t.grid.clone()));
        }
        for i in 0..exits.len() {
            let (at, door, from, grid) = exits[i].clone();
            if !door {
                continue;
            }
            let others: Vec<&[i32]> = exits
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, x)| x.3.as_slice())
                .collect();
            let elevation = &mut plan.elevations[e];
            let list = |hexes: &[i32]| {
                hexes
                    .iter()
                    .map(i32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            match grid_keeping_ways(&elevation.walkable, &grid, &others, &keep) {
                None => {}
                Some(Kept::Parts) => plan.notes.push(format!(
                    "exit grid of door {from} on elevation {e} parts the ground on every hex \
                     ({}): kept",
                    list(&grid)
                )),
                Some(Kept::Shrunk(kept)) => {
                    let freed: Vec<i32> =
                        grid.iter().copied().filter(|h| !kept.contains(h)).collect();
                    plan.notes.push(format!(
                        "exit grid of door {from} on elevation {e} kept off the only way: hexes \
                         {} given back, {} kept",
                        list(&freed),
                        list(&kept)
                    ));
                    elevation.ways.extend(&freed);
                    match at {
                        Exit::Stub(n) => elevation.door_exits[n].grid_hexes = kept.clone(),
                        Exit::Link(n) => elevation.links[n].grid = kept.clone(),
                        Exit::Town(n) => elevation.town_exits[n].grid = kept.clone(),
                    }
                    exits[i].3 = kept;
                }
            }
        }
    }
}

/// How far (steps) an exit grid stands from its own door at most.
const OWN_DOOR: i32 = 2;
/// What a way from an arrival counts, against one from a thing.
const FROM_ARRIVAL: usize = 100;

/// What is walked to and from on an elevation, for the ways an exit is kept
/// off.
pub(crate) struct Around {
    /// What can be used, taken or spoken to: its hex, whether it is a door,
    /// whether somebody stands there to use it.
    pub things: BTreeSet<(i32, bool, bool)>,
    /// Where somebody arrives.
    pub arrivals: BTreeSet<i32>,
    /// Where ways begin: the arrivals and whatever is used where it stands.
    pub starts: BTreeSet<i32>,
}

/// The [`Around`] of elevation `e`.
pub(crate) fn around(plan: &MapPlan, e: usize) -> Around {
    let elevation = &plan.elevations[e];
    let entrance = plan.entrance_hex();
    let mut things: BTreeSet<(i32, bool, bool)> = BTreeSet::new();
    for p in elevation.placements.iter() {
        let used = p.role == Role::Door
            || crate::plan::interactive_placement(p, &plan.input.options.interactive);
        if used || matches!(p.role, Role::Container | Role::Item) {
            let used = used || p.role == Role::Container;
            things.insert((p.hex, p.role == Role::Door, used));
        }
    }
    for (i, critter) in plan.input.critters.iter().enumerate() {
        let [x, y] = critter.position;
        if plan.critter_elevation[i] == e
            && !critter.hidden
            && let Some(hex) = plan.frame.hex_of_source(f64::from(x), f64::from(y))
        {
            things.insert((hex, false, true));
        }
    }
    let mut arrivals = elevation.arrival_hexes();
    arrivals.extend(entrance.filter(|_| e == plan.entrance_elevation));
    let used = things.iter().filter(|t| t.2).map(|t| t.0);
    let starts: BTreeSet<i32> = used.chain(arrivals.iter().copied()).collect();
    Around {
        things,
        arrivals,
        starts,
    }
}

/// Takes the exit grids of doors and stairs off the engine's ways to other
/// things (module notes), on every elevation of a map with
/// [`crate::BuildOptions::exits_keep_ways`], and notes each on the map.
pub(crate) fn off_walks(plan: &mut MapPlan) {
    if !plan.input.options.exits_keep_ways {
        return;
    }
    for e in 0..plan.elevations.len() {
        let elevation = &plan.elevations[e];
        // Its door, when it has one.
        let mut exits: Vec<(Exit, String, Vec<i32>, Option<i32>)> = Vec::new();
        // Whether nothing loose may lie beside it (crate::clearance).
        let mut stairs: Vec<bool> = Vec::new();
        for (i, x) in elevation.door_exits.iter().enumerate() {
            let door = Some(x.door_hex);
            exits.push((Exit::Stub(i), x.door.clone(), x.grid_hexes.clone(), door));
            stairs.push(false);
        }
        for (i, l) in elevation.links.iter().enumerate() {
            if l.kind != LinkKind::Seam {
                stairs.push(l.kind == LinkKind::Stairs);
                exits.push((Exit::Link(i), l.from.clone(), l.grid.clone(), l.door_hex));
            }
        }
        for (i, t) in elevation.town_exits.iter().enumerate() {
            if t.door_hex.is_some() {
                stairs.push(crate::clearance::town_kind(t.kind) == LinkKind::Stairs);
                exits.push((Exit::Town(i), t.from.clone(), t.grid.clone(), t.door_hex));
            }
        }
        if exits.is_empty() {
            continue;
        }
        let Around {
            things,
            arrivals,
            starts,
        } = around(plan, e);
        let free = |h: i32| elevation.walkable[h as usize];
        let near = |grid: &[i32], hex: i32| {
            grid.iter()
                .any(|h| HexGrid::lattice_distance(*h, hex).is_ok_and(|steps| steps <= OWN_DOOR))
        };
        let mut crossed: Vec<BTreeMap<i32, usize>> = vec![BTreeMap::new(); exits.len()];
        for (hex, door, _) in &things {
            // The exits this thing is no door of.
            let others: Vec<usize> = (0..exits.len())
                .filter(|k| !(*door && near(&exits[*k].2, *hex)))
                .collect();
            for from in starts.iter().filter(|s| route::in_view(**s, *hex)) {
                let weight = if arrivals.contains(from) {
                    FROM_ARRIVAL
                } else {
                    1
                };
                for h in route::walk_to(*from, *hex, free).into_iter().flatten() {
                    for k in &others {
                        *crossed[*k].entry(h).or_default() += weight;
                    }
                }
            }
        }
        let comps = components(free);
        // Where no exit may step aside to.
        let mut held: BTreeSet<i32> = elevation.placements.iter().map(|p| p.hex).collect();
        held.extend(elevation.hidden_placements.iter().map(|p| p.hex));
        held.extend(&elevation.door_hexes);
        held.extend(&elevation.ways);
        held.extend(things.iter().map(|t| t.0));
        held.extend(&arrivals);
        let beside_loose = crate::clearance::beside_loose(elevation);
        let ground = elevation.walkable.clone();
        for k in 0..exits.len() {
            let (at, from, grid, door) = exits[k].clone();
            let crossed = &crossed[k];
            let others: Vec<Vec<i32>> = exits
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != k)
                .map(|(_, x)| x.2.clone())
                .collect();
            let others: Vec<&[i32]> = others.iter().map(Vec::as_slice).collect();
            // An exit stays as near its door as it was.
            let from_door =
                |h: i32| door.map_or(0, |d| HexGrid::lattice_distance(d, h).unwrap_or(i32::MAX));
            let farthest = grid.iter().map(|h| from_door(*h)).max().unwrap_or(0);
            // Beside an arrival only where it already stood beside that one.
            let beside: BTreeSet<i32> = arrivals
                .iter()
                .filter(|a| !neighbours(**a).any(|n| grid.contains(&n)))
                .flat_map(|a| neighbours(*a))
                .collect();
            let may = |h: i32| {
                !on_border(h)
                    && !beside.contains(&h)
                    && from_door(h) <= farthest
                    && !held.contains(&h)
                    && !(stairs[k] && beside_loose.contains(&h))
                    && !others.iter().any(|grid| grid.contains(&h))
                    && !parts(&ground, &[h], &others, &arrivals)
            };
            let kept = route::off_the_ways(&grid, crossed, |h| comps.of(h), may);
            exits[k].2 = kept.clone();
            if kept.iter().any(|h| crossed.contains_key(h)) {
                plan.notes.push(format!(
                    "exit grid of {from} on elevation {e}: ways to other things still run over it"
                ));
            }
            if kept == grid {
                continue;
            }
            let elevation = &mut plan.elevations[e];
            let list = |hexes: &[i32]| {
                let names: Vec<String> = hexes.iter().map(i32::to_string).collect();
                names.join(", ")
            };
            let freed: Vec<i32> = grid.iter().copied().filter(|h| !kept.contains(h)).collect();
            plan.notes.push(format!(
                "exit grid of {from} on elevation {e} kept off the ways to other things: hexes \
                 {} given back, the exit is on {}",
                list(&freed),
                list(&kept)
            ));
            elevation.ways.extend(freed);
            match at {
                Exit::Stub(n) => elevation.door_exits[n].grid_hexes = kept,
                Exit::Link(n) => elevation.links[n].grid = kept,
                Exit::Town(n) => elevation.town_exits[n].grid = kept,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::walk::HEXES;

    /// The hex of column `c`, row `r`.
    fn hex(c: i32, r: i32) -> i32 {
        r * 200 + c
    }

    /// Two rooms of 10 by 10 hexes, joined by a corridor of `width` hexes
    /// along row 105.
    fn two_rooms(width: i32) -> Vec<bool> {
        let mut walkable = vec![false; HEXES];
        for r in 100..110 {
            for c in (80..90).chain(100..110) {
                walkable[hex(c, r) as usize] = true;
            }
        }
        for r in 105..105 + width {
            for c in 90..100 {
                walkable[hex(c, r) as usize] = true;
            }
        }
        walkable
    }

    #[test]
    fn a_door_gives_back_the_grid_hex_on_the_only_way() {
        // The door's grid: two hexes on the left room's wall side, one on
        // the corridor that joins the rooms.
        let walkable = two_rooms(1);
        let grid = [hex(88, 100), hex(89, 100), hex(95, 105)];
        let none = BTreeSet::new();
        assert!(parts(&walkable, &grid, &[], &none));
        assert_eq!(
            grid_keeping_ways(&walkable, &grid, &[], &none),
            Some(Kept::Shrunk(vec![hex(88, 100), hex(89, 100)]))
        );
        // Once shrunk, nothing is left to do.
        assert_eq!(grid_keeping_ways(&walkable, &grid[..2], &[], &none), None);
    }

    #[test]
    fn a_door_with_a_way_around_keeps_its_grid() {
        // A second corridor, far longer than a local search looks.
        let mut walkable = two_rooms(1);
        for r in 80..100 {
            walkable[hex(80, r) as usize] = true;
            walkable[hex(109, r) as usize] = true;
        }
        for c in 80..110 {
            walkable[hex(c, 80) as usize] = true;
        }
        let grid = [hex(95, 105)];
        let none = BTreeSet::new();
        assert!(crate::exits::splits(&walkable, &grid));
        assert_eq!(grid_keeping_ways(&walkable, &grid, &[], &none), None);
        // Another exit across that second way: nothing joins the rooms then.
        let other = [hex(95, 80), hex(95, 81)];
        assert!(parts(&walkable, &grid, &[&other], &none));
    }

    #[test]
    fn a_door_whose_every_hex_parts_the_ground_keeps_it() {
        let walkable = two_rooms(1);
        let grid = [hex(95, 105), hex(96, 105)];
        assert_eq!(
            grid_keeping_ways(&walkable, &grid, &[], &BTreeSet::new()),
            Some(Kept::Parts)
        );
    }

    #[test]
    fn a_corner_behind_a_grid_counts_only_with_an_arrival_on_it() {
        let mut walkable = two_rooms(1);
        // A nook of two hexes off the left room, behind the grid.
        for c in 77..80 {
            walkable[hex(c, 104) as usize] = true;
        }
        let grid = [hex(79, 104)];
        assert!(!parts(&walkable, &grid, &[], &BTreeSet::new()));
        assert!(parts(
            &walkable,
            &grid,
            &[],
            &BTreeSet::from([hex(77, 104)])
        ));
    }

    #[test]
    fn a_grid_before_another_exit_is_in_its_way() {
        // The other exit fills the end of a dead-end corridor; the door's
        // grid stands across the corridor before it.
        let mut walkable = vec![false; HEXES];
        for r in 100..110 {
            for c in 80..90 {
                walkable[hex(c, r) as usize] = true;
            }
        }
        for c in 90..94 {
            walkable[hex(c, 105) as usize] = true;
        }
        let other = [hex(93, 105)];
        let grid = [hex(85, 100), hex(92, 105)];
        assert_eq!(
            grid_keeping_ways(&walkable, &grid, &[&other], &BTreeSet::new()),
            Some(Kept::Shrunk(vec![hex(85, 100)]))
        );
    }
}
