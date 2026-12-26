//! New Vegas's companions are knocked out, not killed (contracts 14.225).
//!
//! In the source whoever is the player's teammate cannot die outside
//! hardcore mode, whatever his record's essential flag says: at the end of
//! his hit points he falls, and he gets up again. The layer plays the game
//! outside hardcore mode everywhere (`IsHardcore` is 0), so the rule always
//! holds. Fallout 3's companions die, there and here.
//!
//! - **Who** is the scripts' word: whoever is in the party now
//!   (`SetPlayerTeammate`). One sent away, or one who has turned on the
//!   player, is out of it and dies as anybody does.
//! - **A hit** that would kill him leaves him one hit point. For hits of the
//!   engine's that is the word of the program `mzzhelp` on
//!   [`crate::helpers::HIT_HOOK`]; damage the layer's own programs do is
//!   held back where they do it (`codegen::companions`).
//! - **Whoever has one hit point left lies.** In a fight `mzzhelp` takes him
//!   out of it at the start of the next turn, whosever it is, and lays him
//!   down with the engine's sleep: nobody has him for an enemy any more, no
//!   clock wakes him, and it is saved with the game. The engine's own
//!   knockout would not do: its clock ends it in the middle of a fight.
//! - **He gets up** when the fight is over, outside one after [`LIES`], with
//!   [`RISES_WITH`] of his hit points; or at once when somebody heals him.

use crate::build::Pass;
use crate::ir::{FormKey, Global, GlobalPurpose, SimId, SimKind, VarTy};
use crate::source::SimSource;

/// The game whose companions are knocked out (owner's decision).
const GAME: &str = "falloutnv";

/// How long he lies outside a fight, in ticks. The records do not say it (no
/// game setting of that name is stored); players' notes give ten seconds for
/// the engine's default.
pub const LIES: i32 = 100;

/// The hit points he gets up with, per cent of all. From the same notes, not
/// from a record. After a fight the companions' own scripts then heal them
/// (`OnCombatEnd`, `ResetHealth`), so it is what is left outside of one.
pub const RISES_WITH: i32 = 30;

/// Since when the companion lies, in game time; 0 while he does not.
pub fn fallen_global(base: &FormKey) -> SimId {
    SimId::new(SimKind::Global, base.clone(), 0x0002_031A)
}

/// Whether this game's companions are knocked out.
pub fn are_knocked_out(source: &SimSource) -> bool {
    source.game == GAME
}

/// Allocates what is kept of each companion, and what the hook program is
/// made for ([`crate::deaths::Deaths::hired`]).
pub fn compile(pass: &mut Pass<'_>) {
    let hired: Vec<FormKey> = (pass.module.deaths.hired.iter())
        .filter(|base| !pass.module.immobile.contains(base))
        .cloned()
        .collect();
    if hired.is_empty() {
        return;
    }
    crate::helpers::fight_globals(pass);
    for base in hired {
        let id = fallen_global(&base);
        let name = pass.module.actors.get(&base);
        let name = name.and_then(|a| a.editor_id.clone());
        let global = Global {
            id: id.clone(),
            purpose: GlobalPurpose::Fallen,
            name: crate::ir::global_name(&name.unwrap_or_else(|| base.to_string())),
            ty: VarTy::Int,
            initial: 0,
        };
        pass.module.globals.insert(id, global);
    }
}
