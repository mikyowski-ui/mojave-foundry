//! Creatures that are bolted down (contracts 14.122): turrets on floors and
//! ceilings, eyes in walls, computers, plants that spit.
//!
//! Who is one is the source's word: the flag [`FLAG_IMMOBILE`] of the
//! creature record that supplies the model group of the actor's templates
//! (`crate::source`, `SimSource::immobile`). People carry the same bit in
//! their own records with another meaning (wandering merchants of New Vegas
//! have it), so only creatures count.
//!
//! Such an actor never walks:
//!
//! - its own program has no walk: every walking word of it is taken out when
//!   the program is finished (`codegen`), so no package, conversation or
//!   patrol moves it, whatever a later rule adds; it follows nobody, gets no
//!   presence copies' journeys and joins no party. `MoveTo` stays: that
//!   places a thing, it does not walk;
//! - in a fight the engine walks whoever cannot shoot from where he stands,
//!   and heeds the packet's `distance=stay` of party members only. So the
//!   layer's program `mzzzhold` ([`crate::codegen`], `immobile`) shuts the
//!   hexes around the creature for the length of its own turn, with things
//!   that stop feet and neither shots nor sight, and takes them away at the
//!   turn's end. No other critter acts meanwhile, so none ever meets one;
//! - a hit does not push it.

use std::collections::BTreeSet;

use vault_formats::geometry::HexGrid;

use crate::build::Pass;
use crate::ir::{
    FormKey, Global, GlobalPurpose, Module, PlacedKind, PlacedObject, Runner, SimId, SimKind, VarTy,
};

/// The creature flag "immobile" of an `ACBS`.
pub const FLAG_IMMOBILE: u32 = 0x0080_0000;

/// The hook at the start and the end of each turn, and of the fight.
pub const TURN_HOOK: &str = "HOOK_COMBATTURN";
/// Its procedure.
pub const TURN: &str = "turn";
/// The hook at a hit, before the damage is dealt.
pub const HIT_HOOK: &str = "HOOK_COMBATDAMAGE";
/// Its procedure.
pub const HIT: &str = "hit";

/// The prototype of what shuts a hex: the base game's own unseen blocking
/// hex, which stops critters and lets light, sight and shots through. The
/// layer places none on a map, so one found there is the program's.
pub const BLOCKER: u32 = 0x0200_0043;

/// Hexes of one elevation, and of a map's three.
pub const HEXES: i32 = 40_000;
/// See [`HEXES`].
pub const MAP_HEXES: i32 = 3 * HEXES;

/// The global that says where hexes are shut: 0 nowhere, else
/// `map * MAP_HEXES + elevation * HEXES + hex + 1` of the creature. It is
/// set before the first is shut and cleared after the last is open, so what
/// is left over is found again, also in a loaded game.
pub fn shut_global() -> SimId {
    SimId::new(SimKind::Global, FormKey::new("layer", 0), 0x0002_0300)
}

/// Whether `object` is a placed creature of `module` that cannot move.
pub fn is_one(module: &Module, object: &PlacedObject) -> bool {
    object.kind == PlacedKind::Critter
        && object
            .base
            .as_ref()
            .is_some_and(|base| module.immobile.contains(base))
}

/// The PIDs whose critters are all immobile, sorted. A prototype somebody
/// mobile shares is left out (the layer's looks keep them apart).
pub fn pids(module: &Module, objects: &[PlacedObject]) -> Vec<u32> {
    let mut held = BTreeSet::new();
    let mut free = BTreeSet::new();
    for object in objects.iter().filter(|o| o.kind == PlacedKind::Critter) {
        let Some(pid) = object.pid else { continue };
        if is_one(module, object) {
            held.insert(pid);
        } else {
            free.insert(pid);
        }
    }
    held.difference(&free).copied().collect()
}

/// A creature with a door beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct BesideDoor {
    /// The map's number.
    pub map: u32,
    /// The creature's elevation.
    pub elevation: u8,
    /// Its hex.
    pub hex: u32,
    /// The side the door is on.
    pub side: u8,
}

/// Where a door stands beside a creature that cannot move. A route asks who
/// stands on a hex and takes the first answer; that is the door, which a
/// robot opens. There the hexes behind the door are shut too.
pub fn beside_doors(module: &Module, objects: &[PlacedObject]) -> Vec<BesideDoor> {
    let doors: BTreeSet<(&str, u8, u32)> = objects
        .iter()
        .filter(|o| o.kind == PlacedKind::Door)
        .map(|o| (o.map.as_str(), o.elevation, o.hex))
        .collect();
    let mut out = BTreeSet::new();
    for object in objects.iter().filter(|o| is_one(module, o)) {
        for side in 0..6 {
            if let Ok(Some(next)) = HexGrid::neighbor(object.hex as i32, side)
                && doors.contains(&(object.map.as_str(), object.elevation, next as u32))
            {
                out.insert(BesideDoor {
                    map: object.map_number,
                    elevation: object.elevation,
                    hex: object.hex,
                    side,
                });
            }
        }
    }
    out.into_iter().collect()
}

/// Allocates the global when the slice places such a creature.
pub fn compile(pass: &mut Pass<'_>) {
    let placed = pass
        .placed
        .values()
        .flatten()
        .any(|o| o.pid.is_some() && is_one(pass.module, o));
    if placed {
        let id = shut_global();
        pass.module.globals.insert(
            id.clone(),
            Global {
                id,
                purpose: GlobalPurpose::Held,
                name: "SHUT_HEXES".to_owned(),
                ty: VarTy::Int,
                initial: 0,
            },
        );
    }
}

/// What a package of a creature that cannot move runs: one that follows
/// somebody waits (a follower is also put beside the player, or sent through
/// doors, without a step).
pub fn runner(runner: Runner) -> Runner {
    match runner {
        Runner::Follow => Runner::Wait,
        other => other,
    }
}
