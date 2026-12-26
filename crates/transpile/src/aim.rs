//! Who shoots at all (contracts 14.166): the hit chance of people, and what
//! a weapon too heavy costs the player (contracts 14.204).
//!
//! In a fight the engine asks a critter's chance twice. Below its AI
//! packet's least chance *with* distance it comes nearer; below it *without*
//! distance it runs for the rest of the fight, cornered it stands. In the
//! source nobody runs because the enemy wears good armour: its people shoot,
//! badly. So the layer's program `mzzzzaim` ([`crate::codegen`], `aim`)
//! answers the engine's question. For everybody but the player:
//!
//! - **without distance**, which decides nothing but running, the chance is
//!   at least [`STAND`]. Those who run for other reasons still do (nearly
//!   dead, crippled, blind), and so do cowards: friendly ones by their
//!   packet, which asks more than [`STAND`], enemies by [`cowards`];
//! - **with distance**, the chance that is rolled, only the engine's penalty
//!   for a weapon too heavy is given back. The source's people have none.
//!   Turrets get only [`TURRETS_GET_BACK`] of it.
//!
//! The player only gets [`PLAYER_GETS_BACK`] of that penalty, for the weapon
//! in the hand he attacks with; the rest is the engine's number.

use std::collections::BTreeSet;

use crate::ir::{FormKey, Module, PlacedKind, PlacedObject};

/// The hook at every hit chance: the roll, the AI's questions, previews.
pub const HOOK: &str = "HOOK_TOHIT";
/// Its procedure.
pub const CHANCE: &str = "chance";

/// The least chance without distance. The packets the layer borrows ask 10,
/// 25 or 34, the coward's asks 90: the number only has to lie between.
pub const STAND: i32 = 80;
/// The engine's cap of a hit chance.
pub const CAP: i32 = 95;
/// What the engine takes off for each point of strength a weapon misses.
pub const PER_STRENGTH: i32 = 20;
/// What a turret is given back for each of them: [`PER_STRENGTH`] would be
/// all of the penalty, 0 none of it. Half is the owner's choice for now
/// (2026-12-25), for both games: a question of difficulty, for with all of
/// it back turrets hit three times of four, with none hardly ever.
pub const TURRETS_GET_BACK: i32 = 10;
/// What the player is given back for each of them, in both games:
/// [`PER_STRENGTH`] would be all of the penalty, 0 none of it. Half is the
/// owner's choice (2026-12-25, "original, softened"): the source only widens
/// the shot a little.
pub const PLAYER_GETS_BACK: i32 = 10;

/// The PIDs whose critters are all cowards by the source's record
/// (confidence 0), sorted. Enemies all share one packet, so the packet does
/// not tell them. A prototype somebody braver shares is left out.
pub fn cowards(module: &Module, objects: &[PlacedObject]) -> Vec<u32> {
    pids(objects, |base| {
        let ai = module.actors.get(base).and_then(|actor| actor.ai);
        ai.is_some_and(|ai| ai.confidence == 0)
    })
}

/// The PIDs whose critters are all turrets, sorted: robots by the source's
/// record that cannot move ([`TURRETS_GET_BACK`]).
pub fn turrets(module: &Module, objects: &[PlacedObject]) -> Vec<u32> {
    pids(objects, |base| module.turrets.contains(base))
}

/// The PIDs all of whose placed critters have a base that `is` one.
fn pids(objects: &[PlacedObject], is: impl Fn(&FormKey) -> bool) -> Vec<u32> {
    let mut ones = BTreeSet::new();
    let mut others = BTreeSet::new();
    for object in objects.iter().filter(|o| o.kind == PlacedKind::Critter) {
        let Some(pid) = object.pid else { continue };
        if object.base.as_ref().is_some_and(&is) {
            ones.insert(pid);
        } else {
            others.insert(pid);
        }
    }
    ones.difference(&others).copied().collect()
}
