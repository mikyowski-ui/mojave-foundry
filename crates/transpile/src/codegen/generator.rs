//! The generator of one program: expressions, conditions, variables,
//! references and statements (spec 5.4, 5.8, 5.10). Function calls are in
//! `calls.rs`; the per-construct procedures in `dialogue.rs`, `world.rs`,
//! `quest.rs`, `packages.rs` and `programs.rs`.

use std::collections::{BTreeMap, BTreeSet};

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

/// System locals of every object program (spec 5.4).
pub(crate) mod locals {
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
        loop {
            let mut changed = false;
            for (to, from) in &copies {
                let codes = ref_codes.get(from).cloned().unwrap_or_default();
                let entry = ref_codes.entry(to.clone()).or_default();
                for code in codes {
                    changed |= entry.insert(code);
                }
            }
            if !changed {
                break;
            }
        }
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
        let activated = activated(module, numbers, &walk, &ref_codes);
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
        Self {
            module,
            numbers,
            facts,
            settings,
            hoisted,
            ref_codes,
            passing: passing_refs(module),
            group_of_parent,
            groups_of_child,
            units_per_hex: crate::packages::UNITS_PER_HEX,
            units_by_map: BTreeMap::new(),
            message_readers: BTreeMap::new(),
            activated,
            objects_by_program,
        }
    }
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
fn sets_in<'s>(stmts: &'s [Stmt], out: &mut Vec<(&'s VarRef, bool)>) {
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
    let critter_base = |form: &FormKey| {
        numbers
            .slots
            .get(form)
            .and_then(|s| s.placed.as_ref())
            .filter(|o| o.kind == crate::ir::PlacedKind::Critter)
            .and_then(|o| o.base.clone())
    };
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
    /// The report owner.
    pub owner: String,
    /// The report section of statements and conditions.
    pub section: Option<Section>,
    /// Temporaries of `VarRef::Temp` and of result-script variables.
    pub temps: BTreeMap<TempKey, u32>,
    /// Inside a critter's `use_p_proc`: another object activated it.
    pub scripted_use: bool,
    /// Inside a floated line's scripts (`fl_<t>`): a `Say` there is not
    /// lowered, so that a line cannot say itself.
    pub in_float: bool,
    /// Inside an object's scripted activation (`act_p`): the instance
    /// local holding the action reference (the actor another script, or
    /// the object's own, named).
    pub action_local: Option<u32>,
    /// Inside a critter's `talk_p_proc`: the player is the action
    /// reference (the engine runs it with no source object).
    pub action_player: bool,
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
    /// The speaker's dialogue, in a critter program.
    pub dialogue: Option<super::DialoguePlan>,
    /// Procedures made while another is open, added after it.
    pub polls: Vec<Proc>,
    /// Topics (plan indices) a `Say` floats from, generated as `fl_<t>`
    /// after the rest of a critter program.
    pub pending_floats: BTreeSet<usize>,
    /// The `fl_<t>` procedures already emitted ([`Self::float_procs`]).
    pub floats_emitted: BTreeSet<usize>,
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
    /// A critter program with scripted conversations
    /// (`super::conversation`): its state and next-line-time locals.
    pub cv_local: Option<(u32, u32)>,
}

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
            dialogue: None,
            polls: Vec::new(),
            pending_floats: BTreeSet::new(),
            floats_emitted: BTreeSet::new(),
            say_done_live: false,
            compact: false,
            book: None,
            act_local: None,
            cv_local: None,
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
    fn temp_key(&self, var: &VarRef) -> Option<TempKey> {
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
    fn load_raw(&mut self, p: &mut Proc, var: &VarRef) -> Ty {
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

    /// Pushes the code of a reference value for a `ref` variable.
    fn ref_code(&mut self, p: &mut Proc, value: &Expr) {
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
        let codes: Vec<RefCode> = self
            .ctx
            .ref_codes
            .get(var)
            .map(|c| c.iter().copied().filter(|c| *c != 0).collect())
            .unwrap_or_default();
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
                -2 => self.self_obj(p),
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
            RefExpr::SelfRef => self.self_obj(p),
            RefExpr::Action => {
                if self.scope.action_player {
                    p.host(hw::DUDE_OBJ);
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
        self.ctx
            .facts
            .placement
            .of_reference(of)
            .find_map(|o| o.linked_ref.clone())
            .or_else(|| self.ctx.module.linked.get(of).cloned())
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
    /// one target for all of them, or per slot in a critter program.
    pub fn own_linked(&self) -> Result<Vec<(Option<u32>, FormKey)>, &'static str> {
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
            return Ok(vec![(None, target)]);
        }
        if self.actor.is_none() {
            return Err(
                "the program's references have different linked references and no slot to tell \
                 them apart; read as none",
            );
        }
        Ok(own
            .iter()
            .filter_map(|(r, t)| {
                let k = self.ctx.numbers.slots.get(r)?.k;
                Some((Some(k), t.clone()?))
            })
            .collect())
    }

    /// Pushes the object of the linked reference of `inner` (spec 5.8:
    /// a placed reference's slot).
    fn linked_object(&mut self, p: &mut Proc, inner: &RefExpr) {
        match inner {
            RefExpr::Placed(form) => match self.linked_target(form) {
                Some(target) => self.slot_object(p, &target),
                None => {
                    self.fallback(
                        "a reference with no linked reference in the slice; read as none",
                    );
                    p.push_i(0);
                }
            },
            RefExpr::SelfRef if self.scope.has_self => match self.own_linked() {
                Ok(targets) if targets.len() == 1 && targets[0].0.is_none() => {
                    let target = targets[0].1.clone();
                    self.slot_object(p, &target);
                }
                Ok(targets) => {
                    let end = p.label();
                    for (k, target) in targets {
                        let next = p.label();
                        let k = k.unwrap_or(0) as i32;
                        p.branch_false(&next, |p| {
                            p.push_i(locals::SLOT as i32);
                            p.host(hw::LOCAL_VAR);
                            p.push_i(k);
                            p.binary("eq");
                        });
                        self.slot_object(p, &target);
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
            _ => {
                self.fallback(
                    "the linked reference of a reference known only at run time; read as none",
                );
                p.push_i(0);
            }
        }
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
                p.branch_false(label, |p| {
                    self.expr(p, other);
                });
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
                p.branch_false(label, |p| {
                    self.expr(p, other);
                    p.unary("not");
                });
                self.free_test(p, mark);
            }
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
        self.stmts(p, body);
        p.place(&end);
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
