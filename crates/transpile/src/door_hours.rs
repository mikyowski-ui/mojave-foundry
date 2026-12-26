//! The doors a person's packages lock and unlock (a middle pass after
//! [`crate::lock_pairs`]; contracts 14.141).
//!
//! A package can lock or unlock doors where it begins, where it ends and
//! when its place is reached. Which doors it means is not in the records:
//! read are those of the package's indoor cell with a lock that the person,
//! or a faction of theirs, owns, from either side; where nobody owns one, the
//! only lock on the cell's own side.
//!
//! What holds is the last event of the person's day, worked out from the
//! hour and the conditions: the person need not be on the player's map
//! ([`DoorHours`]). From inside such a door always opens ([`Module::inner_sides`]).
//!
//! [`Module::inner_sides`]: crate::ir::Module::inner_sides

use std::collections::{BTreeMap, BTreeSet};

use crate::build::Pass;
use crate::ir::{
    ActorRun, Anchor, Call, CmpOp, Cond, DoorHours, Expr, FormKey, Func, FuncId, Global,
    GlobalPurpose, HexAt, LockEvents, PlacedKind, RefExpr, RefUses, RunSlot, Shift, ShiftPlace,
    SimId, SimKind, VarTy, global_name,
};
use crate::source::SourceDoor;

/// The bits of a package's general flags that lock a door: where it begins,
/// where it ends, at its place.
const LOCKS: [u32; 3] = [0x08, 0x10, 0x20];

/// The same for "unlock".
const UNLOCKS: [u32; 3] = [0x40, 0x80, 0x100];

/// Any of them.
const ANY: u32 = 0x1f8;

/// A lock only its key opens.
const KEY_ONLY: u8 = 255;

/// [`away_global`]'s place among the converter's own globals.
const AWAY_SUB: u32 = 0x00e4_0001;

/// Whether the player is away from the maps with a door inside that people
/// lock: 1 until they enter one, and from when they leave it. A game saved on
/// such a map holds 0, so its loading is no coming in.
pub fn away_global() -> SimId {
    SimId::new(SimKind::Global, FormKey::converter(), AWAY_SUB)
}

/// `Module::door_hours` and `Module::inner_sides`.
pub(crate) fn compile(pass: &mut Pass<'_>) {
    let bases: Vec<FormKey> = pass.module.runs.keys().cloned().collect();
    for base in bases {
        let Some(who) = the_one(pass, &base) else {
            continue;
        };
        let run = pass.module.runs[&base].clone();
        let doors = doors_of(pass, &base, &who, &run);
        if doors.is_empty() {
            continue;
        }
        let shifts: Vec<Shift> = run
            .slots
            .iter()
            .filter(|slot| !slot.script_only)
            .map(|slot| shift(pass, &who, slot))
            .collect();
        crate::state::dead_global(pass, &who);
        for (side, inner) in doors {
            if let Some(inner) = inner
                && !shares_a_side(pass, &inner)
            {
                pass.module.inner_sides.insert(inner);
            }
            keep_state(pass, &side);
            let place = pass.module.door_hours.iter().filter(|h| h.door == side);
            let id = crate::runtime_state::door_hours_global(&side, place.count() as u32);
            let name = format!(
                "HOURS_{}_{}",
                crate::package_bus::label(pass, &who),
                crate::package_bus::label(pass, &side)
            );
            pass.module.globals.entry(id.clone()).or_insert(Global {
                id: id.clone(),
                purpose: GlobalPurpose::Runtime,
                name: global_name(&name),
                ty: VarTy::Int,
                initial: 0,
            });
            crate::package_bus::need_ref(pass, &who);
            pass.module.door_hours.push(DoorHours {
                who: who.clone(),
                door: side,
                state: id,
                awake: awake(&who),
                shifts: shifts.clone(),
            });
        }
    }
    let module = &mut *pass.module;
    module.door_hours.sort_by(|a, b| a.state.cmp(&b.state));
    let inner = |h: &DoorHours| !module.lock_pairs.contains_key(&h.door);
    if module.door_hours.iter().any(inner) {
        module.globals.entry(away_global()).or_insert(Global {
            id: away_global(),
            purpose: GlobalPurpose::Runtime,
            name: "RT_HOURS_AWAY".to_owned(),
            ty: VarTy::Int,
            initial: 1,
        });
    }
}

/// The only placed reference of a base with such a package.
fn the_one(pass: &Pass<'_>, base: &FormKey) -> Option<FormKey> {
    let [who] = pass.module.actors.get(base)?.placements.as_slice() else {
        return None;
    };
    let slots = &pass.module.runs.get(base)?.slots;
    (slots.iter().any(|slot| flags(pass, slot) & ANY != 0)).then(|| who.clone())
}

fn flags(pass: &Pass<'_>, slot: &RunSlot) -> u32 {
    pass.source
        .packages
        .get(&slot.package.form)
        .map_or(0, |p| p.flags)
}

/// The doors: the side that keeps the lock state, and the side that is
/// inside, for a door with two.
fn doors_of(
    pass: &Pass<'_>,
    base: &FormKey,
    who: &FormKey,
    run: &ActorRun,
) -> BTreeMap<FormKey, Option<FormKey>> {
    let source = pass.source;
    let home = source.refs.get(who).and_then(|r| r.cell.clone());
    let cells: BTreeSet<&FormKey> = run
        .slots
        .iter()
        .filter(|slot| !slot.script_only && flags(pass, slot) & ANY != 0)
        .filter_map(|slot| match source.package_cells.get(&slot.package.form) {
            Some(cell) => cell.as_ref(),
            // Near where the person is, or was placed.
            None => home.as_ref(),
        })
        .collect();
    let theirs = |owner: &Option<FormKey>| {
        owner
            .as_ref()
            .is_some_and(|o| o == base || run.factions.contains(o))
    };
    let mut sides: BTreeMap<FormKey, Vec<(&FormKey, &SourceDoor)>> = BTreeMap::new();
    for cell in cells {
        let here = || {
            source
                .cell_doors
                .iter()
                .filter(move |(form, door)| door.cell == *cell && locked_side(pass, form).is_some())
        };
        let mut caught: Vec<_> = here()
            .filter(|(_, door)| theirs(&door.owner) || theirs(&door.other_owner))
            .collect();
        if caught.is_empty() {
            caught = here()
                .filter(|(_, door)| {
                    door.owner.is_none() && door.lock.is_some_and(|level| level < KEY_ONLY)
                })
                .collect();
            if caught.len() != 1 {
                continue;
            }
        }
        for (form, door) in caught {
            if let Some(side) = locked_side(pass, form) {
                sides.entry(side).or_default().push((form, door));
            }
        }
    }
    sides
        .into_iter()
        .map(|(side, caught)| {
            let mut two = caught.iter().filter(|(_, door)| door.other.is_some());
            let inner = match caught.len() {
                // Theirs from this side; else it is somebody's on the other.
                1 => two.find(|(_, door)| theirs(&door.owner) || door.lock.is_some()),
                // A way between two of their places: home is inside.
                _ => two.find(|(_, door)| Some(&door.cell) == home.as_ref()),
            };
            let inner = inner.map(|(form, _)| (*form).clone());
            (side, inner)
        })
        .collect()
}

/// The side of a door that keeps its lock state, when the build placed that
/// side as a door that is locked.
fn locked_side(pass: &Pass<'_>, door: &FormKey) -> Option<FormKey> {
    let side = pass.module.lock_pairs.get(door).or_else(|| {
        let other = pass.source.cell_doors.get(door)?.other.as_ref()?;
        // Its own side has no lock here: a script moves the player in.
        pass.module.lock_pairs.get(other)
    });
    let side = side.unwrap_or(door);
    let lock = pass.module.locks.get(side)?;
    (lock.locked_bit && lock.kind == PlacedKind::Door).then(|| side.clone())
}

/// Whether the other side of a door already counts as the inner one.
fn shares_a_side(pass: &Pass<'_>, door: &FormKey) -> bool {
    pass.source
        .cell_doors
        .get(door)
        .and_then(|d| d.other.as_ref())
        .is_some_and(|other| pass.module.inner_sides.contains(other))
}

/// The state of an inner door's lock, which a pair has already.
fn keep_state(pass: &mut Pass<'_>, door: &FormKey) {
    crate::package_bus::need_ref(pass, door);
    if let Some(entry) = pass.module.refs.get_mut(door) {
        entry.why.insert(RefUses::LOCK);
    }
    let id = crate::runtime_state::lock_state_global(door);
    let name = global_name(&format!("LOCK_{}", crate::package_bus::label(pass, door)));
    pass.module.globals.entry(id.clone()).or_insert(Global {
        id,
        purpose: GlobalPurpose::Runtime,
        name,
        ty: VarTy::Int,
        initial: 1,
    });
}

fn asks(name: &str, who: &FormKey) -> Cond {
    let Some(id) = FuncId::named(name) else {
        return Cond::True;
    };
    Cond::Cmp {
        lhs: Expr::Call(Box::new(Call {
            func: Func::Known(id),
            on: Some(RefExpr::Placed(who.clone())),
            args: Vec::new(),
        })),
        op: CmpOp::Eq,
        rhs: Expr::Int(0),
    }
}

/// The dead and those who are not there do nothing.
fn awake(who: &FormKey) -> Cond {
    Cond::All(vec![asks("GetDead", who), asks("GetDisabled", who)])
}

fn shift(pass: &Pass<'_>, who: &FormKey, slot: &RunSlot) -> Shift {
    let flags = flags(pass, slot);
    let event = |n: usize| {
        if flags & LOCKS[n] != 0 {
            Some(true)
        } else {
            (flags & UNLOCKS[n] != 0).then_some(false)
        }
    };
    let mut schedule = slot.schedule;
    if schedule.hour >= 0 && schedule.duration_hours <= 0 {
        // Done once, and over when it is done.
        schedule.duration_hours = 1;
    }
    // Another program asks it: the person is named.
    let condition = crate::conversation::map_on(&slot.condition, &|on| match on {
        Some(RefExpr::SelfRef) => Some(RefExpr::Placed(who.clone())),
        other => other.clone(),
    });
    Shift {
        schedule,
        condition,
        events: LockEvents {
            begins: event(0),
            ends: event(1),
            there: event(2),
        },
        places: slot
            .places
            .iter()
            .filter_map(|place| {
                let at = match &place.anchor {
                    Anchor::Hex(at) => *at,
                    Anchor::Ref(r) => spot(pass, r, &place.map)?,
                    Anchor::Editor => spot(pass, who, &place.map)?,
                    Anchor::Current | Anchor::Player => return None,
                };
                Some(ShiftPlace {
                    map: place.map.clone(),
                    at,
                    radius: place.radius,
                })
            })
            .collect(),
    }
}

fn spot(pass: &Pass<'_>, reference: &FormKey, map: &str) -> Option<HexAt> {
    let object = pass.placed.get(reference)?.iter().find(|o| o.map == map)?;
    Some(HexAt {
        elevation: object.elevation,
        hex: object.hex,
    })
}
