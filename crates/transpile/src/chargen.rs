//! Character creation's menus (contracts 11.20): a source campaign can run
//! character creation from its opening quest (a name menu, a face menu, a
//! S.P.E.C.I.A.L. machine or book, tag skills, traits). Each of those calls opens
//! the engine's character editor (`mod_character_editor`, SPEC-024a
//! Revision 9) on the player's sheet, until the player has left it once
//! with Done; later calls do nothing.

use crate::build::Pass;
use crate::ir::{Func, Global, GlobalPurpose, SimId, SimKind, VarTy, visit};

/// The source functions that open a character creation menu.
pub const MENUS: &[&str] = &[
    "GetPlayerName",
    "ShowRaceMenu",
    "ShowLoveTesterMenuParams",
    "SetTagSkills",
    "ShowTraitMenu",
    "ShowTraitSelectMenu",
    "ShowSPECIALBookMenu",
];

/// The source engine's menu code of the race and sex menu (`MenuMode
/// 1036`), which `ShowRaceMenu` opens. A `MenuMode` block of it runs with
/// the `GameMode` blocks: the editor word waits until the editor closes,
/// so the block runs on the program's next tick, after the menu.
pub const RACE_MENU: i64 = 1036;

/// The sub of the "character creation done" global.
const DONE_SUB: u32 = 0x00e2_0000;

/// The global set to 1 when the player leaves the editor with Done.
pub fn done_global() -> SimId {
    SimId::new(SimKind::Global, crate::ir::FormKey::converter(), DONE_SUB)
}

/// Whether `name` opens a character creation menu.
pub fn is_menu(name: &str) -> bool {
    MENUS.contains(&name)
}

/// Adds the done global when some code opens a character creation menu
/// (build pass).
pub(crate) fn compile(pass: &mut Pass<'_>) {
    let used = visit::module_bodies(pass.module)
        .into_iter()
        .any(|(_, body)| {
            visit::calls_in_stmts(body)
                .iter()
                .any(|c| matches!(&c.func, Func::Known(id) if is_menu(id.name())))
        });
    if !used {
        return;
    }
    let id = done_global();
    pass.module.globals.entry(id.clone()).or_insert(Global {
        id,
        purpose: GlobalPurpose::Actor,
        name: "CHARGEN_DONE".to_owned(),
        ty: VarTy::Int,
        initial: 0,
    });
}
