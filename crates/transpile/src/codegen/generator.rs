//! The generator of one program: expressions, conditions, variables,
//! references and statements (spec 5.4, 5.8, 5.10). Function calls are in
//! `calls.rs`; the per-construct procedures in `dialogue.rs`, `world.rs`,
//! `quest.rs`, `packages.rs` and `programs.rs`.

use std::collections::{BTreeMap, BTreeSet};

use super::activation::OwnKey;
use super::asm::{Proc, ProgramAsm};
use super::words::{self as hw};
use crate::diag::{Category, Diag};
use crate::ir::{
    BinOp, CheckSettings, CmpOp, Cond, Expr, FormKey, Module, RefExpr, SimId, Stmt, TextId, UnOp,
    VarRef, VarTy,
};
use crate::lowered::{Counts, LowerFacts, Outcome, SectionCounts};
use crate::numbering::{Numbering, ProgramKey, derived};
use crate::texts::LABELS;

/// The value type of an expression on the stack. Objects are integers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ty {
    Int,
    Float,
    Str,
}

/// The report section a count goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Section {
    Dialogue,
    Scripts,
    Quests,
    State,
    Terminals,
    Packages,
}

/// A persisted reference value (spec 5.8): 0 none, -1 the player, -2 the
/// running object, k > 0 slot k.
pub(crate) type RefCode = i32;

/// System locals of every object program (spec 5.4). A critter program's
/// begin after the engine's: its local `n` here is the instance's
/// [`ENGINE`](locals::ENGINE)` + n` (`ProgramAsm::reserve_locals`).
pub(crate) mod locals {
    /// The first locals of a critter's script are the engine's, not ours.
    /// Fallout 2 keeps the person's reaction to the player there (SPEC-006,
    /// "Initial NPC reaction"): 0 the number, 1 its category, 2 whether it
    /// is worked out, 3 the sign reputation counts with. The engine fills
    /// them at the first trade, and writes 1 to local 0 when the player
    /// attacks the critter (SPEC-009 section 3.4). No critter program reads
    /// or writes them (`codegen::check_locals`).
    pub const ENGINE: u32 = 4;
    pub const SLOT: u32 = 0;
    pub const INIT: u32 = 1;
    pub const TALKED: u32 = 2;
    pub const FLAGS: u32 = 3;
    pub const LAST_GM: u32 = 4;
    /// The first runner local of a critter program (spec 7.4).
    pub const PKG: u32 = 5;
    pub const PHASE: u32 = 6;
    /// The door hex an instance of an actor with presence copies walks to
    /// before it hides (spec 7.6, [`LEAVING`]).
    pub const GOAL: u32 = 7;
    pub const NEXT: u32 = 8;
    pub const STUCK: u32 = 9;
    pub const ANCHOR: u32 = 10;
    pub const SCRIPTPKG: u32 = 11;
    pub const EVP: u32 = 12;
    /// A terminal's unlocked flag (spec 9.1), after the system locals.
    pub const UNLOCKED: u32 = 5;
    /// System locals of an object program.
    pub const OBJECT: u32 = 5;
    /// The `L_FLAGS` bit of a critter program's inactive state
    /// (`SetUnconscious 1`): it stands still and does nothing until woken
    /// (bit 1 is "in combat"; 2 and 4 are spec 5.4's trigger and hostile).
    pub const INACTIVE: i32 = 8;
    /// The `L_FLAGS` bit of a line `Say` floated whose `SayToDone` blocks
    /// have not run yet.
    pub const SAY_DONE: i32 = 16;
    /// The unit of the floated line's topic in `L_FLAGS` (its high half
    /// holds the topic's float index + 1 while [`SAY_DONE`] is set).
    pub const SAID_TOPIC_UNIT: i32 = 65_536;
    /// The `L_FLAGS` bit of an actor gone through a hub exit on its home
    /// map (hidden until its slot ends; `packages` notes, "Hubs").
    pub const AWAY: i32 = 32;
    /// The `L_FLAGS` bit of a presence copy shown at a hub arrival; for an
    /// actor with presence copies (spec 7.6), of every instance the
    /// presence rule shows (cleared when it hides it).
    pub const HERE: i32 = 64;
    /// The `L_FLAGS` bit of a shown instance of an actor with presence
    /// copies walking to the door in [`GOAL`], to hide there (spec 7.6).
    pub const LEAVING: i32 = 128;
    /// The `L_FLAGS` bit of a selected package that has completed: its
    /// `End` event ran when its runner reached its goal (`codegen::packages`,
    /// "Completion"), so a later switch away from it does not run it again.
    /// Cleared when another slot is selected.
    pub const DONE: i32 = 256;
    /// The `L_FLAGS` bit set at map entry until the critter's first tick,
    /// which applies its group state and presence rule again: on a map
    /// loaded from its saved state the engine ignores
    /// `set_obj_visibility` until the load ends, `map_enter_p_proc`
    /// included.
    pub const ENTERED: i32 = 512;
    /// The `L_FLAGS` bit of a dead person whose death has run (the `_DEAD`
    /// flag, the count, the `OnDeath` blocks), in a fight or by script, or
    /// who was placed dead: nothing runs it again (`codegen::deaths`).
    pub const DIED: i32 = 1024;
    /// The `L_FLAGS` bit of an actor whose script switches him off, once
    /// his `GameMode` blocks have run (14.176). `LAST_GM` does not tell: a
    /// map entry sets it.
    pub const PASSED: i32 = 2048;
    /// System and runner locals of a critter program.
    pub const CRITTER: u32 = 13;
}

/// What every program's generator shares.
pub(crate) struct Ctx<'a> {
    pub module: &'a Module,
    pub numbers: &'a Numbering,
    pub facts: &'a LowerFacts,
    pub settings: CheckSettings,
    /// Object-script variables stored in campaign globals: (script, index)
    /// to the owner reference whose global holds it.
    pub hoisted: BTreeMap<(SimId, u32), FormKey>,
    /// The codes each `ref` variable can hold, module-wide.
    pub ref_codes: BTreeMap<VarRef, BTreeSet<RefCode>>,
    /// The things made for `ref` variables ([`super::made`]).
    pub made: BTreeMap<VarRef, super::made::Made>,
    /// The scripts whose calls make nobody ([`super::made::held_back`]).
    pub held_back: Vec<super::made::HeldBack>,
    /// What each `ref` variable can hold ([`crate::ref_flow`]).
    pub flow: crate::ref_flow::RefFlow,
    /// The placed references whose base runs each script.
    pub running: BTreeMap<SimId, Vec<FormKey>>,
    /// `ref` variables that only ever hold the action reference of the
    /// block that reads them ([`passing_refs`]), by (script, index): they
    /// are temporaries holding the object itself.
    pub passing: BTreeSet<(SimId, u32)>,
    /// Group of each parent reference.
    pub group_of_parent: BTreeMap<FormKey, SimId>,
    /// Groups of each child reference, with the opposite flag.
    pub groups_of_child: BTreeMap<FormKey, Vec<(SimId, bool)>>,
    /// Source units per hex of a map with no spacing of its own
    /// ([`crate::ir::SimConfig::units_per_hex`], else
    /// [`crate::packages::UNITS_PER_HEX`]).
    pub units_per_hex: i32,
    /// Source units per hex of each map, by stem
    /// ([`crate::ir::SimConfig::units_per_hex_on`], rounded): `GetDistance`
    /// returns hex distances times the spacing of the map it runs on.
    pub units_by_map: BTreeMap<String, i32>,
    /// The layer's message boxes with buttons as readers
    /// ([`super::readers::message_book`]), by message.
    pub message_readers: BTreeMap<SimId, super::readers::MessageReader>,
    /// Actor bases another program's code may activate (`X.Activate`,
    /// `use_obj`): their programs get a `use_p_proc` that runs their
    /// `OnActivate` blocks with that program's object as the action
    /// reference.
    pub activated: BTreeSet<FormKey>,
    /// Placed objects belonging to each program, as indices into
    /// `facts.placement.objects`. Built once in [`Ctx::new`] so
    /// [`Gen::own_references`] and [`Gen::program_maps`] do not rescan the
    /// whole placement table on every call.
    pub objects_by_program: BTreeMap<ProgramKey, Vec<usize>>,
    /// The references some trigger volume waits for ([`super::look_again`]).
    pub waited_for: BTreeSet<FormKey>,
}

impl<'a> Ctx<'a> {
    pub fn new(module: &'a Module, numbers: &'a Numbering, facts: &'a LowerFacts) -> Self {
        let walk = crate::numbering::Walk::module(module);
        let mut hoisted = BTreeMap::new();
        for var in &walk.vars {
            if let VarRef::Hoisted {
                owner,
                script,
                index,
                ..
            } = var
            {
                hoisted
                    .entry((script.clone(), *index))
                    .or_insert_with(|| owner.clone());
            }
        }
        // A watched item script's variables live in globals of their own
        // (`crate::item_events`): the item watcher has no instance locals.
        for script in module.item_scripts.values() {
            for var in module.scripts.get(script).map_or(&[][..], |s| &s.vars) {
                if numbers
                    .global(&crate::item_events::var_global(script, var.index))
                    .is_some()
                {
                    hoisted
                        .entry((script.clone(), var.index))
                        .or_insert_with(|| script.form.clone());
                }
            }
        }
        // Reference codes, to a fixed point through copies.
        let mut ref_codes: BTreeMap<VarRef, BTreeSet<RefCode>> = BTreeMap::new();
        let mut copies: Vec<(VarRef, VarRef)> = Vec::new();
        for (var, value) in &walk.sets {
            if var_ty(var) != Some(VarTy::Ref) {
                continue;
            }
            let entry = ref_codes.entry((*var).clone()).or_default();
            match value {
                Expr::Ref(RefExpr::Var(other)) | Expr::Var(other) => {
                    copies.push(((*var).clone(), other.clone()));
                }
                // Stored as the player or none ([`Gen::ref_code`]).
                Expr::Ref(RefExpr::Action) => {
                    entry.insert(-1);
                }
                other => {
                    if let Some(code) = static_code(other, numbers) {
                        entry.insert(code);
                    }
                }
            }
        }
        spread(&mut ref_codes, &copies);
        let mut group_of_parent = BTreeMap::new();
        let mut groups_of_child: BTreeMap<FormKey, Vec<(SimId, bool)>> = BTreeMap::new();
        for (id, group) in &module.groups {
            group_of_parent.insert(id.form.clone(), id.clone());
            for (child, opposite) in &group.children {
                groups_of_child
                    .entry(child.clone())
                    .or_default()
                    .push((id.clone(), *opposite));
            }
        }
        let settings = module.settings.clone();
        let mut activated = activated(module, numbers, &walk, &ref_codes);
        // An actor another object's activation activates (`XAPR`).
        activated.extend(
            module
                .activations
                .parents
                .keys()
                .filter_map(|form| critter_base(numbers, form)),
        );
        let mut objects_by_program: BTreeMap<ProgramKey, Vec<usize>> = BTreeMap::new();
        for (i, object) in facts.placement.objects.iter().enumerate() {
            let key = if object.kind == crate::ir::PlacedKind::Critter {
                object.base.clone().map(ProgramKey::Critter)
            } else {
                crate::numbering::object_key(module, facts, object)
            };
            if let Some(key) = key {
                objects_by_program.entry(key).or_default().push(i);
            }
        }
        let mut running: BTreeMap<SimId, Vec<FormKey>> = BTreeMap::new();
        for object in &facts.placement.objects {
            if let (Some(base), Some(reference)) = (&object.base, &object.reference)
                && let Some(script) = script_of(module, facts, base)
            {
                let list = running.entry(script.clone()).or_default();
                if list.last() != Some(reference) {
                    list.push(reference.clone());
                }
            }
        }
        let flow = crate::ref_flow::RefFlow::of(
            module,
            &crate::ref_flow::Env {
                linked: &|r| linked_target(module, facts, r),
                running: &|s| running.get(s).cloned().unwrap_or_default(),
                activators: &module.activators,
            },
        );
        // The things scripts make, and the variables that take them.
        let maps_of = |script: &SimId, on: &Option<RefExpr>| -> BTreeSet<u32> {
            let own = RefExpr::SelfRef;
            let env = crate::ref_flow::Env {
                linked: &|r| linked_target(module, facts, r),
                running: &|s| running.get(s).cloned().unwrap_or_default(),
                activators: &module.activators,
            };
            flow.references(script, on.as_ref().unwrap_or(&own), &env)
                .iter()
                .flat_map(|r| facts.placement.of_reference(r))
                .map(|o| o.map_number)
                .collect()
        };
        let held_back = super::made::held_back(module, numbers);
        let made = super::made::made_things(module, numbers, &copies, &held_back, &maps_of);
        for (var, made) in &made {
            let numbers = made.numbers.iter().map(|n| *n as RefCode);
            ref_codes.entry(var.clone()).or_default().extend(numbers);
        }
        spread(&mut ref_codes, &copies);
        Self {
            held_back,
            made,
            module,
            numbers,
            facts,
            settings,
            hoisted,
            ref_codes,
            flow,
            running,
            passing: passing_refs(module),
            group_of_parent,
            groups_of_child,
            units_per_hex: crate::packages::UNITS_PER_HEX,
            units_by_map: BTreeMap::new(),
            message_readers: BTreeMap::new(),
            activated,
            objects_by_program,
            waited_for: super::look_again::waited_for(module, facts),
        }
    }
}

/// The script a base runs, actor or object.
fn script_of<'m>(module: &'m Module, facts: &'m LowerFacts, base: &FormKey) -> Option<&'m SimId> {
    facts
        .base_scripts
        .get(base)
        .or_else(|| module.actors.get(base).and_then(|a| a.script.as_ref()))
}

/// A reference's linked reference: the placement index's, else the
/// module's (`Module::linked`).
fn linked_target(module: &Module, facts: &LowerFacts, of: &FormKey) -> Option<FormKey> {
    facts
        .placement
        .of_reference(of)
        .find_map(|o| o.linked_ref.clone())
        .or_else(|| module.linked.get(of).cloned())
}

/// The `ref` variables `set X to GetActionRef` alone writes, where every
/// block that names one names it first in such a `set`: who used or entered
/// an object is no reference known at build time, so it has no code to
/// store, and no later run needs the value.
fn passing_refs(module: &Module) -> BTreeSet<(SimId, u32)> {
    let mut passing = BTreeSet::new();
    let mut kept = BTreeSet::new();
    for script in module.scripts.values() {
        for block in &script.blocks {
            let mut sets: Vec<(&VarRef, bool)> = Vec::new();
            sets_in(&block.body, &mut sets);
            let mut seen = BTreeSet::new();
            crate::ir::visit::vars_in_stmts(&block.body, &mut |var| {
                let VarRef::Local {
                    script,
                    index,
                    ty: VarTy::Ref,
                } = var
                else {
                    return;
                };
                let key = (script.clone(), *index);
                let set = sets.iter().find(|(target, _)| std::ptr::eq(*target, var));
                let first = seen.insert(key.clone());
                match set {
                    Some((_, true)) => {
                        passing.insert(key);
                    }
                    None if !first => {}
                    _ => {
                        kept.insert(key);
                    }
                }
            });
        }
    }
    passing.retain(|key| !kept.contains(key));
    passing
}

/// Every `set` target of a statement list, and whether it takes the action
/// reference.
pub(crate) fn sets_in<'s>(stmts: &'s [Stmt], out: &mut Vec<(&'s VarRef, bool)>) {
    for stmt in stmts {
        match stmt {
            Stmt::Set(var, value) => {
                out.push((var, matches!(value, Expr::Ref(RefExpr::Action))));
            }
            Stmt::If { arms, otherwise } => {
                arms.iter().for_each(|(_, body)| sets_in(body, out));
                sets_in(otherwise, out);
            }
            Stmt::Call(_) | Stmt::Return => {}
        }
    }
}

/// The base of a placed critter with a slot.
fn critter_base(numbers: &Numbering, form: &FormKey) -> Option<FormKey> {
    numbers
        .slots
        .get(form)
        .and_then(|s| s.placed.as_ref())
        .filter(|o| o.kind == crate::ir::PlacedKind::Critter)
        .and_then(|o| o.base.clone())
}

/// The actor bases an `Activate` of another program's code may reach: a
/// placed reference it names, the references a `ref` variable it runs on
/// can hold, and, for one run on a variable or a linked reference, every
/// linked reference the slice's code reads.
fn activated(
    module: &Module,
    numbers: &Numbering,
    walk: &crate::numbering::Walk<'_>,
    ref_codes: &BTreeMap<VarRef, BTreeSet<RefCode>>,
) -> BTreeSet<FormKey> {
    let critter_base = |form: &FormKey| critter_base(numbers, form);
    let mut out = BTreeSet::new();
    for call in &walk.calls {
        let crate::ir::Func::Known(id) = &call.func else {
            continue;
        };
        if id.name() != "Activate" {
            continue;
        }
        match &call.on {
            None | Some(RefExpr::SelfRef | RefExpr::Player | RefExpr::Action) => {}
            Some(RefExpr::Placed(form)) => out.extend(critter_base(form)),
            Some(RefExpr::Var(var)) => {
                for code in ref_codes.get(var).into_iter().flatten() {
                    if let Some((form, _)) = numbers.slots.iter().find(|(_, s)| s.k as i32 == *code)
                    {
                        out.extend(critter_base(form));
                    }
                }
                out.extend(module.linked.values().filter_map(critter_base));
            }
            Some(RefExpr::Linked(_)) => {
                out.extend(module.linked.values().filter_map(critter_base));
            }
        }
    }
    out
}

/// A variable's declared type.
pub(crate) fn var_ty(var: &VarRef) -> Option<VarTy> {
    match var {
        VarRef::Local { ty, .. } | VarRef::Quest { ty, .. } | VarRef::Hoisted { ty, .. } => {
            Some(*ty)
        }
        VarRef::Global(_) | VarRef::Temp(_) => None,
    }
}

/// The code of a reference value known at build time.
/// Every code a `ref` variable can hold into those that copy it (taker,
/// giver).
fn spread(codes: &mut BTreeMap<VarRef, BTreeSet<RefCode>>, copies: &[(VarRef, VarRef)]) {
    loop {
        let mut changed = false;
        for (to, from) in copies {
            let given = codes.get(from).cloned().unwrap_or_default();
            let entry = codes.entry(to.clone()).or_default();
            for code in given {
                changed |= entry.insert(code);
            }
        }
        if !changed {
            break;
        }
    }
}

fn static_code(expr: &Expr, numbers: &Numbering) -> Option<RefCode> {
    match expr {
        Expr::Ref(RefExpr::Player) => Some(-1),
        Expr::Ref(RefExpr::SelfRef) => Some(-2),
        Expr::Ref(RefExpr::Placed(form)) => numbers.slots.get(form).map(|s| s.k as i32),
        Expr::Int(0) => Some(0),
        _ => None,
    }
}

/// Where a variable lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Storage {
    Global(u32),
    Local(u32),
    Frame(u32),
}

/// A procedure temporary that stands for a variable.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum TempKey {
    /// `VarRef::Temp(n)`.
    Temp(u32),
    /// A variable a result script declares (a menu item's, an INFO's own,
    /// not its speaker's): it lives for one run of the script, so it is a
    /// temporary of the procedure that runs it; a `ref` one holds the
    /// object itself.
    Var(SimId, u32),
}

/// The context of the block being generated.
#[derive(Debug, Clone, Default)]
pub(crate) struct Scope {
    /// The program has a running object (`self_obj` is meaningful).
    pub has_self: bool,
    /// The temporary that records whether `Activate` ran (spec 5.5).
    pub activation: Option<u32>,
    /// Where a `return` of the source goes.
    pub return_label: Option<String>,
    /// `GetSecondsPassed`: a constant, or the temporary holding it.
    pub seconds: Option<u32>,
    pub seconds_const: f32,
    /// Inside a dialogue callback (barter allowed).
    pub dialogue: bool,
    /// Compiling the condition of a talk (an INFO's): the player's health
    /// that the engine cannot answer counts as lightly hurt, not whole
    /// (contracts 14.73).
    pub talk_condition: bool,
    /// The report owner.
    pub owner: String,
    /// The report section of statements and conditions.
    pub section: Option<Section>,
    /// Temporaries of `VarRef::Temp` and of result-script variables.
    pub temps: BTreeMap<TempKey, u32>,
    /// Inside a critter's `use_p_proc`: another object activated it.
    pub scripted_use: bool,
    /// Inside [`Gen::appearing`], which asks the triggers to look again
    /// itself.
    pub judging: bool,
    /// Inside a floated line's scripts (`fl_<t>`): a `Say` there is not
    /// lowered, so that a line cannot say itself.
    pub in_float: bool,
    /// Inside the result scripts of a line said in a talk window: the
    /// engine takes no attack there (`super::fights`).
    pub in_window: bool,
    /// Inside an object's scripted activation (`act_p`): the instance
    /// local holding the action reference (the actor another script, or
    /// the object's own, named).
    pub action_local: Option<u32>,
    /// There, the instance local with the action reference's number
    /// ([`Gen::act_code`]).
    pub action_code: Option<u32>,
    /// Inside a trigger volume's look for its movers: the temporary holding
    /// the one found, who is the action reference (nobody stepped, so the
    /// engine names no source object).
    pub action_mover: Option<u32>,
    /// Inside the lines a bystander stops a fight with (`super::fights`):
    /// `StopCombat` ends it for everybody.
    pub ends_fight: bool,
    /// Inside a critter's `talk_p_proc`: the player is the action
    /// reference (the engine runs it with no source object).
    pub action_player: bool,
    /// The blocks running are a body's `OnActivate`, before the search
    /// ([`super::bodies`]).
    pub searching: bool,
    /// The message boxes several blocks of the running event open, each with
    /// the temporary that says it has been shown ([`Gen::run_blocks`]).
    pub shown: BTreeMap<SimId, u32>,
    /// Inside a use with a weapon in hand, which is the hit: the temporary
    /// holding the weapon's animation type as the source's
    /// `GetWeaponAnimType` gives it, and the one holding its PID
    /// (`super::hit_by_use`, contracts 14.118).
    pub hit_weapon: Option<(u32, u32)>,
    /// Inside an `OnDeath` block: who killed (`super::deaths`).
    pub killer: Option<super::deaths::Killer>,
}

/// One program being generated.
pub(crate) struct Gen<'c, 'a> {
    pub ctx: &'c Ctx<'a>,
    pub key: ProgramKey,
    pub asm: ProgramAsm,
    /// The program's message list (row + 1).
    pub list: i32,
    /// The program's local layout: (script, variable index) to slot.
    pub local_vars: BTreeMap<(SimId, u32), u32>,
    /// The local count of the program's row.
    pub local_count: u32,
    /// The program's message file: id to source text.
    pub msgs: BTreeMap<i32, String>,
    msg_by_text: BTreeMap<String, i32>,
    next_msg: i32,
    pub counts: Counts,
    pub diags: Vec<Diag>,
    pub scope: Scope,
    /// The actor base of a critter program.
    pub actor: Option<FormKey>,
    /// Procedures generated on demand (group appliers), by name.
    pub pending_procs: BTreeSet<String>,
    /// What the procedures `mp_<n>` find the place of ([`super::made`]).
    pub place_subjects: Vec<RefExpr>,
    /// The explosions its code asks for ([`super::blasts`]).
    pub blast_sites: Vec<super::blasts::BlastSite>,
    /// Whom the procedures `mk_<n>` make: PID, program row, goods.
    pub made_people: Vec<(u32, i32, super::made::Kit)>,
    /// The speaker's dialogue, in a critter program.
    pub dialogue: Option<super::DialoguePlan>,
    /// Procedures made while another is open, added after it.
    pub polls: Vec<Proc>,
    /// Topics (plan indices) a `Say` floats from, generated as `fl_<t>`
    /// after the rest of a critter program.
    pub pending_floats: BTreeSet<(usize, Option<usize>)>,
    /// The `fl_<t>` procedures already emitted ([`Self::float_procs`]).
    pub floats_emitted: BTreeSet<(usize, Option<usize>)>,
    /// The critter program runs `SayToDone` blocks after a floated line.
    pub say_done_live: bool,
    /// The program's readers and their message file, when it has any.
    pub book: Option<super::readers::ReaderBook>,
    /// Compact code: every condition test frees the temporaries it took
    /// as soon as its branch is taken, so that a procedure's frame stops
    /// growing with the number of conditions it tests (a long `elseif`
    /// chain, a dialogue topic with many candidate INFOs). Only a program
    /// whose plain code would not fit the engine's stack is generated
    /// again this way ([`super::program`]), so every other program's bytes
    /// stay as they were.
    pub compact: bool,
    /// An object program's scripted activation (`act_p`): the instance
    /// local its caller stores the actor in.
    pub act_local: Option<u32>,
    /// The instance local with the number of who did it, in a program whose
    /// script asks for one who has a number (`Module::activators`).
    pub act_code: Option<u32>,
    /// A program of doors with a script and a lock: the instance local that
    /// says the activation running is the player's own step up to the door,
    /// which its lock stops (contracts 14.124); a script's goes through.
    pub step_local: Option<u32>,
    /// An object or terminal program whose `GameMode` runs on its own
    /// timer: the instance local that numbers the tick now due
    /// ([`Gen::arm_tick`]).
    pub tick_local: Option<u32>,
    /// The death local of a person some script can kill (`super::deaths`):
    /// 0, or the killer's number and what is done.
    pub doom_local: Option<u32>,
    /// Set while [`Self::object_there`] looks for somebody: who is only a
    /// hidden copy here is no object.
    who_is_there: bool,
    /// While the packages of somebody with copies are chosen: the local that
    /// says to answer as one who has come here ([`Self::pick_procedure`]).
    pub arrived: Option<u32>,
    /// While the first tick after a map entry decides who is there.
    pub first_tick: bool,
    /// The local with an own team lent to somebody guarded (`guards`).
    pub side_local: Option<u32>,
    /// Where somebody who may help the player stands in a fight
    /// (`super::helpers`).
    pub help_local: Option<u32>,
    /// The first of the two locals of an actor who lets a script's
    /// package go (`super::let_go`).
    pub ended_local: Option<u32>,
    /// The victims whose free `OnDeath` blocks run here, with the killer's
    /// number: `dk_f<n>` (`super::deaths`).
    pub free_deaths: Vec<(FormKey, i32)>,
    /// The locals an object program keeps its things' damage in
    /// (`super::destruction`).
    pub damage: Option<super::destruction::DamageLocals>,
    /// The local an object program keeps a thing's destroyed state in, for
    /// those with no global of it.
    pub destroyed: Option<u32>,
    /// A critter program with scripted conversations
    /// (`super::conversation`): its state and next-line-time locals.
    pub cv_local: Option<(u32, u32)>,
    /// The local of the game time at which a talk of the actor's own holds
    /// nobody any more (`super::conversation`, "Who talks stays").
    pub cv_limit: Option<u32>,
    /// While a sandbox shared by several references is written
    /// (`super::packages`): who draws from which hexes.
    pub(super) drawn: Option<Vec<super::packages::Drawn>>,
    /// A critter program with both a greeting of the player and
    /// `OnActivate` blocks: the greeting marks the talk it asks for
    /// (`super::conversation`, "The greeting mark").
    pub greet_mark: bool,
    /// A critter program with barks (`super::barks`): the first of its
    /// three timer locals.
    pub bk_local: Option<u32>,
    /// What this program's `ref` variables can hold ([`Gen::held`]), made
    /// on first use: `None` inside when the program runs no script of a
    /// base.
    flow: std::cell::OnceCell<Option<crate::ref_flow::RefFlow>>,
}

/// The fixed parameters of a program's own ticks: below a death's timer
/// (`super::deaths`), apart from the small numbers other events carry.
const TICK: i32 = 0x20_0000;
/// How many tick numbers there are before they repeat.
const TICK_NUMBERS: i32 = 1000;

impl<'c, 'a> Gen<'c, 'a> {
    pub fn new(ctx: &'c Ctx<'a>, key: ProgramKey, list: i32) -> Self {
        Self {
            ctx,
            key,
            asm: ProgramAsm::default(),
            list,
            local_vars: BTreeMap::new(),
            local_count: 0,
            msgs: BTreeMap::new(),
            msg_by_text: BTreeMap::new(),
            next_msg: 1100,
            counts: Counts::default(),
            diags: Vec::new(),
            scope: Scope::default(),
            actor: None,
            pending_procs: BTreeSet::new(),
            place_subjects: Vec::new(),
            blast_sites: Vec::new(),
            made_people: Vec::new(),
            dialogue: None,
            polls: Vec::new(),
            pending_floats: BTreeSet::new(),
            floats_emitted: BTreeSet::new(),
            say_done_live: false,
            compact: false,
            book: None,
            act_local: None,
            act_code: None,
            step_local: None,
            tick_local: None,
            doom_local: None,
            who_is_there: false,
            arrived: None,
            first_tick: false,
            side_local: None,
            help_local: None,
            ended_local: None,
            free_deaths: Vec::new(),
            damage: None,
            destroyed: None,
            cv_local: None,
            cv_limit: None,
            drawn: None,
            greet_mark: false,
            bk_local: None,
            flow: std::cell::OnceCell::new(),
        }
    }

    // ---- report ------------------------------------------------------------

    fn section_counts(&mut self, section: Section) -> &mut SectionCounts {
        match section {
            Section::Dialogue => &mut self.counts.dialogue,
            Section::Scripts => &mut self.counts.scripts,
            Section::Quests => &mut self.counts.quests,
            Section::State => &mut self.counts.state,
            Section::Terminals => &mut self.counts.terminals,
            Section::Packages => &mut self.counts.packages,
        }
    }

    /// Counts one item in `section`.
    pub fn count_in(&mut self, section: Section, outcome: Outcome, reason: &str) {
        let owner = self.scope.owner.clone();
        self.section_counts(section).count(outcome, reason, &owner);
    }

    /// Counts one item in the current scope's section.
    pub fn count(&mut self, outcome: Outcome, reason: &str) {
        let section = self.scope.section.unwrap_or(Section::Scripts);
        self.count_in(section, outcome, reason);
    }

    /// A lossy fallback: counted and written as a diagnostic.
    pub fn fallback(&mut self, reason: &str) {
        self.count(Outcome::Fallback, reason);
        let diag = Diag::warning(Category::DroppedFunction, reason.to_owned())
            .about(self.scope.owner.clone());
        self.diags.push(diag);
    }

    // ---- messages ----------------------------------------------------------

    /// A converter label's id (1 to 99), added to the program's file.
    pub fn label(&mut self, number: u32) -> i32 {
        if let Some((_, text)) = LABELS.iter().find(|(n, _)| *n == number) {
            self.msgs.insert(number as i32, (*text).to_owned());
        }
        number as i32
    }

    /// A message of the program's file at a chosen id.
    pub fn put_msg(&mut self, id: i32, text: String) {
        self.msgs.insert(id, text);
    }

    /// A message of the program's file with an allocated id (from 1100;
    /// equal texts share an id).
    pub fn msg(&mut self, text: &str) -> i32 {
        if let Some(&id) = self.msg_by_text.get(text) {
            return id;
        }
        let id = self.next_msg;
        self.next_msg += 1;
        if self.next_msg == 10_000 {
            // Dialogue owns 10000 up; continue past the INFO range.
            self.next_msg = 800_000;
        }
        self.msgs.insert(id, text.to_owned());
        self.msg_by_text.insert(text.to_owned(), id);
        id
    }

    /// The text of a [`TextId`].
    pub fn text(&self, id: TextId) -> String {
        self.ctx
            .module
            .texts
            .get(id.0 as usize)
            .map(|t| t.source.clone())
            .unwrap_or_default()
    }

    /// `message_str(list, id)`: pushes a string.
    pub fn message_str(&mut self, p: &mut Proc, id: i32) {
        p.push_i(self.list);
        p.push_i(id);
        p.host(hw::MESSAGE_STR);
    }

    /// `display_msg` of a label then a message.
    pub fn display(&mut self, p: &mut Proc, label: Option<u32>, id: i32) {
        match label {
            Some(label) => {
                let label = self.label(label);
                self.message_str(p, label);
                self.message_str(p, id);
                p.binary("add");
            }
            None => self.message_str(p, id),
        }
        p.host(hw::DISPLAY_MSG);
    }

    // ---- globals -----------------------------------------------------------

    /// A campaign global's index, or `None` (reported).
    pub fn global(&mut self, id: &SimId) -> Option<u32> {
        let index = self.ctx.numbers.global(id);
        if index.is_none() {
            self.fallback(&format!("no global for {id}"));
        }
        index
    }

    /// Pushes a campaign global's value.
    pub fn get_global(&mut self, p: &mut Proc, index: u32) {
        p.push_i(index as i32);
        p.host(hw::GLOBAL_VAR);
    }

    /// Sets a campaign global to the value `value` pushes.
    pub fn set_global_with(
        &mut self,
        p: &mut Proc,
        index: u32,
        value: impl FnOnce(&mut Self, &mut Proc),
    ) {
        p.push_i(index as i32);
        value(self, p);
        p.host(hw::SET_GLOBAL_VAR);
    }

    /// Sets a campaign global to a constant.
    pub fn set_global(&mut self, p: &mut Proc, index: u32, value: i32) {
        self.set_global_with(p, index, |_, p| p.push_i(value));
    }

    /// `global |= mask`.
    pub fn set_bits(&mut self, p: &mut Proc, index: u32, mask: i32) {
        self.set_global_with(p, index, |g, p| {
            g.get_global(p, index);
            p.push_i(mask);
            p.binary("bor");
        });
    }

    /// `global &= !mask`.
    pub fn clear_bits(&mut self, p: &mut Proc, index: u32, mask: i32) {
        self.set_global_with(p, index, |g, p| {
            g.get_global(p, index);
            p.push_i(!mask);
            p.binary("band");
        });
    }

    /// Pushes 1 when `global & mask` is not zero, else 0.
    pub fn test_bits(&mut self, p: &mut Proc, index: u32, mask: i32) {
        self.get_global(p, index);
        p.push_i(mask);
        p.binary("band");
        p.push_i(0);
        p.binary("ne");
    }

    /// Pushes an instance local.
    pub fn get_local(&mut self, p: &mut Proc, slot: u32) {
        p.push_i(slot as i32);
        p.host(hw::LOCAL_VAR);
    }

    /// Asks for the program's next tick in 10 ticks, and makes every tick
    /// asked for before it stale. The engine drops a timed event that falls
    /// due while the program waits in a modal screen or a talk (its queue
    /// entry is gone, the request is skipped), so this follows every word
    /// that can wait. Nothing for a program without a tick of its own.
    pub fn arm_tick(&mut self, p: &mut Proc) {
        let Some(slot) = self.tick_local else {
            return;
        };
        self.set_local_with(p, slot, |g, p| {
            g.get_local(p, slot);
            p.push_i(1);
            p.binary("add");
            p.push_i(TICK_NUMBERS);
            p.binary("mod");
        });
        self.self_obj(p);
        p.push_i(10);
        self.tick_param(p, slot);
        p.host(hw::ADD_TIMER_EVENT);
    }

    /// In `timed_event_p_proc`: jumps to `skip` unless this is the tick
    /// now due.
    pub fn unless_tick_due(&mut self, p: &mut Proc, skip: &str) {
        let Some(slot) = self.tick_local else {
            return;
        };
        p.branch_false(skip, |p| {
            p.host(hw::FIXED_PARAM);
            self.tick_param(p, slot);
            p.binary("eq");
        });
    }

    /// The fixed parameter of the tick now due.
    pub fn tick_param(&mut self, p: &mut Proc, slot: u32) {
        p.push_i(TICK);
        self.get_local(p, slot);
        p.binary("add");
    }

    /// Sets an instance local to the value `value` pushes.
    pub fn set_local_with(
        &mut self,
        p: &mut Proc,
        slot: u32,
        value: impl FnOnce(&mut Self, &mut Proc),
    ) {
        p.push_i(slot as i32);
        value(self, p);
        p.host(hw::SET_LOCAL_VAR);
    }

    /// Sets an instance local to a constant.
    pub fn set_local(&mut self, p: &mut Proc, slot: u32, value: i32) {
        self.set_local_with(p, slot, |_, p| p.push_i(value));
    }

    /// `game_time / 864000`: the game day.
    pub fn game_day(&mut self, p: &mut Proc) {
        p.host(hw::GAME_TIME);
        p.push_i(864_000);
        p.binary("div");
    }

    // ---- variables ---------------------------------------------------------

    /// The temporary key of a variable that lives in the procedure: a
    /// `Temp`, a variable of a result script this program has no local for,
    /// or one that only passes the action reference on ([`passing_refs`]).
    pub(crate) fn temp_key(&self, var: &VarRef) -> Option<TempKey> {
        match var {
            VarRef::Temp(n) => Some(TempKey::Temp(*n)),
            VarRef::Local { script, index, .. }
                if !self.local_vars.contains_key(&(script.clone(), *index))
                    && !self.ctx.hoisted.contains_key(&(script.clone(), *index))
                    && self
                        .ctx
                        .module
                        .scripts
                        .get(script)
                        .is_some_and(|s| matches!(s.kind, crate::ir::ScriptKind::Result(_))) =>
            {
                Some(TempKey::Var(script.clone(), *index))
            }
            VarRef::Local { script, index, .. }
                if self.ctx.passing.contains(&(script.clone(), *index))
                    && !self.ctx.hoisted.contains_key(&(script.clone(), *index)) =>
            {
                Some(TempKey::Var(script.clone(), *index))
            }
            _ => None,
        }
    }

    /// The temporary of a procedure variable, made on first use.
    fn temp_of(&mut self, p: &mut Proc, key: TempKey) -> u32 {
        if let Some(&slot) = self.scope.temps.get(&key) {
            return slot;
        }
        let slot = p.temp();
        p.keep(slot);
        self.scope.temps.insert(key, slot);
        slot
    }

    fn storage(&mut self, var: &VarRef) -> Option<Storage> {
        let numbers = self.ctx.numbers;
        if let Some(key) = self.temp_key(var) {
            return self.scope.temps.get(&key).copied().map(Storage::Frame);
        }
        match var {
            VarRef::Local { script, index, .. } => {
                if let Some(owner) = self.ctx.hoisted.get(&(script.clone(), *index))
                    && self.runs_owner(owner)
                {
                    return numbers
                        .global(&derived::hoisted(owner, *index))
                        .map(Storage::Global);
                }
                self.local_vars
                    .get(&(script.clone(), *index))
                    .copied()
                    .map(Storage::Local)
            }
            VarRef::Quest { quest, index, .. } => numbers
                .global(&derived::quest_var(quest, *index))
                .map(Storage::Global),
            VarRef::Global(id) => numbers.global(id).map(Storage::Global),
            VarRef::Hoisted { owner, index, .. } => numbers
                .global(&derived::hoisted(owner, *index))
                .map(Storage::Global),
            VarRef::Temp(_) => None,
        }
    }

    /// Whether this program runs for the owner of a hoisted variable (the
    /// reference other code names it of): an actor's or an object's program
    /// runs for the references of its base, so another base's program with
    /// the same script (a second reference sharing it: a robot and the
    /// mainframe it moves into) keeps the variable in its own instance
    /// locals; an owner the placement does not hold (an item script's
    /// watcher) and any other program read the global.
    fn runs_owner(&self, owner: &FormKey) -> bool {
        let base = match &self.key {
            ProgramKey::Critter(base) | ProgramKey::Object { base, .. } => base,
            _ => return true,
        };
        let mut placed = self.ctx.facts.placement.of_reference(owner).peekable();
        if placed.peek().is_none() {
            return true;
        }
        placed.any(|o| o.base.as_ref() == Some(base))
    }

    /// The stored type of a variable: a `GLOB`'s from the module.
    fn stored_ty(&self, var: &VarRef) -> VarTy {
        match var {
            VarRef::Global(id) => self
                .ctx
                .numbers
                .globals
                .get(id)
                .map_or(VarTy::Int, |g| g.global.ty),
            other => var_ty(other).unwrap_or(VarTy::Int),
        }
    }

    /// The engine clock a source global stands for: the game-time globals
    /// the source engine keeps current (`GameHour`, `GameDay`,
    /// `GameMonth`, `GameDaysPassed`) are read from the clock, not from
    /// the campaign global that holds their initial value.
    fn clock_global(&self, var: &VarRef) -> Option<&'static str> {
        let VarRef::Global(id) = var else {
            return None;
        };
        let global = &self.ctx.numbers.globals.get(id)?.global;
        if global.purpose != crate::ir::GlobalPurpose::Glob {
            return None;
        }
        ["GAMEHOUR", "GAMEDAY", "GAMEMONTH", "GAMEDAYSPASSED"]
            .into_iter()
            .find(|name| global.name == *name)
    }

    /// Pushes a variable's raw stored value (a reference variable's code).
    pub(super) fn load_raw(&mut self, p: &mut Proc, var: &VarRef) -> Ty {
        match self.clock_global(var) {
            Some("GAMEHOUR") => {
                // game_time_hour is HHMM.
                p.host(hw::GAME_TIME_HOUR);
                p.push_i(100);
                p.binary("div");
                p.host(hw::GAME_TIME_HOUR);
                p.push_i(100);
                p.binary("mod");
                p.push_f(60.0);
                p.binary("div");
                p.binary("add");
                return Ty::Float;
            }
            Some("GAMEDAY") => {
                p.host(hw::GET_DAY);
                return Ty::Int;
            }
            Some("GAMEMONTH") => {
                // The source counts months from 0.
                p.host(hw::GET_MONTH);
                p.push_i(1);
                p.binary("sub");
                return Ty::Int;
            }
            Some(_) => {
                // GameDaysPassed: days of game time, in tenths of seconds.
                p.host(hw::GAME_TIME);
                p.push_f(864_000.0);
                p.binary("div");
                return Ty::Float;
            }
            None => {}
        }
        let ty = self.stored_ty(var);
        match self.storage(var) {
            Some(Storage::Global(i)) => self.get_global(p, i),
            Some(Storage::Local(s)) => self.get_local(p, s),
            Some(Storage::Frame(j)) => {
                p.fetch_local(j);
                return if ty == VarTy::Float {
                    Ty::Float
                } else {
                    Ty::Int
                };
            }
            None => {
                if let Some(key) = self.temp_key(var) {
                    let slot = self.temp_of(p, key);
                    p.fetch_local(slot);
                    return Ty::Int;
                }
                self.fallback(&format!(
                    "variable {} has no storage in this program",
                    var_name(var)
                ));
                p.push_i(0);
                return Ty::Int;
            }
        }
        if ty == VarTy::Float {
            p.push_f(1000.0);
            p.binary("div");
            Ty::Float
        } else {
            Ty::Int
        }
    }

    /// Pushes a variable's value (a reference variable's object).
    pub fn load(&mut self, p: &mut Proc, var: &VarRef) -> Ty {
        if self.stored_ty(var) == VarTy::Ref && self.temp_key(var).is_none() {
            self.deref(p, var);
            return Ty::Int;
        }
        self.load_raw(p, var)
    }

    /// `set var to value`.
    pub fn store(&mut self, p: &mut Proc, var: &VarRef, value: &Expr) {
        let ty = self.stored_ty(var);
        if ty == VarTy::Ref && matches!(var, VarRef::Quest { .. }) && self.can_be_self(value) {
            self.store_as_placed(p, var, value);
            return;
        }
        if ty == VarTy::Ref
            && let Expr::Call(call) = value
            && super::made::makes(call)
        {
            self.store_made(p, var, call);
            return;
        }
        let storage = match self.storage(var) {
            Some(s) => s,
            None => {
                if let Some(key) = self.temp_key(var) {
                    Storage::Frame(self.temp_of(p, key))
                } else {
                    self.fallback(&format!(
                        "set {}: no storage in this program; dropped",
                        var_name(var)
                    ));
                    return;
                }
            }
        };
        match storage {
            Storage::Global(i) => {
                p.push_i(i as i32);
                self.stored_value(p, ty, value);
                p.host(hw::SET_GLOBAL_VAR);
            }
            Storage::Local(s) => {
                p.push_i(s as i32);
                self.stored_value(p, ty, value);
                p.host(hw::SET_LOCAL_VAR);
            }
            Storage::Frame(j) => {
                self.expr(p, value);
                p.store_local(j);
            }
        }
        self.count(Outcome::Compiled, "");
    }

    /// Whether this program can read a variable.
    pub(super) fn has_storage(&mut self, var: &VarRef) -> bool {
        self.storage(var).is_some()
    }

    /// The object in temporary `object` into a procedure's own `ref`
    /// variable; false when `var` is none.
    pub(super) fn store_object(&mut self, p: &mut Proc, var: &VarRef, object: u32) -> bool {
        let Some(key) = self.temp_key(var) else {
            return false;
        };
        let slot = self.temp_of(p, key);
        p.fetch_local(object);
        p.store_local(slot);
        true
    }

    /// The code in temporary `code` into a stored `ref` variable.
    pub(super) fn store_code(&mut self, p: &mut Proc, var: &VarRef, code: u32) {
        match self.storage(var) {
            Some(Storage::Global(i)) => self.set_global_with(p, i, |_, p| p.fetch_local(code)),
            Some(Storage::Local(s)) => self.set_local_with(p, s, |_, p| p.fetch_local(code)),
            Some(Storage::Frame(_)) | None => {
                self.fallback(&format!(
                    "set {}: no storage in this program; dropped",
                    var_name(var)
                ));
                return;
            }
        }
        self.count(Outcome::Compiled, "");
    }

    /// Pushes `value` as a stored integer of type `ty`.
    fn stored_value(&mut self, p: &mut Proc, ty: VarTy, value: &Expr) {
        match ty {
            VarTy::Int => self.expr_int(p, value),
            VarTy::Float => {
                let t = self.expr(p, value);
                match t {
                    Ty::Int => {
                        p.push_i(1000);
                        p.binary("mul");
                    }
                    Ty::Float => {
                        p.push_f(1000.0);
                        p.binary("mul");
                        self.round(p);
                    }
                    Ty::Str => {
                        p.pop();
                        p.push_i(0);
                    }
                }
            }
            VarTy::Ref => self.ref_code(p, value),
        }
    }

    /// Rounds the float on top to the nearest integer, halves away from 0.
    pub fn round(&mut self, p: &mut Proc) {
        let t = p.temp();
        p.store_local(t);
        let positive = p.label();
        let end = p.label();
        p.branch_false(&positive, |p| {
            p.fetch_local(t);
            p.push_f(0.0);
            p.binary("lt");
        });
        p.fetch_local(t);
        p.push_f(0.5);
        p.binary("sub");
        p.unary("ftoi");
        p.jump(&end);
        p.place(&positive);
        p.fetch_local(t);
        p.push_f(0.5);
        p.binary("add");
        p.unary("ftoi");
        p.place(&end);
    }

    // ---- references --------------------------------------------------------

    /// Pushes the code of a reference expression, as a `ref` variable
    /// would hold it.
    pub(crate) fn stored_ref(&mut self, p: &mut Proc, r: &RefExpr) {
        self.ref_code(p, &Expr::Ref(r.clone()));
    }

    /// Pushes the code of a reference value for a `ref` variable.
    fn ref_code(&mut self, p: &mut Proc, value: &Expr) {
        if let Some(code) = self.scope.action_code.filter(|_| self.is_action(value)) {
            self.get_local(p, code);
            return;
        }
        match value {
            // An object at run time: the player, or nobody a code names.
            Expr::Ref(RefExpr::Action) => self.player_code(p, |g, p| {
                g.object(p, &RefExpr::Action);
            }),
            Expr::Ref(RefExpr::Var(other)) | Expr::Var(other) if self.temp_key(other).is_some() => {
                self.player_code(p, |g, p| g.deref(p, other));
            }
            Expr::Ref(RefExpr::Var(other)) | Expr::Var(other) => {
                self.load_raw(p, other);
            }
            Expr::Ref(RefExpr::Linked(inner)) => {
                self.linked_choice(
                    p,
                    inner,
                    &|g, p, target| match g.ctx.numbers.slots.get(target) {
                        Some(slot) => p.push_i(slot.k as i32),
                        None => {
                            g.fallback(
                                "a reference stored in a variable that has no slot; stored as none",
                            );
                            p.push_i(0);
                        }
                    },
                );
            }
            other => match static_code(other, self.ctx.numbers) {
                Some(code) => p.push_i(code),
                None => {
                    self.fallback(
                        "a reference stored in a variable that has no slot; stored as none",
                    );
                    p.push_i(0);
                }
            },
        }
    }

    /// Whether a value is the action reference, itself or in a variable
    /// that takes nothing else.
    fn is_action(&self, value: &Expr) -> bool {
        match value {
            Expr::Ref(RefExpr::Action) => true,
            Expr::Ref(RefExpr::Var(var)) | Expr::Var(var) => match var {
                VarRef::Local { script, index, .. } => {
                    self.ctx.passing.contains(&(script.clone(), *index))
                        && self.temp_key(var).is_some()
                }
                _ => false,
            },
            _ => false,
        }
    }

    /// Pushes the number of a reference value: as [`Self::ref_code`], and
    /// the running object as the placed reference it is, when it has a slot
    /// (contracts 14.106).
    pub(crate) fn identity(&mut self, p: &mut Proc, value: &Expr) {
        if !self.can_be_self(value) {
            self.ref_code(p, value);
            return;
        }
        let code = p.temp();
        self.code_as_placed(p, value, code);
        p.fetch_local(code);
    }

    /// Whether a reference is a trigger volume with a number.
    pub(crate) fn is_numbered_volume(&self, r: &FormKey) -> bool {
        let slot = self.ctx.numbers.slots.get(r);
        let mut placed = self.ctx.facts.placement.of_reference(r);
        slot.is_some_and(|s| s.placed.is_none()) && placed.any(|o| o.trigger.is_some())
    }

    /// Whether a reference is a marker with a number: one a variable holds.
    fn is_numbered_marker(&self, r: &FormKey) -> bool {
        let slot = self.ctx.numbers.slots.get(r);
        let mut placed = self.ctx.facts.placement.of_reference(r);
        slot.is_some_and(|s| s.placed.is_none()) && placed.any(|o| o.marker)
    }

    /// Whether a reference value can be a thing with a number and no object:
    /// a trigger volume (contracts 14.142) or a marker (14.163).
    fn can_be_no_object(&self, value: &Expr) -> bool {
        let volume = |r: &FormKey| self.is_numbered_volume(r) || self.is_numbered_marker(r);
        match value {
            Expr::Ref(RefExpr::Placed(form)) => volume(form),
            Expr::Ref(RefExpr::SelfRef) => {
                matches!(self.key, ProgramKey::Trigger(_))
                    && self.own_references().iter().any(volume)
            }
            Expr::Ref(RefExpr::Var(var)) | Expr::Var(var) => {
                self.stored_ty(var) == VarTy::Ref && self.held(var).refs.iter().any(volume)
            }
            _ => false,
        }
    }

    /// Whether `a` and `b` are told apart by their numbers, not by their
    /// objects: who activated the running thing, against one with a number,
    /// wherever they are; and a trigger volume or a marker, which is no object.
    fn compared_by_number(&self, a: &Expr, op: CmpOp, b: &Expr) -> bool {
        if !matches!(op, CmpOp::Eq | CmpOp::Ne) {
            return false;
        }
        let numbered = |e: &Expr| match e {
            Expr::Int(0) => true,
            Expr::Ref(RefExpr::Placed(form)) => self.ctx.numbers.slots.contains_key(form),
            Expr::Ref(RefExpr::Player | RefExpr::SelfRef) => true,
            Expr::Ref(RefExpr::Var(var)) | Expr::Var(var) => {
                self.stored_ty(var) == VarTy::Ref
                    && (self.temp_key(var).is_none()
                        || self.scope.action_code.is_some() && self.is_action(e))
            }
            Expr::Ref(RefExpr::Action) => self.scope.action_code.is_some(),
            _ => false,
        };
        let who = |e: &Expr| self.scope.action_code.is_some() && self.is_action(e);
        numbered(a)
            && numbered(b)
            && (who(a) || who(b) || self.can_be_no_object(a) || self.can_be_no_object(b))
    }

    /// Whether a reference value can be the running object, itself or out of
    /// a variable of its own.
    fn can_be_self(&self, value: &Expr) -> bool {
        self.scope.has_self
            && match value {
                Expr::Ref(RefExpr::SelfRef) => true,
                Expr::Ref(RefExpr::Var(var)) | Expr::Var(var) => {
                    self.temp_key(var).is_none() && !self.held(var).own.is_empty()
                }
                _ => false,
            }
    }

    /// Stores a reference that can be the running object in a quest's
    /// variable: as the placed reference it is, since "the running object"
    /// is another one, or none, to whoever reads it (contracts 14.106). One
    /// with no slot stays "the running object".
    fn store_as_placed(&mut self, p: &mut Proc, var: &VarRef, value: &Expr) {
        let Some(Storage::Global(global)) = self.storage(var) else {
            self.fallback("a reference for a quest's variable with no storage; dropped");
            return;
        };
        let code = p.temp();
        self.code_as_placed(p, value, code);
        self.set_global_with(p, global, |_, p| p.fetch_local(code));
        self.count(Outcome::Compiled, "");
    }

    /// The code of a value that can be the running object into the
    /// temporary `code`: that of the placed reference it is.
    fn code_as_placed(&mut self, p: &mut Proc, value: &Expr, code: u32) {
        self.ref_code(p, value);
        p.store_local(code);
        let end = p.label();
        p.branch_false(&end, |p| {
            p.fetch_local(code);
            p.push_i(-2);
            p.binary("eq");
        });
        if self.actor.is_some() {
            // A person's program keeps its slot, a presence copy's too.
            let none = p.label();
            p.branch_false(&none, |p| self.get_local(p, locals::SLOT));
            self.get_local(p, locals::SLOT);
            p.store_local(code);
            p.place(&none);
        } else {
            let own = self.slots_by_spot();
            if own.is_empty() {
                self.fallback(
                    "GetSelf for a quest's variable, of a thing with no slot; stored as self",
                );
            }
            for (at, slot) in own {
                let next = p.label();
                if let Some(at) = at {
                    Self::unless_self_at(p, &at, &next);
                }
                p.push_i(slot as i32);
                p.store_local(code);
                p.jump(&end);
                p.place(&next);
            }
        }
        p.place(&end);
    }

    /// The slots of an object program's own references, by where each stands
    /// (`None`: it has only one). Two on one spot are not told apart and are
    /// left out.
    fn slots_by_spot(&self) -> Vec<(Option<super::activation::Spot>, u32)> {
        let own = self.own_references();
        let slot = |r: &FormKey| self.ctx.numbers.slots.get(r).map(|s| s.k);
        if let [only] = own.as_slice() {
            return slot(only).map(|k| (None, k)).into_iter().collect();
        }
        let spots: Vec<_> = own.iter().map(|r| (r, self.spot_of(r))).collect();
        spots
            .iter()
            .filter(|(r, at)| !spots.iter().any(|(o, a)| o != r && a == at))
            .filter_map(|(r, at)| Some((Some((*at)?), slot(r)?)))
            .collect()
    }

    /// Pushes the code of an object known at run time only: -1 for the
    /// player, 0 for anyone else.
    fn player_code(&mut self, p: &mut Proc, object: impl FnOnce(&mut Self, &mut Proc)) {
        p.push_i(0);
        object(self, p);
        p.host(hw::DUDE_OBJ);
        p.binary("eq");
        p.binary("sub");
    }

    /// Pushes the object a `ref` variable's code names (a procedure
    /// variable holds the object itself).
    fn deref(&mut self, p: &mut Proc, var: &VarRef) {
        if let Some(key) = self.temp_key(var) {
            let slot = self.temp_of(p, key);
            p.fetch_local(slot);
            return;
        }
        let mut codes: BTreeSet<RefCode> = self
            .ctx
            .ref_codes
            .get(var)
            .map(|c| c.iter().copied().filter(|c| *c != 0).collect())
            .unwrap_or_default();
        codes.extend(
            self.held(var)
                .refs
                .iter()
                .filter_map(|r| self.ctx.numbers.slots.get(r))
                .map(|s| s.k as i32),
        );
        // A place has a number and no object.
        for slot in self.ctx.numbers.slots.values() {
            if slot.placed.is_none() {
                codes.remove(&(slot.k as i32));
            }
        }
        let t = p.temp();
        self.load_raw(p, var);
        p.store_local(t);
        let end = p.label();
        for code in codes {
            let next = p.label();
            p.branch_false(&next, |p| {
                p.fetch_local(t);
                p.push_i(code);
                p.binary("eq");
            });
            match code {
                -1 => p.host(hw::DUDE_OBJ),
                -2 => self.object(p, &RefExpr::SelfRef),
                k if self.made_object(p, k) => {}
                k => {
                    let form = self
                        .ctx
                        .numbers
                        .slots
                        .iter()
                        .find(|(_, s)| s.k as i32 == k)
                        .map(|(f, _)| f.clone());
                    match form {
                        Some(form) => self.slot_object(p, &form),
                        None => p.push_i(0),
                    }
                }
            }
            p.jump(&end);
            p.place(&next);
        }
        p.push_i(0);
        p.place(&end);
    }

    /// Pushes `self_obj`, or 0 in a program with no object.
    pub fn self_obj(&mut self, p: &mut Proc) {
        if self.scope.has_self {
            p.host(hw::SELF_OBJ);
        } else {
            p.push_i(0);
        }
    }

    /// The maps (number, hex, elevation) where the map stage placed a
    /// presence copy of `form` (spec 7.6): on each, the copy's program
    /// stores its object in the reference's slot, as the original does on
    /// its own map.
    pub fn copy_places(&self, form: &FormKey) -> Vec<(u32, u32, u8)> {
        let mut out: Vec<(u32, u32, u8)> = self
            .ctx
            .facts
            .placement
            .of_reference(form)
            .filter(|o| o.presence)
            .map(|o| (o.map_number, o.hex, o.elevation))
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Pushes the object of a placed reference: its slot's exported
    /// variable when the current map is the slot's map or a map holding a
    /// presence copy of it, else 0 (E16).
    pub fn slot_object(&mut self, p: &mut Proc, form: &FormKey) {
        if !self.who_is_there || self.copy_places(form).is_empty() {
            self.slot_variable(p, form);
            return;
        }
        // Somebody with copies (contracts 14.174): in the player's party the
        // party's own object, else the one that is shown, else nobody.
        let t = p.temp();
        let end = p.label();
        let away = p.label();
        if let Some(pid) = self.unique_actor_pid(form) {
            let absent = p.label();
            p.push_i(pid as i32);
            p.host(super::runtime::words::PARTY_MEMBER_OBJ);
            p.store_local(t);
            p.branch_false(&absent, |p| p.fetch_local(t));
            p.fetch_local(t);
            p.jump(&end);
            p.place(&absent);
        }
        self.slot_variable(p, form);
        p.store_local(t);
        p.branch_false(&away, |p| p.fetch_local(t));
        let hidden = p.label();
        let here = p.label();
        Self::unless_hidden(p, t, &hidden);
        p.jump(&here);
        p.place(&hidden);
        self.unless_switched_off_at_home(p, form, &away);
        p.place(&here);
        p.fetch_local(t);
        p.jump(&end);
        p.place(&away);
        p.push_i(0);
        p.place(&end);
    }

    /// Jumps to `label` unless `form` is switched off and this is its own
    /// map: it stands there unseen, and the source measures to it.
    fn unless_switched_off_at_home(&mut self, p: &mut Proc, form: &FormKey, label: &str) {
        // Who has copies alone is at home on no map.
        let slot = self.ctx.numbers.slots.get(form);
        let home = slot.and_then(|s| s.placed.as_ref().filter(|o| !o.presence));
        let Some(home) = home.map(|o| o.map_number as i32) else {
            p.jump(label);
            return;
        };
        let groups = self.memberships(form);
        if !self.push_hidden(p, &groups) {
            p.jump(label);
            return;
        }
        let off = p.temp();
        p.store_local(off);
        p.branch_false(label, |p| {
            p.host(hw::CUR_MAP_INDEX);
            p.push_i(home);
            p.binary("eq");
        });
        p.branch_false(label, |p| p.fetch_local(off));
    }

    /// As [`Self::object`], but of a person with presence copies only the one
    /// who is really there (contracts 14.174): 0 when a hidden copy is all
    /// that is on the map. For questions about where somebody is.
    pub fn object_there(&mut self, p: &mut Proc, r: &RefExpr) {
        let before = std::mem::replace(&mut self.who_is_there, true);
        self.object(p, r);
        self.who_is_there = before;
    }

    /// As [`Self::subject`], by [`Self::object_there`].
    pub fn subject_there(&mut self, p: &mut Proc, on: &Option<RefExpr>) {
        self.object_there(p, on.as_ref().unwrap_or(&RefExpr::SelfRef));
    }

    /// Pushes `self_obj`, or 0 when it is only a hidden copy of somebody who
    /// is elsewhere: his packages ask where he is himself, also in the
    /// program of the copy (contracts 14.174).
    fn self_there(&mut self, p: &mut Proc) {
        if !self.scope.has_self || !self.copied() {
            self.self_obj(p);
            return;
        }
        let t = p.temp();
        let here = p.label();
        let away = p.label();
        let end = p.label();
        p.host(hw::SELF_OBJ);
        p.store_local(t);
        // Of several references of one base only some may have copies.
        self.unless_has_copies(p, &here);
        let hidden = p.label();
        Self::unless_hidden(p, t, &hidden);
        p.jump(&here);
        p.place(&hidden);
        match self.own_references().as_slice() {
            [only] => {
                let only = only.clone();
                self.unless_switched_off_at_home(p, &only, &away);
            }
            _ => p.jump(&away),
        }
        p.place(&here);
        p.fetch_local(t);
        p.jump(&end);
        p.place(&away);
        p.push_i(0);
        p.place(&end);
    }

    /// Pushes the variable of a placed reference's slot
    /// ([`Self::slot_object`]).
    fn slot_variable(&mut self, p: &mut Proc, form: &FormKey) {
        let Some(slot) = self.ctx.numbers.slots.get(form) else {
            self.fallback(&format!("reference {form} has no slot"));
            p.push_i(0);
            return;
        };
        let Some(placed) = &slot.placed else {
            self.fallback(&format!("reference {form} is not placed"));
            p.push_i(0);
            return;
        };
        let name = slot.name();
        let map = placed.map_number as i32;
        let copies: Vec<i32> = self
            .copy_places(form)
            .into_iter()
            .map(|(m, _, _)| m as i32)
            .filter(|m| *m != map)
            .collect();
        self.asm.name(&name);
        let other = p.label();
        let end = p.label();
        let here = p.label();
        for m in &copies {
            let next = p.label();
            p.branch_false(&next, |p| {
                p.host(hw::CUR_MAP_INDEX);
                p.push_i(*m);
                p.binary("eq");
            });
            p.jump(&here);
            p.place(&next);
        }
        p.branch_false(&other, |p| {
            p.host(hw::CUR_MAP_INDEX);
            p.push_i(map);
            p.binary("eq");
        });
        p.place(&here);
        p.push_n(&name);
        p.core("fetch_external", 1, 1);
        p.jump(&end);
        p.place(&other);
        p.push_i(0);
        p.place(&end);
    }

    /// Pushes the object a reference expression names.
    pub fn object(&mut self, p: &mut Proc, r: &RefExpr) {
        match r {
            RefExpr::Player => p.host(hw::DUDE_OBJ),
            RefExpr::SelfRef if self.who_is_there => self.self_there(p),
            RefExpr::SelfRef => self.self_obj(p),
            RefExpr::Action => {
                if self.scope.action_player {
                    p.host(hw::DUDE_OBJ);
                } else if let Some(mover) = self.scope.action_mover {
                    p.fetch_local(mover);
                } else if let Some(slot) = self.scope.action_local {
                    p.push_i(slot as i32);
                    p.host(hw::LOCAL_VAR);
                } else if self.scope.has_self {
                    p.host(hw::SOURCE_OBJ);
                } else {
                    p.push_i(0);
                }
            }
            RefExpr::Placed(form) => self.slot_object(p, form),
            RefExpr::Var(var) => self.deref(p, var),
            RefExpr::Linked(inner) => self.linked_object(p, inner),
        }
    }

    /// A reference's linked reference: the placement index's, else the
    /// module's (`Module::linked`).
    pub fn linked_target(&self, of: &FormKey) -> Option<FormKey> {
        linked_target(self.ctx.module, self.ctx.facts, of)
    }

    /// Placed objects that run this program, in placement order.
    pub fn program_objects(&self) -> impl Iterator<Item = &crate::ir::PlacedObject> {
        self.ctx
            .objects_by_program
            .get(&self.key)
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .map(|&i| &self.ctx.facts.placement.objects[i])
    }

    /// The references this program runs as: its placed objects', sorted.
    pub fn own_references(&self) -> Vec<FormKey> {
        let mut out: Vec<FormKey> = self
            .program_objects()
            .filter(|o| !o.marker || o.trigger.is_some())
            .filter_map(|o| o.reference.clone())
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// The linked target of the running object, by its own reference:
    /// one target for all of them, per slot in a critter program, or per
    /// spot in an object program ([`Self::linked_by_spot`]).
    pub fn own_linked(&self) -> Result<Vec<(OwnKey, FormKey)>, &'static str> {
        let own: Vec<(FormKey, Option<FormKey>)> = self
            .own_references()
            .into_iter()
            .map(|r| {
                let target = self.linked_target(&r);
                (r, target)
            })
            .collect();
        let targets: BTreeSet<&FormKey> = own.iter().filter_map(|(_, t)| t.as_ref()).collect();
        if targets.is_empty() {
            return Err("the running object has no linked reference in the slice; read as none");
        }
        if targets.len() == 1 && own.iter().all(|(_, t)| t.is_some()) {
            let target = (*targets.iter().next().unwrap_or(&&own[0].0)).clone();
            return Ok(vec![(OwnKey::Any, target)]);
        }
        if self.actor.is_none() {
            let by_spot = self.linked_by_spot();
            if by_spot.is_empty() {
                return Err(
                    "the program's references have different linked references and stand on one \
                     spot; read as none",
                );
            }
            return Ok(by_spot);
        }
        Ok(own
            .iter()
            .filter_map(|(r, t)| {
                let k = self.ctx.numbers.slots.get(r)?.k;
                Some((OwnKey::Slot(k), t.clone()?))
            })
            .collect())
    }

    /// Pushes the object of the linked reference of `inner` (spec 5.8:
    /// a placed reference's slot).
    fn linked_object(&mut self, p: &mut Proc, inner: &RefExpr) {
        self.linked_choice(p, inner, &|g, p, target| g.slot_object(p, target));
    }

    /// Pushes, by `push`, the linked reference of `inner`: a known one, the
    /// running instance's, or the one of the reference a variable holds
    /// ([`Self::held`]); 0 for none.
    fn linked_choice(
        &mut self,
        p: &mut Proc,
        inner: &RefExpr,
        push: &dyn Fn(&mut Self, &mut Proc, &FormKey),
    ) {
        match inner {
            RefExpr::Placed(form) => match self.linked_target(form) {
                Some(target) => push(self, p, &target),
                None => {
                    self.fallback(
                        "a reference with no linked reference in the slice; read as none",
                    );
                    p.push_i(0);
                }
            },
            RefExpr::SelfRef if self.scope.has_self => match self.own_linked() {
                Ok(targets) if targets.len() == 1 && targets[0].0 == OwnKey::Any => {
                    let target = targets[0].1.clone();
                    push(self, p, &target);
                }
                Ok(targets) => {
                    let end = p.label();
                    let place = Self::own_place(p, targets.iter().map(|(k, _)| *k));
                    for (key, target) in targets {
                        let next = p.label();
                        Self::unless_own(p, key, place, &next);
                        push(self, p, &target);
                        p.jump(&end);
                        p.place(&next);
                    }
                    p.push_i(0);
                    p.place(&end);
                }
                Err(reason) => {
                    self.fallback(reason);
                    p.push_i(0);
                }
            },
            RefExpr::Var(var) => {
                let held = self.held(var);
                let pairs: Vec<(FormKey, FormKey)> = held
                    .refs
                    .iter()
                    .filter(|r| self.ctx.numbers.slots.contains_key(*r))
                    .filter_map(|r| Some((r.clone(), self.linked_target(r)?)))
                    .collect();
                let own = !held.own.is_empty() && self.scope.has_self;
                if pairs.is_empty() && !own {
                    self.fallback(
                        "the linked reference of a variable that holds no reference with one; \
                         read as none",
                    );
                    p.push_i(0);
                    return;
                }
                let t = p.temp();
                let object = self.held_value(p, var);
                p.store_local(t);
                let end = p.label();
                for (holder, target) in pairs {
                    let next = p.label();
                    self.unless_held(p, object, t, Some(&holder), &next);
                    push(self, p, &target);
                    p.jump(&end);
                    p.place(&next);
                }
                if own {
                    let next = p.label();
                    self.unless_held(p, object, t, None, &next);
                    self.linked_choice(p, &RefExpr::SelfRef, push);
                    p.jump(&end);
                    p.place(&next);
                }
                p.push_i(0);
                p.place(&end);
            }
            _ => {
                self.fallback(
                    "the linked reference of a reference known only at run time; read as none",
                );
                p.push_i(0);
            }
        }
    }

    // ---- a reference held in a variable ------------------------------------
    //
    // A `ref` variable stores a code (a slot number, -1, -2) or, for a
    // procedure's own, the object. A call that needs to know the reference
    // itself (its enable group, its linked reference) becomes a choice over
    // the references the variable can hold (`crate::ref_flow`), a program's
    // own script narrowed to what its own references store.

    /// What a `ref` variable can hold in this program.
    pub(crate) fn held(&self, var: &VarRef) -> crate::ref_flow::Held {
        let mut held = self
            .flow
            .get_or_init(|| self.own_flow())
            .as_ref()
            .unwrap_or(&self.ctx.flow)
            .of_var(var);
        // Whoever stored itself in a quest's variable is there as the placed
        // reference it is ([`Self::store_as_placed`]), and in the copies.
        for script in &held.placed {
            let running = self.ctx.running.get(script).into_iter().flatten();
            held.refs.extend(running.cloned());
        }
        held
    }

    /// The flow with this program's script narrowed to its own references.
    fn own_flow(&self) -> Option<crate::ref_flow::RefFlow> {
        let base = self.program_objects().find_map(|o| o.base.as_ref())?;
        let script = script_of(self.ctx.module, self.ctx.facts, base)?;
        let own = self.own_references();
        Some(self.ctx.flow.narrowed(
            self.ctx.module,
            script,
            &crate::ref_flow::Env {
                linked: &|r| self.linked_target(r),
                running: &|s| {
                    if s == script {
                        own.clone()
                    } else {
                        self.ctx.running.get(s).cloned().unwrap_or_default()
                    }
                },
                activators: &self.ctx.module.activators,
            },
        ))
    }

    /// Pushes what tells the held references apart: the variable's code,
    /// or a procedure variable's object (true).
    pub(crate) fn held_value(&mut self, p: &mut Proc, var: &VarRef) -> bool {
        let object = self.temp_key(var).is_some();
        if object {
            self.deref(p, var);
        } else {
            self.load_raw(p, var);
        }
        object
    }

    /// Jumps to `label` unless temporary `t` ([`Self::held_value`]: a code,
    /// or an object) is `form`, or the running object for `None`.
    pub(crate) fn unless_held(
        &mut self,
        p: &mut Proc,
        object: bool,
        t: u32,
        form: Option<&FormKey>,
        label: &str,
    ) {
        if object {
            p.branch_false(label, |p| p.fetch_local(t));
        }
        p.branch_false(label, |p| {
            p.fetch_local(t);
            match form {
                Some(form) if object => self.slot_object(p, form),
                Some(form) => {
                    let k = self.ctx.numbers.slots.get(form).map_or(0, |s| s.k);
                    p.push_i(k as i32);
                }
                None if object => self.self_obj(p),
                None => p.push_i(-2),
            }
            p.binary("eq");
        });
    }

    /// Pushes the object a call runs on: its `on`, else the running object.
    pub fn subject(&mut self, p: &mut Proc, on: &Option<RefExpr>) {
        match on {
            Some(r) => self.object(p, r),
            None => self.self_obj(p),
        }
    }

    /// Runs `body` with the object of `on` in a temporary when it is not
    /// 0; the temporary's slot is passed to `body`.
    pub fn with_object(
        &mut self,
        p: &mut Proc,
        on: &Option<RefExpr>,
        body: impl FnOnce(&mut Self, &mut Proc, u32),
    ) {
        let t = p.temp();
        self.subject(p, on);
        p.store_local(t);
        let skip = p.label();
        p.branch_false(&skip, |p| p.fetch_local(t));
        body(self, p, t);
        p.at_statement();
        p.place(&skip);
    }

    // ---- expressions -------------------------------------------------------

    /// Pushes the value of `expr`.
    pub fn expr(&mut self, p: &mut Proc, expr: &Expr) -> Ty {
        match expr {
            Expr::Int(v) => {
                p.push_i(*v);
                Ty::Int
            }
            Expr::Float(v) => {
                p.push_f(*v);
                Ty::Float
            }
            Expr::Str(id) => {
                let text = self.text(*id);
                let msg = self.msg(&text);
                self.message_str(p, msg);
                Ty::Str
            }
            Expr::Var(var) => self.load(p, var),
            Expr::Form(form) => {
                match self.ctx.numbers.pids.get(form) {
                    Some(pid) => p.push_i(*pid as i32),
                    None => {
                        self.fallback(&format!("form {form} has no PID; read as 0"));
                        p.push_i(0);
                    }
                }
                Ty::Int
            }
            Expr::Ref(r) => {
                self.object(p, r);
                Ty::Int
            }
            Expr::Call(call) => self.call_value(p, call),
            Expr::Unary(UnOp::Neg, inner) => {
                p.push_i(0);
                let t = self.expr(p, inner);
                p.binary("sub");
                if t == Ty::Float { Ty::Float } else { Ty::Int }
            }
            Expr::Unary(UnOp::Not, _)
            | Expr::Binary(BinOp::And | BinOp::Or | BinOp::Cmp(_), _, _) => {
                self.test_value(p, |g, p, f| g.expr_false(p, expr, f));
                Ty::Int
            }
            Expr::Binary(op @ (BinOp::Add | BinOp::Sub | BinOp::Mul), a, b) => {
                let ta = self.expr(p, a);
                let tb = self.expr(p, b);
                p.binary(match op {
                    BinOp::Add => "add",
                    BinOp::Sub => "sub",
                    _ => "mul",
                });
                join(ta, tb)
            }
            Expr::Binary(op @ (BinOp::Div | BinOp::Mod), a, b) => {
                let word = if *op == BinOp::Div { "div" } else { "mod" };
                if *op == BinOp::Mod {
                    // The remainder is of whole numbers: the engine's word
                    // takes no float.
                    self.expr_int(p, a);
                    if matches!(**b, Expr::Int(v) if v != 0) {
                        self.expr(p, b);
                        p.binary(word);
                        return Ty::Int;
                    }
                    self.expr_int(p, b);
                    self.divide_or_zero(p, word);
                    return Ty::Int;
                }
                let ta = self.expr(p, a);
                let literal = matches!(**b, Expr::Int(v) if v != 0)
                    || matches!(**b, Expr::Float(v) if v != 0.0);
                if literal {
                    let tb = self.expr(p, b);
                    p.binary(word);
                    return join(ta, tb);
                }
                let tb = self.expr(p, b);
                self.divide_or_zero(p, word);
                join(ta, tb)
            }
        }
    }

    /// `a word b` of the two values on the stack, 0 when `b` is 0.
    fn divide_or_zero(&mut self, p: &mut Proc, word: &'static str) {
        let t = p.temp();
        p.store_local(t);
        let zero = p.label();
        let end = p.label();
        p.branch_false(&zero, |p| p.fetch_local(t));
        p.fetch_local(t);
        p.binary(word);
        p.jump(&end);
        p.place(&zero);
        p.pop();
        p.push_i(0);
        p.place(&end);
    }

    /// Jumps to `label` when the object in local `t` is hidden: someone who
    /// is not here (a presence copy, a switched-off actor) neither sees,
    /// is seen nor fights.
    pub(crate) fn unless_hidden(p: &mut Proc, t: u32, label: &str) {
        p.branch_false(label, |p| {
            p.push_i(hw::OBJECT_TRAIT);
            p.fetch_local(t);
            p.push_i(hw::VISIBLE);
            p.host(hw::HAS_TRAIT);
        });
    }

    /// Pushes `expr` as an integer (a float is truncated, a string is 0).
    pub fn expr_int(&mut self, p: &mut Proc, expr: &Expr) {
        match self.expr(p, expr) {
            Ty::Int => {}
            Ty::Float => p.unary("ftoi"),
            Ty::Str => {
                p.pop();
                p.push_i(0);
            }
        }
    }

    /// Pushes 1 when the test holds, else 0; `jump_false` emits code that
    /// jumps to its label when the test fails.
    pub fn test_value(
        &mut self,
        p: &mut Proc,
        jump_false: impl FnOnce(&mut Self, &mut Proc, &str),
    ) {
        let fail = p.label();
        let end = p.label();
        jump_false(self, p, &fail);
        p.push_i(1);
        p.jump(&end);
        p.place(&fail);
        p.push_i(0);
        p.place(&end);
    }

    /// Jumps to `label` when `expr` is false (zero).
    pub fn expr_false(&mut self, p: &mut Proc, expr: &Expr, label: &str) {
        match expr {
            Expr::Binary(BinOp::And, a, b) => {
                self.expr_false(p, a, label);
                self.expr_false(p, b, label);
            }
            Expr::Binary(BinOp::Or, a, b) => {
                let ok = p.label();
                self.expr_true(p, a, &ok);
                self.expr_false(p, b, label);
                p.place(&ok);
            }
            Expr::Unary(UnOp::Not, inner) => self.expr_true(p, inner, label),
            Expr::Binary(BinOp::Cmp(op), a, b) => {
                let mark = p.mark();
                p.branch_false(label, |p| self.compare(p, a, *op, b));
                self.free_test(p, mark);
            }
            other => {
                let mark = p.mark();
                p.branch_false(label, |p| self.truth(p, other, CmpOp::Ne));
                self.free_test(p, mark);
            }
        }
    }

    /// In compact code, frees the temporaries one condition test took
    /// (from `mark`): its value is consumed by the branch, so nothing
    /// after it reads them.
    pub fn free_test(&self, p: &mut Proc, mark: u32) {
        if self.compact {
            p.release(mark);
        }
    }

    /// In compact code, frees the temporaries one of several alternatives
    /// took (from `mark`), the kept ones too.
    pub fn free_alternative(&self, p: &mut Proc, mark: (u32, u32)) {
        if self.compact {
            p.release_all(mark);
        }
    }

    /// Jumps to `label` when `expr` is true (not zero).
    pub fn expr_true(&mut self, p: &mut Proc, expr: &Expr, label: &str) {
        match expr {
            Expr::Binary(BinOp::And, a, b) => {
                let skip = p.label();
                self.expr_false(p, a, &skip);
                self.expr_true(p, b, label);
                p.place(&skip);
            }
            Expr::Binary(BinOp::Or, a, b) => {
                self.expr_true(p, a, label);
                self.expr_true(p, b, label);
            }
            Expr::Unary(UnOp::Not, inner) => self.expr_false(p, inner, label),
            Expr::Binary(BinOp::Cmp(op), a, b) => {
                let mark = p.mark();
                p.branch_false(label, |p| self.compare(p, a, op.negated(), b));
                self.free_test(p, mark);
            }
            other => {
                let mark = p.mark();
                p.branch_false(label, |p| self.truth(p, other, CmpOp::Eq));
                self.free_test(p, mark);
            }
        }
    }

    /// Pushes whether a bare condition is not zero ([`CmpOp::Ne`]) or is
    /// (`Eq`). A marker or a trigger volume is told by its number.
    fn truth(&mut self, p: &mut Proc, value: &Expr, op: CmpOp) {
        if self.compared_by_number(value, op, &Expr::Int(0)) && self.can_be_no_object(value) {
            self.compare(p, value, op, &Expr::Int(0));
            return;
        }
        self.expr(p, value);
        if op == CmpOp::Eq {
            p.unary("not");
        }
    }

    /// Pushes `a op b` as 0 or 1.
    pub fn compare(&mut self, p: &mut Proc, a: &Expr, op: CmpOp, b: &Expr) {
        if let Some(holds) = self.self_compare(a, op, b) {
            self.count(
                Outcome::Folded,
                "GetSelf compared with a placed reference, static per program",
            );
            p.push_i(i32::from(holds));
            return;
        }
        if self.compared_by_number(a, op, b) {
            for side in [a, b] {
                match side {
                    Expr::Int(v) => p.push_i(*v),
                    side => self.identity(p, side),
                }
            }
            p.binary(cmp_word(op));
            return;
        }
        // A whole percent beside GetHealthPercentage (0 to 1) is a percent
        // (contracts 14.73).
        let (a, b) = (&percent_of(a, b), &percent_of(b, a));
        self.expr(p, a);
        self.expr(p, b);
        p.binary(cmp_word(op));
    }

    /// `GetSelf == X` (or `!=`) with a placed reference X, when the
    /// program's own references settle it at build time: X is none of
    /// them (never the running object), or the program runs as X alone.
    /// A trigger volume is no object (its `self_obj` and its slot both
    /// read 0), so comparing at run time would make every such test hold.
    fn self_compare(&self, a: &Expr, op: CmpOp, b: &Expr) -> Option<bool> {
        if !matches!(op, CmpOp::Eq | CmpOp::Ne) {
            return None;
        }
        let form = match (a, b) {
            (Expr::Ref(RefExpr::SelfRef), Expr::Ref(RefExpr::Placed(form)))
            | (Expr::Ref(RefExpr::Placed(form)), Expr::Ref(RefExpr::SelfRef)) => form,
            _ => return None,
        };
        let own = self.own_references();
        let same = match own.as_slice() {
            [] => return None,
            own if !own.contains(form) => false,
            [_] => true,
            _ => return None,
        };
        Some(same == (op == CmpOp::Eq))
    }

    /// Jumps to `label` when `cond` fails.
    pub fn cond_false(&mut self, p: &mut Proc, cond: &Cond, label: &str) {
        match cond {
            Cond::True | Cond::Fallback { .. } => {}
            Cond::False => p.jump(label),
            Cond::Not(inner) => self.cond_true(p, inner, label),
            Cond::All(items) => {
                for item in items {
                    self.cond_false(p, item, label);
                }
            }
            Cond::Any(items) => {
                let ok = p.label();
                for item in items {
                    self.cond_true(p, item, &ok);
                }
                p.jump(label);
                p.place(&ok);
            }
            Cond::Cmp { lhs, op, rhs } => {
                let mark = p.mark();
                p.branch_false(label, |p| self.compare(p, lhs, *op, rhs));
                self.free_test(p, mark);
            }
        }
    }

    /// Jumps to `label` when `cond` holds.
    pub fn cond_true(&mut self, p: &mut Proc, cond: &Cond, label: &str) {
        match cond {
            Cond::True | Cond::Fallback { .. } => p.jump(label),
            Cond::False => {}
            Cond::Not(inner) => self.cond_false(p, inner, label),
            Cond::All(items) => {
                let skip = p.label();
                for item in items {
                    self.cond_false(p, item, &skip);
                }
                p.jump(label);
                p.place(&skip);
            }
            Cond::Any(items) => {
                for item in items {
                    self.cond_true(p, item, label);
                }
            }
            Cond::Cmp { lhs, op, rhs } => {
                let mark = p.mark();
                p.branch_false(label, |p| self.compare(p, lhs, op.negated(), rhs));
                self.free_test(p, mark);
            }
        }
    }

    // ---- statements --------------------------------------------------------

    /// A block body, with `return` going to its end.
    pub fn block(&mut self, p: &mut Proc, body: &[Stmt]) {
        let end = p.label();
        let saved = self.scope.return_label.replace(end.clone());
        let blasts = self.blast_sites.len();
        self.stmts(p, body);
        p.place(&end);
        self.set_off(p, blasts);
        self.scope.return_label = saved;
    }

    /// Statements, each leaving the stack as it found it.
    pub fn stmts(&mut self, p: &mut Proc, stmts: &[Stmt]) {
        for stmt in stmts {
            if !p.reachable() {
                self.count(
                    Outcome::Dropped,
                    "unreachable statement after return or a self-stopping word",
                );
                continue;
            }
            let mark = p.mark();
            self.stmt(p, stmt);
            p.at_statement();
            p.release(mark);
        }
    }

    fn stmt(&mut self, p: &mut Proc, stmt: &Stmt) {
        match stmt {
            Stmt::Set(var, value) => self.store(p, var, value),
            Stmt::If { arms, otherwise } => {
                let end = p.label();
                for (cond, body) in arms {
                    let next = p.label();
                    self.expr_false(p, cond, &next);
                    self.stmts(p, body);
                    if p.reachable() {
                        p.jump(&end);
                    }
                    p.place(&next);
                }
                self.stmts(p, otherwise);
                p.place(&end);
            }
            Stmt::Call(call) => self.call_stmt(p, call),
            Stmt::Return => match self.scope.return_label.clone() {
                Some(label) => p.jump(&label),
                None => p.ret(),
            },
        }
    }

    /// Whether a script's blocks are reachable for this program's locals.
    pub fn declare_script_locals(&mut self, script: &SimId, first: u32) -> u32 {
        let mut next = first;
        if let Some(s) = self.ctx.module.scripts.get(script) {
            for var in &s.vars {
                if self
                    .ctx
                    .hoisted
                    .get(&(script.clone(), var.index))
                    .is_some_and(|owner| self.runs_owner(owner))
                {
                    continue;
                }
                self.local_vars.insert((script.clone(), var.index), next);
                next += 1;
            }
        }
        next
    }

    /// The group whose parent is `form`.
    pub fn group_of(&self, form: &FormKey) -> Option<SimId> {
        self.ctx.group_of_parent.get(form).cloned()
    }
}

/// The comparison word.
pub(crate) fn cmp_word(op: CmpOp) -> &'static str {
    match op {
        CmpOp::Eq => "eq",
        CmpOp::Ne => "ne",
        CmpOp::Lt => "lt",
        CmpOp::Le => "le",
        CmpOp::Gt => "gt",
        CmpOp::Ge => "ge",
    }
}

fn join(a: Ty, b: Ty) -> Ty {
    match (a, b) {
        (Ty::Str, _) | (_, Ty::Str) => Ty::Str,
        (Ty::Float, _) | (_, Ty::Float) => Ty::Float,
        _ => Ty::Int,
    }
}

/// A variable for the report.
pub(crate) fn var_name(var: &VarRef) -> String {
    match var {
        VarRef::Local { script, index, .. } => format!("{script} var {index}"),
        VarRef::Quest { quest, index, .. } => format!("{quest} var {index}"),
        VarRef::Global(id) => id.to_string(),
        VarRef::Hoisted { owner, index, .. } => format!("{owner}.var {index}"),
        VarRef::Temp(n) => format!("temp {n}"),
    }
}

/// `x`, or when `x` is a number above 1 beside a `GetHealthPercentage`
/// call `other`, `x` as a fraction of 100.
fn percent_of(x: &Expr, other: &Expr) -> Expr {
    let is_health = matches!(other, Expr::Call(c)
        if matches!(&c.func, crate::ir::Func::Known(id) if id.name() == "GetHealthPercentage"));
    match x {
        Expr::Int(v) if is_health && *v > 1 => Expr::Float(*v as f32 / 100.0),
        Expr::Float(v) if is_health && *v > 1.0 => Expr::Float(*v / 100.0),
        _ => x.clone(),
    }
}
