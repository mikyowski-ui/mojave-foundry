//! Whom a script just sent to the next map comes in by the door (contracts
//! 14.221).
//!
//! A person on several maps is there as copies, and at a map entry the copy
//! a package shows stands at its place already ([`SlotPresence::enter`]).
//! That is right for somebody whose day took them there, and wrong for one
//! the player just talked to: the player follows through the same door and
//! finds them at the far end of the map.
//!
//! So the row of the map such a one leaves is marked ([`SlotPresence::sent`]):
//! the program notes when they are through the door and from which map
//! ([`crate::actor_state::DUE_IN_AV`], [`crate::actor_state::CAME_FROM_AV`]).
//! The row of the map they go to has, for each map next door, the door they
//! come in by and the time the way from it takes ([`SlotPresence::ways_in`]).
//! A player who enters within that time finds them at the door, walking.

use std::collections::{BTreeMap, BTreeSet};

use crate::build::Pass;
use crate::ir::{
    ActorRun, FormKey, HexAt, PackageKind, RunSlot, Runner, SimId, SlotPresence, WayIn,
};
use crate::long_ways::Ground;
use crate::patrol_legs::HEX_TICKS;

/// Whether a script's package with this slot sends its owner on foot.
fn sends(slot: &RunSlot, given: &BTreeSet<SimId>) -> bool {
    given.contains(&slot.package)
        && slot.kind == PackageKind::Travel
        && slot.runner == Runner::Travel
}

/// The door of `map` somebody who left `from` by the door at `left` comes in
/// by: its other side, else the door there nearest to `goal`.
fn door_in(pass: &Pass<'_>, from: &str, left: HexAt, map: &str, goal: HexAt) -> Option<HexAt> {
    let exits = &pass.slice.exits;
    let back = || {
        let list = exits.get(map).into_iter().flatten();
        list.filter(|(_, _, to)| to == from)
    };
    let other: Option<&FormKey> = exits
        .get(from)?
        .iter()
        .find(|(_, at, to)| *at == left && to == map)
        .and_then(|(door, _, _)| pass.source.door_pairs.get(door));
    back()
        .find(|(door, _, _)| Some(door) == other)
        .or_else(|| {
            back().min_by_key(|(_, at, _)| {
                (
                    at.elevation != goal.elevation,
                    vault_formats::geometry::HexGrid::lattice_distance(
                        at.hex as i32,
                        goal.hex as i32,
                    )
                    .unwrap_or(i32::MAX),
                    at.hex,
                )
            })
        })
        .map(|(_, at, _)| *at)
}

/// Marks the rows of one slot.
fn mark(pass: &Pass<'_>, grounds: &BTreeMap<(String, u8), Ground>, rows: &mut [SlotPresence]) {
    let leaving: Vec<(usize, String, HexAt)> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| !row.here && !row.stays && row.with.is_none())
        .filter_map(|(i, row)| Some((i, row.map.clone(), row.door?)))
        .collect();
    let mut sent = BTreeSet::new();
    for row in rows.iter_mut().filter(|r| r.here && r.with.is_none()) {
        let Some(goal) = row.enter else { continue };
        let ground = grounds.get(&(row.map.clone(), goal.elevation));
        for (i, from, left) in &leaving {
            let Some(at) = door_in(pass, from, *left, &row.map, goal) else {
                continue;
            };
            let steps = ground
                .filter(|_| at.elevation == goal.elevation)
                .and_then(|g| g.steps(at.hex, goal.hex));
            if let Some(steps) = steps.filter(|s| *s > 0) {
                row.ways_in.push(WayIn {
                    from: from.clone(),
                    at,
                    ticks: steps * HEX_TICKS,
                });
                sent.insert(*i);
            }
        }
    }
    for i in sent {
        rows[i].sent = true;
    }
}

/// Marks the presence rows of the packages some script gives (`given`).
pub(crate) fn find(
    pass: &Pass<'_>,
    grounds: &BTreeMap<(String, u8), Ground>,
    given: &BTreeSet<SimId>,
    run: &mut ActorRun,
) {
    for (i, slot) in run.slots.iter_mut().enumerate() {
        if !sends(slot, given) {
            continue;
        }
        mark(pass, grounds, &mut slot.presence);
        for reference in &mut run.references {
            if let Some(rows) = reference.slots.get_mut(i) {
                mark(pass, grounds, rows);
            }
        }
    }
}
