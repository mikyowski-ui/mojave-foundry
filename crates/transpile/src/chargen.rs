//! Character creation's menus (contracts 11.20): a source campaign can run
//! character creation from its opening quest (a name menu, a face menu, a
//! S.P.E.C.I.A.L. machine or book, tag skills, traits). Each of those calls opens
//! the engine's character editor (`mod_character_editor`, SPEC-024a
//! Revision 9) on the player's sheet, until the player has left it once
//! with Done; later calls do nothing.

use crate::build::Pass;
use crate::ir::{
    ActorValue, Call, Expr, Func, FuncId, Global, GlobalPurpose, RefExpr, Script, SimId, SimKind,
    Stmt, VarRef, VarTy, visit,
};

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

/// The sub of the "figure waits to be renewed" global.
const FIGURE_SUB: u32 = 0x00e2_0001;

/// The global that is 1 from a change of the player's sex until the figure
/// shows it (contracts 14.150).
pub fn figure_global() -> SimId {
    SimId::new(SimKind::Global, crate::ir::FormKey::converter(), FIGURE_SUB)
}

/// The sub of the "tag skills are chosen" global.
const TAGS_SUB: u32 = 0x00e2_0002;

/// The sub of the first "proposed tag skill" global; the other two follow.
const PROPOSAL_SUB: u32 = 0x00e2_0003;

/// The global that is 1 once the choice of tag skills has had its editor
/// (contracts 14.186).
pub fn tags_global() -> SimId {
    SimId::new(SimKind::Global, crate::ir::FormKey::converter(), TAGS_SUB)
}

/// The global of the tag skill proposed for `slot` (0 to 2): the engine
/// skill and 1, or 0 (contracts 14.186).
pub fn proposal_global(slot: u32) -> SimId {
    SimId::new(
        SimKind::Global,
        crate::ir::FormKey::converter(),
        PROPOSAL_SUB + slot,
    )
}

/// Whether `name` opens a character creation menu.
pub fn is_menu(name: &str) -> bool {
    MENUS.contains(&name)
}

/// Adds the done global when some code opens a character creation menu, and
/// the figure's when some code can change the player's sex (build pass).
pub(crate) fn compile(pass: &mut Pass<'_>) {
    let (mut menu, mut sex) = (false, false);
    let (mut tags, mut proposed) = (false, false);
    for (_, body) in visit::module_bodies(pass.module) {
        for call in visit::calls_in_stmts(body) {
            if let Func::Known(id) = &call.func {
                menu |= is_menu(id.name());
                tags |= id.name() == "SetTagSkills";
                proposed |= id.name() == "SetPlayerTagSkill";
                sex |= id.name() == "SexChange";
            }
        }
    }
    let mut add = |id: SimId, name: &str| {
        pass.module.globals.entry(id.clone()).or_insert(Global {
            id,
            purpose: GlobalPurpose::Actor,
            name: name.to_owned(),
            ty: VarTy::Int,
            initial: 0,
        });
    };
    if menu {
        add(done_global(), "CHARGEN_DONE");
    }
    if menu || sex {
        add(figure_global(), "CHARGEN_FIGURE");
    }
    if tags {
        add(tags_global(), "CHARGEN_TAGS");
    }
    if tags && proposed {
        for slot in 0..3 {
            add(
                proposal_global(slot),
                &format!("CHARGEN_PROPOSAL{}", slot + 1),
            );
        }
    }
    if menu {
        pass.module.scripts.values_mut().for_each(revisit);
    }
}

/// A door back into character creation (contracts 14.156) is a script that
/// offers the menus again behind the buttons of a message box. What the
/// player picks there opens the editor although creation is done; a menu
/// that follows by itself stays closed, the editor having shown everything;
/// and the script takes nothing from the player that the editor cannot
/// give back.
fn revisit(script: &mut Script) {
    let mut buttons: Vec<VarRef> = Vec::new();
    for block in &script.blocks {
        button_vars(&block.body, &mut buttons);
    }
    if buttons.is_empty() {
        return;
    }
    let mut found = false;
    for block in &mut script.blocks {
        found |= open_picked(&mut block.body, &buttons, false);
    }
    if found {
        for block in &mut script.blocks {
            keep(&mut block.body);
        }
    }
}

/// The variables the script keeps the pressed button in.
fn button_vars(stmts: &[Stmt], out: &mut Vec<VarRef>) {
    for stmt in stmts {
        match stmt {
            Stmt::Set(var, Expr::Call(call)) if name_of(call) == "GetButtonPressed" => {
                out.push(var.clone());
            }
            Stmt::If { arms, otherwise } => {
                arms.iter().for_each(|(_, body)| button_vars(body, out));
                button_vars(otherwise, out);
            }
            _ => {}
        }
    }
}

/// Makes every menu the player picks by a button (`picked`: inside an arm
/// that asks for one) open the editor, and says whether there was one.
/// The source's S.P.E.C.I.A.L. points are such a menu here: the editor is
/// where they are placed.
fn open_picked(stmts: &mut Vec<Stmt>, buttons: &[VarRef], picked: bool) -> bool {
    let mut found = false;
    let mut out = Vec::with_capacity(stmts.len());
    for mut stmt in stmts.drain(..) {
        match &mut stmt {
            Stmt::If { arms, otherwise } => {
                let mut asked = picked;
                for (cond, body) in arms {
                    let mut vars = Vec::new();
                    visit::vars_in_expr(cond, &mut |v| vars.push(v.clone()));
                    asked |= vars.iter().any(|v| buttons.contains(v));
                    found |= open_picked(body, buttons, asked);
                }
                found |= open_picked(otherwise, buttons, asked);
            }
            Stmt::Call(call) if picked => {
                let points = name_of(call).eq_ignore_ascii_case("SetSPECIALPoints");
                if points && let Some(menu) = FuncId::named("ShowSPECIALBookMenu") {
                    call.func = Func::Known(menu);
                }
                if is_menu(name_of(call)) {
                    found = true;
                    let set = |id: SimId, v| Stmt::Set(VarRef::Global(id), Expr::Int(v));
                    let done = |v| set(done_global(), v);
                    // The choice of tags too is open again, and afterwards
                    // made (14.186).
                    let tags = |v| set(tags_global(), v);
                    // The tags' own menu marks itself (or stays asked).
                    let own = matches!(&stmt, Stmt::Call(c) if name_of(c) == "SetTagSkills");
                    out.extend([done(0), tags(0), stmt, done(1)]);
                    if !own {
                        out.push(tags(1));
                    }
                    continue;
                }
            }
            _ => {}
        }
        out.push(stmt);
    }
    *stmts = out;
    found
}

/// Drops what a door takes from the player before the menus are used
/// again: the S.P.E.C.I.A.L. and skills set back, perks removed, and the
/// experience "given back" that was never taken.
fn keep(stmts: &mut Vec<Stmt>) {
    stmts.retain_mut(|stmt| match stmt {
        Stmt::If { arms, otherwise } => {
            arms.iter_mut().for_each(|(_, body)| keep(body));
            keep(otherwise);
            true
        }
        Stmt::Call(call) => !takes(call),
        _ => true,
    });
}

fn takes(call: &Call) -> bool {
    let player = matches!(call.on, Some(RefExpr::Player));
    match name_of(call) {
        "RemovePerk" => true,
        "RewardXP" => matches!(call.args.first(), Some(Expr::Var(_))),
        "SetActorValue" => {
            player
                && matches!(call.args.first(), Some(Expr::Int(av))
                    if ActorValue(u32::try_from(*av).unwrap_or(u32::MAX)).stat().is_some())
        }
        _ => false,
    }
}

fn name_of(call: &Call) -> &str {
    match &call.func {
        Func::Known(id) => id.name(),
        Func::Unsupported { name } => name,
    }
}
