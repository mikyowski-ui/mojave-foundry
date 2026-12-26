//! Doors that teleport into interiors, and the exits that replace the
//! teleport.
//!
//! **Footprint.** For a door on hex `D`, every walkable neighbour of `D`
//! (lattice distance 1) holds an exit grid into the interior's stub map:
//! a walker reaches the door only through them.
//!
//! **A door with no walkable neighbour** (its doorstep inside a blocked
//! footprint) gets a doorstep further out instead of being skipped: the
//! nearest walkable hexes 2 to `reach` steps away
//! ([`crate::BuildOptions::door_reach`]) on the door's **outer side**. The
//! outer side is the half plane, through the door's centre, facing the
//! interior door's own teleport destination (where a traveller arrives
//! outside); without that destination every direction counts. On the
//! nearest ring that has such a hex, the doorstep is the one nearest the
//! outward ray from the door (nearest the door when there is no ray; ties
//! to the lower hex) plus its neighbours on that ring that are walkable
//! and on the outer side too: one to three exit grids.
//! [`DoorExit::grid_steps`] says how far out they are.
//!
//! The player comes back out
//! on the **return hex**: the walkable hex nearest the interior door's own
//! teleport destination (its arrival point outside), among hexes 2 to
//! [`RETURN_RADIUS`] steps from `D` that hold no exit grid, so that
//! arriving never re-enters; without that teleport, the nearest such hex
//! to the door. The return orientation faces away from the door.
//!
//! **Stub map.** One per door, so that an interior with several doors
//! lets the player out at the one they came in by: the entrance is the
//! grid's centre hex [`STUB_ENTRY`], floor tiles cover every hex within
//! [`STUB_FLOOR_RADIUS`] steps of it, and every hex exactly
//! [`STUB_EXIT_RADIUS`] steps away holds an exit grid back to the exterior
//! map at that door's return hex, so any walk away from the entrance
//! leaves. Stubs are numbered in door order (reference form key).

use std::collections::{BTreeMap, BTreeSet};

use mir::{CellDoc, CellLocation, Reference};
use vault_formats::HexGrid;

use crate::walk::{self, Frame, HEXES, Verdict, neighbours};
use crate::{Placement, Role, SkippedTeleport};

/// How far from the door the return hex may be.
pub const RETURN_RADIUS: i32 = 10;
/// The stub map's entrance: the middle of the grid.
pub const STUB_ENTRY: i32 = 100 * 200 + 100;
/// Stub floor and exit ring radii, in hex steps from the entrance.
pub const STUB_FLOOR_RADIUS: i32 = 4;
pub const STUB_EXIT_RADIUS: i32 = 3;

/// One door that becomes an exit.
#[derive(Debug, Clone, PartialEq)]
pub struct DoorExit {
    /// Index into the placements.
    pub placement: usize,
    pub door: String,
    pub door_hex: i32,
    /// The interior cell's form key and editor id.
    pub interior: String,
    pub interior_editor_id: Option<String>,
    pub grid_hexes: Vec<i32>,
    /// Hex steps from the door to its exit grids: 1 when they stand next
    /// to it, more for a doorstep found further out.
    pub grid_steps: i32,
    pub return_hex: i32,
    pub return_orientation: u8,
    pub return_from_teleport: bool,
}

/// The default of [`crate::BuildOptions::door_reach`]: the doorsteps
/// measured on the dense maps lay 2 to 7 steps from their doors.
pub const DOOR_REACH: i32 = 8;

/// The fewest hexes of walkable ground a doorstep found beyond the door's
/// reach must belong to (one component): room for its grid and a hex to
/// stand on beside it.
pub const FAR_DOORSTEP_GROUND: usize = 8;

/// The walkable hexes of components of at least [`FAR_DOORSTEP_GROUND`]
/// hexes: where a doorstep beyond the door's reach may stand.
pub(crate) fn doorstep_ground(walkable: &[bool]) -> Vec<bool> {
    let comps = crate::islands::components(|h| walkable.get(h as usize).copied().unwrap_or(false));
    (0..walkable.len() as i32)
        .map(|h| {
            comps
                .of(h)
                .is_some_and(|c| comps.sizes()[c] >= FAR_DOORSTEP_GROUND)
        })
        .collect()
}

/// The walkable hexes of the largest component when it holds at least
/// [`FAR_DOORSTEP_GROUND`] hexes (else all `false`): preferred by the
/// extended far-doorstep fallback before smaller islands.
pub(crate) fn main_doorstep_ground(walkable: &[bool]) -> Vec<bool> {
    let comps = crate::islands::components(|h| walkable.get(h as usize).copied().unwrap_or(false));
    let has_main = comps
        .sizes()
        .first()
        .copied()
        .is_some_and(|n| n >= FAR_DOORSTEP_GROUND);
    (0..walkable.len() as i32)
        .map(|h| has_main && comps.of(h) == Some(0))
        .collect()
}

/// Extended far-doorstep fallback beyond `reach` (up to `far_reach`,
/// `exclusive` layers): prefers ground in the door's `outward` direction
/// on the largest walkable component first, then `outward` on any
/// component of at least [`FAR_DOORSTEP_GROUND`] hexes, and only then
/// drops `outward`. When this picks different grids from an undirected
/// search over `doorstep_ground`, returns a report note describing the
/// change.
fn far_doorstep_fallback(
    frame: &Frame,
    door_hex: i32,
    outward: Option<[f64; 2]>,
    free: &[bool],
    far_reach: i32,
    door_ref: &str,
) -> Option<(Vec<i32>, i32, Option<String>)> {
    let ground = doorstep_ground(free);
    let any_side = far_doorstep(frame, door_hex, None, &ground, far_reach);
    let (chosen, tier) = if outward.is_some() {
        let main = main_doorstep_ground(free);
        if let Some(hit) = far_doorstep(frame, door_hex, outward, &main, far_reach) {
            (Some(hit), "outward main component")
        } else if let Some(hit) = far_doorstep(frame, door_hex, outward, &ground, far_reach) {
            (Some(hit), "outward ground")
        } else {
            (any_side.clone(), "any ground")
        }
    } else {
        (any_side.clone(), "any ground")
    };
    let (far, at) = chosen?;
    let note = match any_side {
        Some((old_far, old_at)) if old_far != far => Some(format!(
            "door {door_ref}: far doorstep placed on {tier} {far:?} ({at} steps out; \
             nearest any-side ground was {old_far:?} at {old_at} steps)"
        )),
        _ => None,
    };
    Some((far, at, note))
}

/// The doorstep of a door on `door_hex` with no walkable neighbour (module
/// notes): its hexes, sorted, and their distance from the door.
fn far_doorstep(
    frame: &Frame,
    door_hex: i32,
    outward: Option<[f64; 2]>,
    walkable: &[bool],
    reach: i32,
) -> Option<(Vec<i32>, i32)> {
    let door = frame.hex_centre_tile(door_hex)?;
    let offset = |hex: i32| {
        frame
            .hex_centre_tile(hex)
            .map(|c| [c[0] - door[0], c[1] - door[1]])
    };
    let outer = |hex: i32| match (outward, offset(hex)) {
        (Some(u), Some(d)) => d[0] * u[0] + d[1] * u[1] > 0.0,
        (None, Some(_)) => true,
        (_, None) => false,
    };
    for steps in 2..=reach {
        let ring: Vec<i32> = hexes_around(door_hex, steps, true)
            .into_iter()
            .filter(|hex| walkable.get(*hex as usize).copied().unwrap_or(false) && outer(*hex))
            .collect();
        // The hex nearest the outward ray (largest cosine), or without a
        // ray the nearest the door.
        let score = |hex: i32| -> f64 {
            let d = offset(hex).unwrap_or([0.0; 2]);
            let length = d[0].hypot(d[1]).max(1e-9);
            match outward {
                Some(u) => -(d[0] * u[0] + d[1] * u[1]) / length,
                None => length,
            }
        };
        let Some(&first) = ring
            .iter()
            .min_by(|a, b| score(**a).total_cmp(&score(**b)).then(a.cmp(b)))
        else {
            continue;
        };
        let mut step: Vec<i32> = ring
            .iter()
            .copied()
            .filter(|hex| *hex == first || HexGrid::lattice_distance(*hex, first) == Ok(1))
            .collect();
        step.sort_unstable();
        return Some((step, steps));
    }
    None
}

/// The hexes `radius` steps or fewer from `centre` (exactly `radius` when
/// `ring`), sorted.
pub fn hexes_around(centre: i32, radius: i32, ring: bool) -> Vec<i32> {
    let Ok([c, r]) = HexGrid::coordinates(centre) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for row in (r - 2 * radius - 1).max(0)..=(r + 2 * radius + 1).min(199) {
        for column in (c - radius - 1).max(0)..=(c + radius + 1).min(199) {
            let hex = column + 200 * row;
            let Ok(d) = HexGrid::lattice_distance(centre, hex) else {
                continue;
            };
            if (ring && d == radius) || (!ring && d <= radius) {
                out.push(hex);
            }
        }
    }
    out.sort_unstable();
    out
}

/// The orientation (0 to 5) of the neighbour of `from` nearest `to`.
pub fn orientation_towards(from: i32, to: i32) -> u8 {
    (0..6u8)
        .filter_map(|o| {
            let next = HexGrid::neighbor(from, o).ok().flatten()?;
            Some((HexGrid::lattice_distance(next, to).ok()?, o))
        })
        .min()
        .map_or(0, |(_, o)| o)
}

/// Why a door has no walkable neighbour: its neighbours by verdict, and
/// how far the nearest walkable hex is.
fn surroundings(door_hex: i32, verdicts: &[Verdict]) -> String {
    let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    for hex in neighbours(door_hex) {
        let label = match verdicts.get(hex as usize).copied().unwrap_or_default() {
            Verdict::Walkable => "walkable",
            Verdict::OffNavmesh => "off the navmesh",
            Verdict::TooSteep => "too steep",
            Verdict::NoGround => "without ground",
            Verdict::Blocked => "blocked",
            Verdict::OffGrid => "off the grid",
        };
        *counts.entry(label).or_default() += 1;
    }
    let around: Vec<String> = counts
        .iter()
        .map(|(label, count)| format!("{count} {label}"))
        .collect();
    let nearest = (2..=RETURN_RADIUS).find(|radius| {
        hexes_around(door_hex, *radius, true)
            .iter()
            .any(|hex| verdicts.get(*hex as usize) == Some(&Verdict::Walkable))
    });
    match nearest {
        Some(steps) => format!(
            "neighbours: {}; nearest walkable hex {steps} steps away",
            around.join(", ")
        ),
        None => format!(
            "neighbours: {}; no walkable hex within {RETURN_RADIUS} steps",
            around.join(", ")
        ),
    }
}

/// What a teleport door becomes, decided before its grids are searched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DoorKind {
    /// Exit grids into a stub map of its own (a destination outside the
    /// build).
    Stub,
    /// Exit grids into a map of the layer (crate notes, "Door links").
    Link,
    /// Exit grids that open the town map (a hub map's door into the hub's
    /// exterior, or out of the hub; [`crate::hub`]).
    Town,
}

/// A teleport door's exit grids, before its destination hex is chosen.
#[derive(Debug, Clone)]
pub(crate) struct DoorGrid {
    /// Index into the placements.
    pub placement: usize,
    pub door: String,
    pub door_hex: i32,
    pub teleport: mir::TeleportDoc,
    pub cell: mir::CellRef,
    pub grid: Vec<i32>,
    pub steps: i32,
    /// Where a traveller coming the other way arrives here: the partner
    /// door's own teleport position, in this map's source coordinates.
    pub back: Option<[f32; 3]>,
    pub kind: DoorKind,
    /// Note emitted to the map report when the extended far-doorstep
    /// fallback placed grids on outward/main ground instead of a closer
    /// undirected island.
    pub fallback_note: Option<String>,
}

/// Largest angle between a door's outward ray and the direction to one of
/// its neighbours that still stands in front of the door leaf, degrees
/// ([`front_of_door`]).
pub const DOOR_FRONT_MAX_DEG: f64 = 45.0;

/// The walkable neighbours of a door standing in front of its leaf (crate
/// notes, "Door links", hub maps): within [`DOOR_FRONT_MAX_DEG`] of the
/// outward ray, else the one nearest the ray; without a ray every walkable
/// neighbour. Then, when the grid would be the only way between walkable
/// hexes on its two sides (a through path past the door), it shrinks to
/// the one hex nearest the ray; the second value says whether a through
/// path still crosses it. With `primary` (the hexes of the elevation's
/// main component when inner doors are closed, [`primary_component`]),
/// only the neighbours on it are taken when any is: the grid lies where a
/// traveller arriving through the door stands, never in a room behind an
/// inner door.
pub(crate) fn front_of_door(
    frame: &Frame,
    door_hex: i32,
    outward: Option<[f64; 2]>,
    walkable: &[bool],
    all: Vec<i32>,
    primary: Option<&[bool]>,
) -> (Vec<i32>, bool) {
    let all = match primary {
        Some(on) if all.iter().any(|h| on[*h as usize]) => {
            all.into_iter().filter(|h| on[*h as usize]).collect()
        }
        _ => all,
    };
    let (Some(u), Some(door)) = (outward, frame.hex_centre_tile(door_hex)) else {
        let cut = splits(walkable, &all);
        return (all, cut);
    };
    let cosine = |hex: i32| -> f64 {
        frame.hex_centre_tile(hex).map_or(-2.0, |c| {
            let d = [c[0] - door[0], c[1] - door[1]];
            (d[0] * u[0] + d[1] * u[1]) / d[0].hypot(d[1]).max(1e-9)
        })
    };
    let limit = DOOR_FRONT_MAX_DEG.to_radians().cos();
    let best = all
        .iter()
        .copied()
        .max_by(|a, b| cosine(*a).total_cmp(&cosine(*b)).then(b.cmp(a)));
    let mut front: Vec<i32> = all
        .iter()
        .copied()
        .filter(|h| cosine(*h) >= limit)
        .collect();
    if front.is_empty() {
        front.extend(best);
    }
    if front.len() > 1 && splits(walkable, &front) {
        front = best.into_iter().collect();
    }
    let cut = splits(walkable, &front);
    (front, cut)
}

/// The hexes of an elevation's main component with its inner doors
/// (`barriers`: doors that do not teleport, closed in the written map)
/// taken out: the largest component of `walkable` less them. A room
/// behind an inner door is not on it (the engine's walker does not pass a
/// closed door, and a locked one never opens).
pub fn primary_component(walkable: &[bool], barriers: &BTreeSet<i32>) -> Vec<bool> {
    let parts = crate::islands::components(|h| {
        walkable.get(h as usize).copied().unwrap_or(false) && !barriers.contains(&h)
    });
    (0..HEXES as i32).map(|h| parts.of(h) == Some(0)).collect()
}

/// The hexes of the doors among `placements` that do not teleport (inner
/// doors), by `cells`' references.
pub(crate) fn inner_doors(placements: &[Placement], cells: &[CellDoc]) -> BTreeSet<i32> {
    let teleporting: BTreeSet<String> = cells
        .iter()
        .flat_map(|c| c.references.iter())
        .filter(|r| r.teleport.is_some())
        .map(|r| r.form.to_string())
        .collect();
    placements
        .iter()
        .filter(|p| p.role == Role::Door && !teleporting.contains(&p.reference))
        .map(|p| p.hex)
        .collect()
}

/// A teleporting door's grid (around `door`) without the doorsteps of
/// the ordinary (non-teleporting) doors in `inner` that are a way through:
/// an inner door whose walkable neighbours fall apart once it and this
/// door are taken out ([`splits`]) joins two sides, and a grid beside it
/// would turn every walk through it into this door's exit (two doors folded
/// onto neighbouring hexes, one leading elsewhere). An inner door with
/// ground on one side only (a second leaf of the same doorway) keeps its
/// grid. When every hex is such a doorstep the grid stays whole, so the
/// door still leads somewhere.
fn off_doorsteps(grid: Vec<i32>, door: i32, inner: &BTreeSet<i32>, walkable: &[bool]) -> Vec<i32> {
    let passages: BTreeSet<i32> = grid
        .iter()
        .flat_map(|h| neighbours(*h))
        .filter(|n| *n != door && inner.contains(n))
        .filter(|n| splits(walkable, &[*n, door]))
        .collect();
    if passages.is_empty() {
        return grid;
    }
    let kept: Vec<i32> = grid
        .iter()
        .copied()
        .filter(|h| !neighbours(*h).any(|n| passages.contains(&n)))
        .collect();
    if kept.is_empty() { grid } else { kept }
}

/// Whether taking `grid` out of `walkable` parts walkable hexes that are
/// joined through it: its walkable neighbours outside it fall into more
/// than one component of the rest (a local flood within 12 steps).
pub(crate) fn splits(walkable: &[bool], grid: &[i32]) -> bool {
    let inside: BTreeSet<i32> = grid.iter().copied().collect();
    let mut sides: Vec<i32> = grid
        .iter()
        .flat_map(|h| neighbours(*h))
        .filter(|n| !inside.contains(n) && walkable.get(*n as usize).copied().unwrap_or(false))
        .collect();
    sides.sort_unstable();
    sides.dedup();
    let Some(&first) = sides.first() else {
        return false;
    };
    let Some(&centre) = grid.first() else {
        return false;
    };
    let mut seen: BTreeSet<i32> = BTreeSet::from([first]);
    let mut queue = std::collections::VecDeque::from([first]);
    while let Some(h) = queue.pop_front() {
        for n in neighbours(h) {
            if inside.contains(&n)
                || !walkable.get(n as usize).copied().unwrap_or(false)
                || HexGrid::lattice_distance(centre, n).unwrap_or(i32::MAX) > 12
                || !seen.insert(n)
            {
                continue;
            }
            queue.push_back(n);
        }
    }
    sides.iter().any(|s| !seen.contains(s))
}

/// The exit grids of every teleporting door among `placements` (module
/// notes): `classify` decides, from the destination cell, what each door
/// becomes or why it is skipped; `back` finds the partner door's arrival
/// point here. With `front_only` (hub maps) a door next to the walk takes
/// only the hexes in front of its leaf ([`front_of_door`]); a door whose
/// grid still stands on a through path is listed in the third value.
/// With `exclusive` (a layer of several maps) no hex is two doors' grid: a
/// door takes only the hexes no door before it (in placement order) took,
/// and its doorstep further out avoids them too, so that every door's exit
/// is written (the writer places one grid per hex, and a door whose every
/// hex another door holds would lead nowhere); and a door with no doorstep
/// on its outer side within `reach` searches up to four times the reach
/// (at least 16 steps), preferring ground in its outward direction on the
/// largest walkable component first, then outward on any qualifying
/// component, and only then dropping `outward`.
/// Skips come in placement order; the count of door placements whose
/// reference the cells do not hold is returned too.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(crate) fn door_grids(
    frame: &Frame,
    placements: &[Placement],
    late: &[Placement],
    cells: &[CellDoc],
    verdicts: &[Verdict],
    reach: i32,
    front_only: bool,
    exclusive: bool,
    stands: &BTreeSet<String>,
    classify: impl Fn(&Placement, &mir::CellRef) -> Result<DoorKind, String>,
    back: impl Fn(&mir::TeleportDoc, &mir::CellRef) -> Option<[f32; 3]>,
) -> (Vec<DoorGrid>, Vec<SkippedTeleport>, usize, Vec<String>) {
    let walkable: Vec<bool> = verdicts.iter().map(|v| *v == Verdict::Walkable).collect();
    let mut references: BTreeMap<String, &Reference> = BTreeMap::new();
    for cell in cells {
        for reference in &cell.references {
            references
                .entry(reference.form.to_string())
                .or_insert(reference);
        }
    }
    let mut skipped = Vec::new();
    let mut unknown = 0;
    let mut doors = Vec::new();
    let mut through = Vec::new();
    let primary = front_only.then(|| primary_component(&walkable, &inner_doors(placements, cells)));
    // The hexes earlier doors' grids hold (`exclusive`).
    let mut taken: BTreeSet<i32> = BTreeSet::new();
    let inner = inner_doors(placements, cells);
    let shown = placements.iter().enumerate();
    for (index, placement) in shown.chain(late.iter().enumerate()) {
        if placement.role != Role::Door {
            continue;
        }
        let Some(reference) = references.get(&placement.reference) else {
            unknown += 1;
            continue;
        };
        let Some(teleport) = &reference.teleport else {
            continue;
        };
        let Some(cell) = &teleport.cell else {
            skipped.push(SkippedTeleport {
                door: placement.reference.clone(),
                reason: "the destination door is not in the plugin list".into(),
            });
            continue;
        };
        let kind = match classify(placement, cell) {
            Ok(kind) => kind,
            Err(reason) => {
                skipped.push(SkippedTeleport {
                    door: placement.reference.clone(),
                    reason,
                });
                continue;
            }
        };
        let back = back(teleport, cell);
        let mut grid: Vec<i32> = neighbours(placement.hex)
            .filter(|hex| walkable[*hex as usize] && !taken.contains(hex))
            .collect();
        grid.sort_unstable();
        let mut grid = off_doorsteps(grid, placement.hex, &inner, &walkable);
        let mut steps = 1;
        let outward = back
            .filter(|p| p.iter().all(|v| v.is_finite()))
            .and_then(|p| {
                let to = frame.tile_of_source(f64::from(p[0]), f64::from(p[1]));
                let from = frame.hex_centre_tile(placement.hex)?;
                let d = [to[0] - from[0], to[1] - from[1]];
                let length = d[0].hypot(d[1]);
                (length > 1e-6).then(|| [d[0] / length, d[1] / length])
            });
        if front_only && !grid.is_empty() {
            let (front, cut) = front_of_door(
                frame,
                placement.hex,
                outward,
                &walkable,
                grid,
                primary.as_deref(),
            );
            grid = front;
            grid.sort_unstable();
            if cut {
                through.push(placement.reference.clone());
            }
        }
        let mut fallback_note = None;
        if grid.is_empty() {
            let free: std::borrow::Cow<'_, [bool]> = if taken.is_empty() {
                std::borrow::Cow::Borrowed(&walkable)
            } else {
                let mut w = walkable.clone();
                for hex in &taken {
                    if let Some(slot) = w.get_mut(*hex as usize) {
                        *slot = false;
                    }
                }
                std::borrow::Cow::Owned(w)
            };
            // A layer of several maps: a door with no doorstep on its outer
            // side within `reach` searches up to four times the reach
            // (its link would else be lost, and its partner's left one way).
            // That far out, only components of at least `FAR_DOORSTEP_GROUND`
            // hexes count, preferring the door's outward direction on the
            // largest walkable component first, then outward on any qualifying
            // component, and only then dropping `outward`.
            let found = far_doorstep(frame, placement.hex, outward, &free, reach)
                .map(|(far, at)| (far, at, None))
                .or_else(|| {
                    exclusive
                        .then(|| {
                            far_doorstep_fallback(
                                frame,
                                placement.hex,
                                outward,
                                &free,
                                reach.max(4) * 4,
                                &placement.reference,
                            )
                        })
                        .flatten()
                });
            match found {
                Some((far, at, note)) => {
                    grid = far;
                    steps = at;
                    fallback_note = note;
                }
                None => {
                    skipped.push(SkippedTeleport {
                        door: placement.reference.clone(),
                        reason: format!(
                            "no walkable hex next to the door on hex {} nor on its outer side \
                             within {} steps ({})",
                            placement.hex,
                            reach.max(1),
                            surroundings(placement.hex, verdicts)
                        ),
                    });
                    continue;
                }
            }
        }
        // A door stand: a usable door keeps one walkable neighbour off its
        // grid when the grid holds them all.
        let open: Vec<i32> = neighbours(placement.hex)
            .filter(|h| walkable[*h as usize])
            .collect();
        if stands.contains(&placement.reference)
            && !open.is_empty()
            && open.iter().all(|h| grid.contains(h))
        {
            if grid.len() >= 2 {
                grid.pop();
            } else if let [only] = grid[..] {
                // One walkable neighbour: it becomes the stand, and the
                // grid moves to the walkable hexes one step beyond it.
                let mut beyond: Vec<i32> = neighbours(only)
                    .filter(|h| {
                        walkable[*h as usize]
                            && !taken.contains(h)
                            && HexGrid::lattice_distance(placement.hex, *h) == Ok(2)
                    })
                    .collect();
                beyond.sort_unstable();
                if !beyond.is_empty() {
                    grid = beyond;
                    steps = 2;
                }
            }
        }
        if exclusive {
            taken.extend(grid.iter().copied());
        }
        doors.push(DoorGrid {
            placement: index,
            door: placement.reference.clone(),
            door_hex: placement.hex,
            teleport: teleport.clone(),
            cell: cell.clone(),
            grid,
            steps,
            back,
            kind,
            fallback_note,
        });
    }
    (doors, skipped, unknown, through)
}

/// The return hex of a door on `door_hex` (module notes): the walkable hex
/// nearest `back` (else the door), 2 to [`RETURN_RADIUS`] steps from the
/// door, holding no grid of `grids`; and whether `back` gave the target.
/// `None` when no hex qualifies (or the door's hex has no centre, which
/// never happens on the grid).
pub(crate) fn return_hex(
    frame: &Frame,
    walkable: &[bool],
    door_hex: i32,
    back: Option<[f32; 3]>,
    grids: &BTreeSet<i32>,
) -> Option<Result<(i32, bool), ()>> {
    let target = match back {
        Some(p) if p.iter().all(|v| v.is_finite()) => {
            Some(frame.tile_of_source(f64::from(p[0]), f64::from(p[1])))
        }
        _ => None,
    };
    let from_teleport = target.is_some();
    let target = target.or_else(|| frame.hex_centre_tile(door_hex))?;
    let mut best: Option<(f64, i32)> = None;
    for hex in hexes_around(door_hex, RETURN_RADIUS, false) {
        if hex as usize >= HEXES
            || !walkable[hex as usize]
            || grids.contains(&hex)
            || HexGrid::lattice_distance(door_hex, hex).unwrap_or(0) < 2
        {
            continue;
        }
        let Some(c) = frame.hex_centre_tile(hex) else {
            continue;
        };
        let d = (c[0] - target[0]).powi(2) + (c[1] - target[1]).powi(2);
        if best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, hex));
        }
    }
    Some(best.map(|(_, hex)| (hex, from_teleport)).ok_or(()))
}

/// The reason a door with no return hex is skipped.
pub(crate) fn no_return_reason() -> String {
    format!("no walkable hex 2 to {RETURN_RADIUS} steps from the door to return to")
}

/// The interior door's own teleport (`teleport.door` in the interior cell
/// `cell` among `cells`): where a traveller arrives outside.
pub(crate) fn interior_back(
    cells: &[CellDoc],
    teleport: &mir::TeleportDoc,
    cell: &mir::CellRef,
) -> Option<[f32; 3]> {
    cells
        .iter()
        .filter(|c| c.is_interior() && c.form == cell.form)
        .find_map(|c| c.reference(&teleport.door))
        .and_then(|door| door.teleport.as_ref())
        .map(|t| t.position)
}

/// Turn door grids of kind [`DoorKind::Stub`] into exits with their return
/// hexes, `grids` being every grid hex of the elevation; skips (no return
/// hex) are appended to `skipped` in door order.
pub(crate) fn stub_exits(
    frame: &Frame,
    walkable: &[bool],
    doors: &[DoorGrid],
    grids: &BTreeSet<i32>,
    skipped: &mut Vec<SkippedTeleport>,
) -> Vec<DoorExit> {
    let mut exits = Vec::new();
    for door in doors.iter().filter(|d| d.kind == DoorKind::Stub) {
        let Some(found) = return_hex(frame, walkable, door.door_hex, door.back, grids) else {
            continue;
        };
        let Ok((return_hex, from_teleport)) = found else {
            skipped.push(SkippedTeleport {
                door: door.door.clone(),
                reason: no_return_reason(),
            });
            continue;
        };
        exits.push(DoorExit {
            placement: door.placement,
            door: door.door.clone(),
            door_hex: door.door_hex,
            interior: door.cell.form.to_string(),
            interior_editor_id: door.cell.editor_id.clone(),
            grid_hexes: door.grid.clone(),
            grid_steps: door.steps,
            return_hex,
            return_orientation: orientation_towards(door.door_hex, return_hex),
            return_from_teleport: from_teleport,
        });
    }
    exits
}

/// Plan the exits of every teleporting door among `placements`; a door
/// with no walkable neighbour looks for a doorstep up to `reach` steps
/// out (module notes; below 2, it is skipped as before).
pub fn plan(
    frame: &Frame,
    placements: &[Placement],
    cells: &[CellDoc],
    verdicts: &[Verdict],
    reach: i32,
) -> (Vec<DoorExit>, Vec<SkippedTeleport>, usize) {
    let (doors, mut skipped, unknown, _) = door_grids(
        frame,
        placements,
        &[],
        cells,
        verdicts,
        reach,
        false,
        false,
        &BTreeSet::new(),
        |_, cell| {
            if cell.location == CellLocation::Interior {
                Ok(DoorKind::Stub)
            } else {
                Err(format!(
                    "a teleport to another exterior position ({}); not converted in this pass",
                    cell.form
                ))
            }
        },
        |teleport, cell| interior_back(cells, teleport, cell),
    );
    let walkable: Vec<bool> = verdicts.iter().map(|v| *v == Verdict::Walkable).collect();
    let all_grids: BTreeSet<i32> = doors.iter().flat_map(|d| d.grid.iter().copied()).collect();
    let exits = stub_exits(frame, &walkable, &doors, &all_grids, &mut skipped);
    (exits, skipped, unknown)
}

/// The most hexes [`door_passages`] opens on one side of a doorway, from
/// the door's neighbour outwards, to reach the side's walkable ground.
pub const DOOR_SIDE_MAX: usize = 2;

/// What [`door_passages`] found for one inner door of a painted elevation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoorAudit {
    pub elevation: usize,
    pub reference: String,
    pub hex: i32,
    /// A wall blocker stood on the door's own hex (taken off).
    pub wall_on_hex: bool,
    pub verdict: DoorVerdict,
    /// Hexes made walkable across the door's frame (front and back), sorted.
    pub opened: Vec<i32>,
}

/// How an inner door stands between walkable ground.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DoorVerdict {
    /// Walkable ground of two components on opposite sides of the door:
    /// opening it joins them.
    Joins,
    /// Walkable ground on opposite sides, already one component without the
    /// door (a way round it): opening it joins nothing new.
    AlreadyJoined,
    /// No two opposite sides reach walkable ground within
    /// [`DOOR_SIDE_MAX`] openable hexes; the reason says what is in the way.
    NoTwoSides(String),
}

impl DoorAudit {
    /// One line for the map's notes.
    pub fn line(&self) -> String {
        let opened = if self.opened.is_empty() {
            String::new()
        } else {
            format!(
                "; {} hexes opened across its frame {:?}",
                self.opened.len(),
                self.opened
            )
        };
        let wall = if self.wall_on_hex {
            "; a wall blocker on its hex taken off"
        } else {
            ""
        };
        let what = match &self.verdict {
            DoorVerdict::Joins => "joins two walkable sides".to_owned(),
            DoorVerdict::AlreadyJoined => {
                "walkable on both sides, which the ground joins without it".to_owned()
            }
            DoorVerdict::NoTwoSides(why) => format!("does NOT connect two walkable sides: {why}"),
        };
        format!(
            "door {} on elevation {} hex {}: {what}{opened}{wall}",
            self.reference, self.elevation, self.hex
        )
    }
}

/// Every hex within `radius` steps of `centre`, with its step count.
fn steps_from(centre: i32, radius: u32) -> BTreeMap<i32, u32> {
    let mut distance: BTreeMap<i32, u32> = BTreeMap::from([(centre, 0)]);
    let mut ring = vec![centre];
    for step in 1..=radius {
        let mut next = Vec::new();
        for h in &ring {
            for n in neighbours(*h) {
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

/// One side of a doorway: the hexes to open (from the door's neighbour
/// outwards) and the walkable hex reached.
struct Side {
    open: Vec<i32>,
    reached: i32,
}

/// The shortest way from `start` (a neighbour of the door) outwards to a
/// walkable hex, every step one hex farther from the door (`distance`),
/// through at most [`DOOR_SIDE_MAX`] hexes `openable` accepts.
fn door_side(
    start: i32,
    distance: &BTreeMap<i32, u32>,
    walkable: &impl Fn(i32) -> bool,
    openable: &impl Fn(i32) -> bool,
) -> Option<Side> {
    if walkable(start) {
        return Some(Side {
            open: Vec::new(),
            reached: start,
        });
    }
    if !openable(start) {
        return None;
    }
    let mut parent: BTreeMap<i32, i32> = BTreeMap::from([(start, start)]);
    let mut frontier = vec![start];
    for _ in 0..DOOR_SIDE_MAX {
        let mut next = Vec::new();
        let mut found: Option<i32> = None;
        for &h in &frontier {
            let d = distance.get(&h).copied().unwrap_or(u32::MAX);
            for n in neighbours(h) {
                if parent.contains_key(&n) || distance.get(&n).is_none_or(|dn| *dn != d + 1) {
                    continue;
                }
                if walkable(n) {
                    if found.is_none_or(|f| n < f) {
                        found = Some(n);
                        parent.insert(n, h);
                    }
                } else if openable(n) {
                    parent.insert(n, h);
                    next.push(n);
                }
            }
        }
        if let Some(reached) = found {
            let mut open = Vec::new();
            let mut at = parent[&reached];
            loop {
                open.push(at);
                if at == start {
                    break;
                }
                at = parent[&at];
            }
            open.reverse();
            return Some(Side { open, reached });
        }
        next.sort_unstable();
        next.dedup();
        frontier = next;
        if frontier.is_empty() {
            break;
        }
    }
    None
}

/// What keeps a door neighbour from being a way through.
fn in_the_way(
    elevation: &crate::plan::ElevationPlan,
    hex: i32,
    free: &[Verdict],
    walls: &BTreeSet<i32>,
) -> &'static str {
    let h = hex as usize;
    if elevation.placements.iter().any(|p| {
        p.hex == hex && p.role != Role::Door && crate::plan::effective_blocking(p.role, p.blocking)
    }) {
        "a blocking object"
    } else if elevation.footprints.hexes.contains(&hex) {
        "a furniture footprint"
    } else if elevation.input.blocked_hexes.contains(&hex) {
        "the slicer's blocked hexes"
    } else if free[h] == Verdict::OffGrid {
        "off the grid"
    } else if walls.contains(&hex) {
        "painted wall"
    } else {
        "ground that does not walk"
    }
}

/// Target B (crate notes, "Doors"): every inner door (a door that does not
/// teleport) of a painted elevation gets a way through its frame. A wall
/// blocker on the door's own hex is taken off. Of the three axes through
/// the door (a neighbour and the one opposite it), the one whose two sides
/// reach walkable ground of two different components is taken (then the
/// fewest hexes to open, then the lowest direction); each side may open up
/// to [`DOOR_SIDE_MAX`] hexes outwards that only a painted wall or the
/// sealing border keeps from walking (no object, no footprint, none of the
/// slicer's blocked hexes, on the grid, owned by the district). The opened
/// hexes and the door's own hex become walkable in the plan (the door
/// object still blocks while closed), so reach through links counts the
/// room behind it. A door whose sides are one component already, or that
/// has no two walkable sides, is left as it is and reported. Elevations
/// of the tile target are not touched. Returns the audit of every door.
pub(crate) fn door_passages(plan: &mut crate::plan::MapPlan) -> Vec<DoorAudit> {
    let mut audits = Vec::new();
    for e in 0..plan.elevations.len() {
        if plan.elevations[e].input.backdrop.is_none() {
            continue;
        }
        let inner = inner_doors(&plan.elevations[e].placements, plan.input.cells);
        let exits: BTreeSet<i32> = {
            let elevation = &plan.elevations[e];
            elevation
                .door_exits
                .iter()
                .map(|x| x.door_hex)
                .chain(elevation.links.iter().filter_map(|l| l.door_hex))
                .chain(elevation.town_exits.iter().filter_map(|t| t.door_hex))
                .collect()
        };
        let mut doors: Vec<(i32, String)> = plan.elevations[e]
            .placements
            .iter()
            .filter(|p| p.role == Role::Door && inner.contains(&p.hex) && !exits.contains(&p.hex))
            .map(|p| (p.hex, p.reference.clone()))
            .collect();
        doors.sort();
        doors.dedup_by_key(|d| d.0);
        if doors.is_empty() {
            continue;
        }
        let free = {
            let elevation = &plan.elevations[e];
            walk::verdicts(
                &plan.frame,
                elevation.input.sampler,
                plan.input.cells,
                &[],
                &elevation.options,
            )
            .0
        };
        let door_set: BTreeSet<i32> = doors.iter().map(|d| d.0).collect();
        let elevation = &mut plan.elevations[e];
        let mut walls: BTreeSet<i32> = elevation.wall_hexes.iter().copied().collect();
        let blocking: BTreeSet<i32> = elevation
            .placements
            .iter()
            .filter(|p| p.role != Role::Door && crate::plan::effective_blocking(p.role, p.blocking))
            .map(|p| p.hex)
            .collect();
        let slicer: BTreeSet<i32> = elevation.input.blocked_hexes.iter().copied().collect();
        let mut changed = false;
        for (door, reference) in doors {
            let wall_on_hex = walls.remove(&door);
            if wall_on_hex {
                changed = true;
            }
            let distance = steps_from(door, DOOR_SIDE_MAX as u32 + 1);
            let comps = crate::islands::components(|h| {
                elevation.walkable[h as usize] && !door_set.contains(&h)
            });
            let walkable = |h: i32| elevation.walkable[h as usize] && !door_set.contains(&h);
            let owned = |h: i32| elevation.owned.as_ref().is_none_or(|o| o[h as usize]);
            let openable = |h: i32| {
                !door_set.contains(&h)
                    && !blocking.contains(&h)
                    && !elevation.footprints.hexes.contains(&h)
                    && !slicer.contains(&h)
                    && free[h as usize] != Verdict::OffGrid
                    && owned(h)
            };
            // (opened hexes, different components, direction)
            let mut best: Option<(Vec<i32>, bool, u8)> = None;
            let mut sides_seen = [false; 6];
            for k in 0..3u8 {
                let (Ok(Some(a)), Ok(Some(b))) =
                    (HexGrid::neighbor(door, k), HexGrid::neighbor(door, k + 3))
                else {
                    continue;
                };
                let sa = door_side(a, &distance, &walkable, &openable);
                let sb = door_side(b, &distance, &walkable, &openable);
                sides_seen[k as usize] = sa.is_some();
                sides_seen[k as usize + 3] = sb.is_some();
                let (Some(sa), Some(sb)) = (sa, sb) else {
                    continue;
                };
                let apart = comps.of(sa.reached) != comps.of(sb.reached);
                let mut open: Vec<i32> = sa.open.iter().chain(&sb.open).copied().collect();
                open.sort_unstable();
                open.dedup();
                let better = match &best {
                    None => true,
                    Some((o, ap, _)) => (!apart, open.len()) < (!*ap, o.len()),
                };
                if better {
                    best = Some((open, apart, k));
                }
            }
            let (verdict, opened) = match best {
                Some((open, true, _)) => {
                    for &h in open.iter().chain([door].iter()) {
                        let i = h as usize;
                        elevation.walkable[i] = true;
                        elevation.verdicts[i] = Verdict::Walkable;
                        if h != door {
                            elevation.engine_blocked[i] = false;
                            elevation.placement_blocks[i] = false;
                            walls.remove(&h);
                            elevation.opened.insert(h);
                        }
                    }
                    changed = true;
                    (DoorVerdict::Joins, open)
                }
                Some((_, false, _)) => (DoorVerdict::AlreadyJoined, Vec::new()),
                None => {
                    let mut why: Vec<String> = Vec::new();
                    for (k, seen) in sides_seen.iter().enumerate() {
                        let Ok(Some(n)) = HexGrid::neighbor(door, k as u8) else {
                            why.push(format!("direction {k}: off the map"));
                            continue;
                        };
                        if *seen {
                            why.push(format!("direction {k}: hex {n} reaches walkable ground"));
                        } else {
                            why.push(format!(
                                "direction {k}: hex {n} ({}) reaches no walkable ground within {} \
                                 hexes",
                                in_the_way(elevation, n, &free, &walls),
                                DOOR_SIDE_MAX
                            ));
                        }
                    }
                    (DoorVerdict::NoTwoSides(why.join("; ")), Vec::new())
                }
            };
            audits.push(DoorAudit {
                elevation: e,
                reference,
                hex: door,
                wall_on_hex,
                verdict,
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
    audits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_far_doorstep_never_stands_on_an_island_too_small_to_stand_beside_its_grid() {
        let mut walkable = vec![false; crate::walk::HEXES];
        // A one-hex island and a row of ten hexes.
        walkable[100 * 200 + 50] = true;
        for c in 60..70 {
            walkable[100 * 200 + c] = true;
        }
        let ground = doorstep_ground(&walkable);
        assert!(!ground[100 * 200 + 50]);
        assert!((60..70).all(|c| ground[100 * 200 + c]));
    }

    #[test]
    fn a_door_grid_leaves_the_doorstep_of_an_ordinary_door_beside_it() {
        // A wall along column 101 with two doors in it: an ordinary door one
        // hex above a teleporting one. Walkable ground on both sides of the
        // wall: the ordinary door is the way through, so the hexes beside it
        // are its doorsteps and the teleporting door's grid keeps only its
        // own side hexes.
        let door = 100 * 200 + 101;
        let ordinary = 99 * 200 + 101;
        let mut walkable = vec![false; HEXES];
        for row in 90..110 {
            for col in 95..108 {
                walkable[(row * 200 + col) as usize] = col != 101;
            }
        }
        let grid: Vec<i32> = {
            let mut g: Vec<i32> = neighbours(door)
                .filter(|h| *h != ordinary && walkable[*h as usize])
                .collect();
            g.sort_unstable();
            g
        };
        let inner = BTreeSet::from([ordinary]);
        let kept = off_doorsteps(grid.clone(), door, &inner, &walkable);
        assert!(
            !kept.is_empty() && kept.len() < grid.len(),
            "{grid:?} -> {kept:?}"
        );
        for h in &kept {
            assert!(
                !neighbours(*h).any(|n| n == ordinary),
                "{h} is the ordinary door's doorstep"
            );
        }
        for h in grid.iter().filter(|h| !kept.contains(h)) {
            assert!(neighbours(*h).any(|n| n == ordinary));
        }
        // No ordinary door near: nothing changes.
        assert_eq!(
            off_doorsteps(grid.clone(), door, &BTreeSet::from([10]), &walkable),
            grid
        );
        // Ground on one side only (the wall's east side is solid): the
        // ordinary door is a second leaf, not a way through; the grid stays.
        let mut one_side = walkable.clone();
        for row in 90..110 {
            for col in 102..108 {
                one_side[(row * 200 + col) as usize] = false;
            }
        }
        let one_grid: Vec<i32> = grid
            .iter()
            .copied()
            .filter(|h| one_side[*h as usize])
            .collect();
        assert_eq!(
            off_doorsteps(one_grid.clone(), door, &inner, &one_side),
            one_grid
        );
    }

    #[test]
    fn rings_and_discs() {
        assert_eq!(hexes_around(STUB_ENTRY, 0, false), vec![STUB_ENTRY]);
        assert_eq!(hexes_around(STUB_ENTRY, 1, true).len(), 6);
        assert_eq!(hexes_around(STUB_ENTRY, 3, true).len(), 18);
        assert_eq!(hexes_around(STUB_ENTRY, 4, false).len(), 61);
        let ring: Vec<i32> = {
            let mut n: Vec<i32> = neighbours(STUB_ENTRY).collect();
            n.sort_unstable();
            n
        };
        assert_eq!(hexes_around(STUB_ENTRY, 1, true), ring);
    }

    fn frame() -> Frame {
        let projection = foundry_render::Projection::new(&foundry_render::Calibration::default())
            .expect("projection");
        let window = mir::MapWindow::from_center([1300.0, 1300.0], projection.tile_units());
        Frame::new(&window, &projection).expect("frame")
    }

    #[test]
    fn a_door_s_grid_stands_in_front_of_its_leaf_and_off_a_through_walk() {
        let frame = frame();
        let door = STUB_ENTRY;
        let mut walkable = vec![false; HEXES];
        for h in hexes_around(door, 4, false) {
            walkable[h as usize] = h != door;
        }
        let all: Vec<i32> = neighbours(door).collect();
        // Outward towards one neighbour: that hex alone is in front.
        let ahead = HexGrid::neighbor(door, 2).unwrap().unwrap();
        let c = frame.hex_centre_tile(door).unwrap();
        let a = frame.hex_centre_tile(ahead).unwrap();
        let d = [a[0] - c[0], a[1] - c[1]];
        let length = d[0].hypot(d[1]);
        let outward = Some([d[0] / length, d[1] / length]);
        let (front, cut) = front_of_door(&frame, door, outward, &walkable, all.clone(), None);
        assert_eq!(front, vec![ahead]);
        assert!(!cut, "open ground all round: a walker passes beside it");
        // Without a ray every walkable neighbour stays.
        let (every, _) = front_of_door(&frame, door, None, &walkable, all.clone(), None);
        assert_eq!(every.len(), 6);
        // A one-hex corridor through the hex in front: it is a through walk.
        let mut corridor = vec![false; HEXES];
        let behind = HexGrid::neighbor(ahead, 1).unwrap().unwrap();
        let beyond = HexGrid::neighbor(ahead, 3).unwrap().unwrap();
        for h in [ahead, behind, beyond] {
            corridor[h as usize] = true;
        }
        let (front, cut) = front_of_door(&frame, door, outward, &corridor, vec![ahead], None);
        assert_eq!(front, vec![ahead]);
        assert!(cut);
    }

    #[test]
    fn a_door_grid_and_its_arrival_side_stay_out_of_a_locked_inner_room() {
        // A main hall (a disc of 6 steps) and, through an inner door on
        // one of its rim hexes, a small room (a disc of 1 step) beyond.
        let frame = frame();
        let hall = STUB_ENTRY;
        let mut walkable = vec![false; HEXES];
        for h in hexes_around(hall, 6, false) {
            walkable[h as usize] = true;
        }
        let inner = HexGrid::step(hall, 0, 7).unwrap();
        let room = HexGrid::step(hall, 0, 9).unwrap();
        walkable[inner as usize] = true;
        for h in hexes_around(room, 1, false) {
            walkable[h as usize] = true;
        }
        let barriers = BTreeSet::from([inner]);
        let primary = primary_component(&walkable, &barriers);
        assert!(primary[hall as usize]);
        assert!(!primary[room as usize], "the room behind the inner door");
        // Without the barrier the room joins the hall.
        let joined = primary_component(&walkable, &BTreeSet::new());
        assert!(joined[room as usize]);
        // A teleport door on the hall's rim next to the room: its outward
        // ray points into the room, yet its grid stays in the hall.
        let door = (0..6u8)
            .filter_map(|o| HexGrid::neighbor(inner, o).ok().flatten())
            .find(|h| {
                !walkable[*h as usize]
                    && neighbours(*h).any(|n| primary[n as usize])
                    && neighbours(*h).any(|n| walkable[n as usize] && !primary[n as usize])
            })
            .expect("a wall hex between the hall and the room");
        let all: Vec<i32> = neighbours(door).filter(|h| walkable[*h as usize]).collect();
        let c = frame.hex_centre_tile(door).unwrap();
        let r = frame.hex_centre_tile(room).unwrap();
        let d = [r[0] - c[0], r[1] - c[1]];
        let length = d[0].hypot(d[1]);
        let outward = Some([d[0] / length, d[1] / length]);
        let (front, _) = front_of_door(
            &frame,
            door,
            outward,
            &walkable,
            all.clone(),
            Some(&primary),
        );
        assert!(!front.is_empty());
        assert!(front.iter().all(|h| primary[*h as usize]), "{front:?}");
        let (unruled, _) = front_of_door(&frame, door, outward, &walkable, all, None);
        assert!(unruled.iter().any(|h| !primary[*h as usize]), "{unruled:?}");
    }

    #[test]
    fn a_door_side_opens_outwards_only_and_at_most_two_hexes() {
        let door = 100 * 200 + 100;
        let distance = steps_from(door, DOOR_SIDE_MAX as u32 + 1);
        let line = |d: u8, n: i32| HexGrid::step(door, d, n).unwrap();
        // Walkable right beside the door: nothing to open.
        let walk = [line(0, 1)];
        let side = door_side(line(0, 1), &distance, &|h| walk.contains(&h), &|_| true).unwrap();
        assert!(side.open.is_empty());
        assert_eq!(side.reached, line(0, 1));
        // Two openable hexes, then walkable ground: both opened, in order.
        let walk = [line(0, 3)];
        let side = door_side(line(0, 1), &distance, &|h| walk.contains(&h), &|_| true).unwrap();
        assert_eq!(side.open, vec![line(0, 1), line(0, 2)]);
        assert_eq!(side.reached, line(0, 3));
        // Three would be too many.
        let walk = [line(0, 4)];
        assert!(door_side(line(0, 1), &distance, &|h| walk.contains(&h), &|_| true).is_none());
        // Never back towards the door: ground behind it does not count.
        let walk = [line(3, 1)];
        assert!(door_side(line(0, 1), &distance, &|h| walk.contains(&h), &|_| true).is_none());
        // A neighbour nothing may open is no side.
        let walk = [line(0, 2)];
        assert!(door_side(line(0, 1), &distance, &|h| walk.contains(&h), &|_| false).is_none());
    }

    #[test]
    fn orientation_points_at_the_target() {
        for o in 0..6u8 {
            let next = HexGrid::neighbor(STUB_ENTRY, o).unwrap().unwrap();
            let far = HexGrid::step(STUB_ENTRY, o, 4).unwrap();
            assert_eq!(orientation_towards(STUB_ENTRY, next), o);
            assert_eq!(orientation_towards(STUB_ENTRY, far), o);
        }
    }

    #[test]
    fn far_doorstep_fallback_prefers_outward_main_component_before_dropping_outward() {
        let frame = frame();
        let door = STUB_ENTRY;
        // Outward points along direction 1; opposite (behind the door) is direction 4.
        let ahead = HexGrid::step(door, 1, 9).unwrap();
        let behind = HexGrid::step(door, 4, 6).unwrap();
        let c = frame.hex_centre_tile(door).unwrap();
        let a = frame.hex_centre_tile(ahead).unwrap();
        let d = [a[0] - c[0], a[1] - c[1]];
        let length = d[0].hypot(d[1]);
        let outward = Some([d[0] / length, d[1] / length]);

        // Disconnected 19-hex island behind the door (6 steps away) and a
        // larger 37-hex main component in front of the door (9 steps away).
        let mut walkable = vec![false; HEXES];
        for h in hexes_around(behind, 2, false) {
            walkable[h as usize] = true;
        }
        let main_centre = HexGrid::step(door, 1, 12).unwrap();
        let main_hexes = hexes_around(main_centre, 3, false);
        for &h in &main_hexes {
            walkable[h as usize] = true;
        }
        assert!(
            HexGrid::lattice_distance(door, behind).unwrap()
                < main_hexes
                    .iter()
                    .map(|&h| HexGrid::lattice_distance(door, h).unwrap())
                    .min()
                    .unwrap()
        );

        let (grid, steps, note) =
            far_doorstep_fallback(&frame, door, outward, &walkable, 16, "test.esm:000001")
                .expect("fallback finds main outward ground");
        assert!(
            grid.iter().all(|h| main_hexes.contains(h)),
            "expected grids on outward main component, got {grid:?}"
        );
        assert_eq!(steps, 9);
        let note = note.expect("report note emitted when grids move off closer island");
        assert!(note.contains("outward main component"), "{note}");

        // Without any ground in the outward half-plane within reach, the
        // fallback drops `outward` and falls back to the island behind.
        let mut behind_only = vec![false; HEXES];
        for h in hexes_around(behind, 2, false) {
            behind_only[h as usize] = true;
        }
        let (grid, steps, note) =
            far_doorstep_fallback(&frame, door, outward, &behind_only, 16, "test.esm:000002")
                .expect("drops outward when none exists ahead");
        assert_eq!(steps, 4);
        assert!(note.is_none(), "unchanged from any-side search: {note:?}");
        assert!(!grid.is_empty());
    }
}
