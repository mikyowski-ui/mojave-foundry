//! State that one program writes and another reads through an actor
//! (a middle pass, after [`crate::packages`]): what a terminal that turns
//! on a robot, the robot's own script and its packages share.
//!
//! - **Linked references** (`Module::linked`): every placed reference whose
//!   code reads its linked reference (`GetLinkedRef`, `X.GetLinkedRef`, a
//!   condition run on the linked reference) gets its `XLKR` recorded, from
//!   the placement index (`linked_ref`) or the MIR. The target needs a slot
//!   (spec 5.8; `RefUses::LINKED`) unless it is a marker. Code is the
//!   reference's: an actor's script, the INFOs it says and its packages; a
//!   terminal's menu items; an object base's script. A link read through a
//!   `ref` variable (`Next.GetLinkedRef`) is one of every reference the
//!   variable can hold ([`crate::ref_flow`]).
//! - **Actor values used as state** (`Variable01` to `Variable10`,
//!   [`ActorValue::is_state`]): read or written by `GetAV`/`SetAV`/`ModAV`
//!   in scripts and conditions. Fallout 2 has no such per-critter value a
//!   script of another object can read (gap R), so each placed actor some
//!   code names gets one campaign global per value
//!   ([`GlobalPurpose::ActorState`], `SimId(Ref, reference, actor_sub::AV + n)`,
//!   initially 0), and a slot (`RefUses::SCRIPT`: a script names it). Who
//!   is named: the running actor (its own placements), a placed reference,
//!   or a linked reference resolved here; a value read through a `ref`
//!   variable or the action reference is resolved at run time against the
//!   references that have a global (see the lowering).
//!
//! This pass's own rule (the spec has none): a value of an actor nothing
//! in the slice names gets no global. A condition term on a value no
//! global holds (an actor outside the slice, the player) goes back to the
//! reported fallback of 0 that spec 4.8 gives an actor value with no
//! engine read, so the lowering of such a term is what it was before.

use std::collections::{BTreeMap, BTreeSet};

use crate::build::Pass;
use crate::ir::{
    ActorValue, BinOp, Call, CmpOp, Cond, Event, Expr, FormKey, Func, Global, GlobalPurpose, HexAt,
    PlacedKind, RefEntry, RefExpr, RefUses, SimId, SimKind, Stmt, VarTy, actor_sub, global_name,
};

/// The functions whose first argument is an actor value.
const AV_FUNCTIONS: &[&str] = &[
    "GetActorValue",
    "GetBaseActorValue",
    "GetPermanentActorValue",
    "SetActorValue",
    "ModActorValue",
    "RestoreActorValue",
];

/// The pseudo actor value of a critter's activation mailbox: another
/// object's code that activates the critter (`X.Activate`) sets the
/// critter's mailbox global to 1, and the critter's own program runs its
/// `OnActivate` blocks on its next tick and clears it. The engine's
/// `use_obj` on a critter loots it, never running its use procedure.
/// Not an actor value of the game (those are below 0x100), so no state
/// function reads it.
pub const ACTIVATION_AV: u32 = 0xFF;

/// The pseudo actor value of a patrolling actor's restraint
/// (`SetRestrained`): 1 holds it where it stands while its patrol package
/// runs (`codegen::packages`, "Patrol points"). Kept in a global, as any
/// program may set or clear it. Only an actor whose patrol runs a script
/// at some point has one; `SetRestrained` on any other actor does nothing.
pub const RESTRAINED_AV: u32 = 0xFE;

/// The pseudo actor value of the map the player last saw an actor with
/// presence copies on (its number and one; 0: not yet seen). Only an actor
/// with a package that leaves it where it is has one
/// ([`crate::ir::SlotPresence::stays`]).
pub const SEEN_AV: u32 = 0xFD;

/// The pseudo actor value of the game time somebody a script sent off is
/// through the door of the map they leave ([`crate::comes_in`]).
pub const DUE_IN_AV: u32 = 0xF1;

/// The pseudo actor value of the map they left then (its number and one).
pub const CAME_FROM_AV: u32 = 0xF0;

/// The pseudo actor value of the damage a thing has taken
/// ([`crate::destruction`]).
pub const DAMAGE_AV: u32 = 0xFA;

/// The pseudo actor value of a thing set destroyed (`SetDestroyed`): 1
/// while nobody can use it, talk to it or go through it.
pub const DESTROYED_AV: u32 = 0xF6;

/// The pseudo actor value of the shot a script asked of an actor
/// (`codegen::shooting`): the number of the shot times
/// [`SHOT_UNIT`] and the bursts still to come; 0 none.
pub const SHOT_AV: u32 = 0xF9;
/// The pseudo actor value of the game time that actor's next burst is due.
pub const SHOT_DUE_AV: u32 = 0xF8;
/// See [`SHOT_AV`].
pub const SHOT_UNIT: i32 = 1000;

/// The pseudo actor value of a door's open state, in `GetOpenState`'s values
/// ([`crate::runtime_state::open_state`]). The engine's `obj_is_open` asks for
/// the picture's frame, and a converted door has one, so it never says yes:
/// the door's own program keeps the state, at every use and every scripted
/// opening, and applies it when its map loads. Only the doors of
/// [`kept_doors`] have one.
pub const DOOR_AV: u32 = 0xF5;

/// The pseudo actor value of an actor's inactive state, as another's code
/// asks for it (`X.SetUnconscious`): 0 nothing asked, [`SLEEP`] or [`WAKE`].
/// The actor's own program takes it up and clears it.
pub const UNCONSCIOUS_AV: u32 = 0xF2;
/// See [`UNCONSCIOUS_AV`].
pub const SLEEP: i32 = 1;
/// See [`UNCONSCIOUS_AV`].
pub const WAKE: i32 = 2;
/// Added by the actor's own program while he is switched off: the low part
/// of the global is what was asked and is not yet taken up, this part is
/// what he is (another's `GetUnconscious`).
pub const IS_OFF: i32 = 4;

/// The global of state value `av` of a placed reference.
pub fn av_global(reference: &FormKey, av: u32) -> SimId {
    SimId::new(SimKind::Ref, reference.clone(), actor_sub::AV + av)
}

/// The state actor value a call reads or writes, when it is one.
pub fn state_av(call: &Call) -> Option<u32> {
    let Func::Known(id) = &call.func else {
        return None;
    };
    if !AV_FUNCTIONS.contains(&id.name()) {
        return None;
    }
    match call.args.first() {
        Some(Expr::Int(v)) => u32::try_from(*v).ok().filter(|&v| ActorValue(v).is_state()),
        _ => None,
    }
}

/// What a body of code runs as: the references `SelfRef` means there.
#[derive(Debug, Clone, Default)]
pub(crate) struct Context {
    /// Whether the running object is an actor (an actor value of it is
    /// meaningful).
    actor: bool,
    /// The references running it.
    pub(crate) selves: Vec<FormKey>,
    /// Its statements and conditions.
    bodies: Vec<Vec<Stmt>>,
    conds: Vec<Cond>,
}

/// Every call and reference expression of a body, in order.
#[derive(Default)]
pub(crate) struct Found {
    pub(crate) calls: Vec<Call>,
    refs: Vec<RefExpr>,
    /// Those it compares or takes for a condition ([`asked_about`]).
    asked: Vec<RefExpr>,
}

/// Every call of a body, in order.
pub(crate) fn calls_in(body: &[Stmt]) -> Vec<Call> {
    let mut found = Found::default();
    found.stmts(body);
    found.calls
}

impl Found {
    fn reference(&mut self, r: &RefExpr) {
        self.refs.push(r.clone());
    }

    fn call(&mut self, call: &Call) {
        self.calls.push(call.clone());
        if let Some(on) = &call.on {
            self.reference(on);
        }
        for arg in &call.args {
            self.expr(arg);
        }
    }

    fn expr(&mut self, expr: &Expr) {
        match expr {
            Expr::Ref(r) => self.reference(r),
            Expr::Call(call) => self.call(call),
            Expr::Unary(_, inner) => self.expr(inner),
            Expr::Binary(_, a, b) => {
                self.expr(a);
                self.expr(b);
            }
            Expr::Int(_) | Expr::Float(_) | Expr::Str(_) | Expr::Var(_) | Expr::Form(_) => {}
        }
    }

    fn stmts(&mut self, stmts: &[Stmt]) {
        for stmt in stmts {
            match stmt {
                Stmt::Set(_, value) => self.expr(value),
                Stmt::If { arms, otherwise } => {
                    for (cond, body) in arms {
                        self.expr(cond);
                        self.stmts(body);
                    }
                    self.stmts(otherwise);
                }
                Stmt::Call(call) => self.call(call),
                Stmt::Return => {}
            }
        }
    }

    fn cond(&mut self, cond: &Cond) {
        match cond {
            Cond::Not(inner) => self.cond(inner),
            Cond::All(items) | Cond::Any(items) => items.iter().for_each(|c| self.cond(c)),
            Cond::Cmp { lhs, rhs, .. } => {
                self.expr(lhs);
                self.expr(rhs);
            }
            Cond::True | Cond::False | Cond::Fallback { .. } => {}
        }
    }

    pub(crate) fn of(context: &Context) -> Self {
        let mut found = Self::default();
        for body in &context.bodies {
            found.stmts(body);
        }
        for cond in &context.conds {
            found.cond(cond);
        }
        found
    }
}

fn script_bodies(pass: &Pass<'_>, script: &SimId) -> Vec<Vec<Stmt>> {
    pass.module
        .scripts
        .get(script)
        .map(|s| s.blocks.iter().map(|b| b.body.clone()).collect())
        .unwrap_or_default()
}

/// The contexts of the slice, in a fixed order: actors by base, terminal
/// programs by terminal, object scripts by script.
pub(crate) fn contexts(pass: &Pass<'_>) -> Vec<Context> {
    let module = &*pass.module;
    let mut out = Vec::new();
    for actor in module.actors.values() {
        if actor.placements.is_empty() {
            continue;
        }
        let mut context = Context {
            actor: true,
            selves: actor.placements.clone(),
            ..Context::default()
        };
        if let Some(script) = &actor.script {
            context.bodies.extend(script_bodies(pass, script));
        }
        if let Some(dialogue) = module.dialogues.get(&actor.base) {
            for node in &dialogue.nodes {
                context.conds.push(node.condition.clone());
                if let Some(info) = module.infos.get(&node.info) {
                    for block in info.begin.iter().chain(&info.end) {
                        context.bodies.push(block.body.clone());
                    }
                }
            }
        }
        // What it runs at its patrol points.
        for script in crate::packages::patrol_scripts(module, &actor.base) {
            context.bodies.extend(script_bodies(pass, &script));
        }
        for package in &actor.packages {
            if let Some(p) = module.packages.get(package) {
                context.conds.push(p.condition.clone());
                for (_, script) in &p.events {
                    if let Some(script) = script {
                        context.bodies.extend(script_bodies(pass, script));
                    }
                }
            }
        }
        out.push(context);
    }
    for program in module.terminal_programs.values() {
        let mut context = Context {
            actor: false,
            selves: program.references.clone(),
            ..Context::default()
        };
        for menu in &program.menus {
            let Some(terminal) = module.terminals.get(menu) else {
                continue;
            };
            for item in &terminal.items {
                context.conds.push(item.condition.clone());
                if let Some(script) = &item.script {
                    context.bodies.extend(script_bodies(pass, script));
                }
            }
        }
        out.push(context);
    }
    let mut by_script: BTreeMap<SimId, Vec<FormKey>> = BTreeMap::new();
    for (reference, objects) in pass.placed {
        let Some(object) = objects.first() else {
            continue;
        };
        if object.kind == PlacedKind::Critter {
            continue;
        }
        let script = object
            .base
            .as_ref()
            .or_else(|| {
                pass.source
                    .refs
                    .get(reference)
                    .and_then(|r| r.base.as_ref())
            })
            .and_then(|b| pass.source.bases.get(b))
            .and_then(|b| b.script.as_ref())
            .map(|s| SimId::of(SimKind::Script, s))
            .filter(|s| module.scripts.contains_key(s));
        if let Some(script) = script {
            by_script.entry(script).or_default().push(reference.clone());
        }
    }
    for (script, selves) in by_script {
        out.push(Context {
            actor: false,
            selves,
            bodies: script_bodies(pass, &script),
            conds: Vec::new(),
        });
    }
    out
}

/// The result scripts of the lines each speaker says in a talk window.
pub(crate) fn talk_contexts(pass: &Pass<'_>) -> Vec<Context> {
    let module = &*pass.module;
    let mut out = Vec::new();
    for (speaker, dialogue) in &module.dialogues {
        let mut context = Context {
            actor: true,
            selves: module
                .actors
                .get(speaker)
                .map(|a| a.placements.clone())
                .unwrap_or_default(),
            ..Context::default()
        };
        for node in &dialogue.nodes {
            if let Some(info) = module.infos.get(&node.info) {
                for block in info.begin.iter().chain(&info.end) {
                    context.bodies.push(block.body.clone());
                }
            }
        }
        out.push(context);
    }
    out
}

/// The code that runs with no object of its own: the quest scripts' and
/// stage result scripts', one context per quest, and the watched items'
/// scripts ([`crate::item_events`]).
pub(crate) fn unplaced_contexts(pass: &Pass<'_>) -> Vec<Context> {
    let mut out = Vec::new();
    for quest in pass.module.quests.values() {
        let mut context = Context::default();
        if let Some(script) = &quest.script {
            context.bodies.extend(script_bodies(pass, script));
        }
        for stage in &quest.stages {
            for entry in &stage.entries {
                if let Some(script) = &entry.script {
                    context.bodies.extend(script_bodies(pass, script));
                }
            }
        }
        out.push(context);
    }
    for life in &pass.module.afterlives {
        out.push(Context {
            bodies: life.bodies.clone(),
            ..Context::default()
        });
    }
    for script in pass.module.item_scripts.values() {
        out.push(Context {
            bodies: script_bodies(pass, script),
            ..Context::default()
        });
    }
    out
}

/// The object script of a placed non-critter reference's base.
pub(crate) fn object_script<'p>(
    pass: &'p Pass<'_>,
    reference: &FormKey,
) -> Option<&'p crate::ir::Script> {
    let object = pass.placement(reference)?;
    let base = object.base.as_ref().or_else(|| {
        pass.source
            .refs
            .get(reference)
            .and_then(|r| r.base.as_ref())
    })?;
    let script = pass.source.bases.get(base)?.script.as_ref()?;
    pass.module.scripts.get(&SimId::of(SimKind::Script, script))
}

/// Whether a placed object (no critter, no marker but a trigger volume)
/// runs `OnActivate` blocks: another script's activation of it gets a
/// mailbox its own program reads.
fn has_on_activate(pass: &Pass<'_>, reference: &FormKey) -> bool {
    pass.placement(reference)
        .is_some_and(|o| o.kind != PlacedKind::Critter && (!o.marker || o.trigger.is_some()))
        && object_script(pass, reference)
            .is_some_and(|s| s.blocks.iter().any(|b| b.event == Event::OnActivate))
}

/// Whether a script body activates its own object (`Activate` with no
/// reference or on `GetSelf`).
fn activates_self(body: &[Stmt]) -> bool {
    crate::ir::visit::calls_in_stmts(body).iter().any(|c| {
        matches!(&c.func, Func::Known(id) if id.name() == "Activate")
            && matches!(c.on, None | Some(RefExpr::SelfRef))
    })
}

/// `Module::door_exits`: the exit grid hexes of each teleport door that
/// a script activates, on the door's own map (the slice's exits). A door
/// is activated by another script naming it (`X.Activate`, by a
/// reference or a linked reference), by its own script outside an
/// `OnActivate` block or by an activation parent.
fn door_exits(pass: &mut Pass<'_>, contexts: &[Context]) {
    let mut doors: BTreeSet<FormKey> = BTreeSet::new();
    let quests = unplaced_contexts(pass);
    for context in contexts.iter().chain(&quests) {
        for call in &Found::of(context).calls {
            if let Func::Known(id) = &call.func
                && id.name() == "Activate"
                && let Some(on @ (RefExpr::Placed(_) | RefExpr::Linked(_))) = &call.on
            {
                doors.extend(named(pass, context, on));
            }
        }
    }
    for (reference, objects) in pass.placed {
        if objects.first().is_none_or(|o| o.kind != PlacedKind::Door) {
            continue;
        }
        if object_script(pass, reference).is_some_and(|s| {
            s.blocks
                .iter()
                .any(|b| b.event != Event::OnActivate && activates_self(&b.body))
        }) {
            doors.insert(reference.clone());
        }
    }
    // One with a script of its own: the player's step activates it.
    doors.extend(crate::gates::with_a_script(pass));
    // One an activation parent activates: told from a door that only opens.
    doors.extend(pass.module.activations.parents.keys().cloned());
    for door in doors {
        let Some(object) = pass
            .placed
            .get(&door)
            .and_then(|list| list.iter().find(|o| !o.presence))
            .filter(|o| o.kind == PlacedKind::Door)
        else {
            continue;
        };
        // Its exit grids, else (a slice without them) its own hex.
        let mut grids: Vec<HexAt> = pass
            .slice
            .door_grids
            .get(&object.map)
            .into_iter()
            .flatten()
            .filter(|(d, _)| *d == door)
            .map(|(_, at)| *at)
            .collect();
        if grids.is_empty() {
            grids = pass
                .slice
                .exits
                .get(&object.map)
                .into_iter()
                .flatten()
                .filter(|(d, _, _)| *d == door)
                .map(|(_, at, _)| *at)
                .collect();
        }
        if !grids.is_empty() {
            pass.module.door_exits.insert(door, grids);
        }
    }
}

/// The load doors with a script that some script activates without naming an
/// actor (`rRef.Activate`; what a variable can hold is followed,
/// [`crate::ref_flow`]): their blocks run for the door itself.
fn asked_by_nobody(pass: &Pass<'_>) -> BTreeSet<FormKey> {
    let doors = crate::gates::with_a_script(pass);
    let mut out = BTreeSet::new();
    with_flow(pass, |script, found, references| {
        for call in &found.calls {
            if let Func::Known(id) = &call.func
                && id.name() == "Activate"
                && !matches!(call.args.first(), Some(Expr::Ref(_)))
                && let Some(on) = &call.on
                && *on != RefExpr::SelfRef
            {
                let reached = references(script, on).into_iter();
                out.extend(reached.filter(|r| doors.contains(r)));
            }
        }
    });
    out
}

/// A reference's linked reference: the placement index's, else the MIR's.
pub(crate) fn linked_of(pass: &Pass<'_>, reference: &FormKey) -> Option<FormKey> {
    pass.placement(reference)
        .and_then(|o| o.linked_ref.clone())
        .or_else(|| {
            pass.source
                .refs
                .get(reference)
                .and_then(|r| r.linked_ref.clone())
        })
}

pub(crate) fn is_critter(pass: &Pass<'_>, reference: &FormKey) -> bool {
    pass.placement(reference)
        .is_some_and(|o| o.kind == PlacedKind::Critter)
}

/// Adds a reference's entry (spec 5.8) or the reason to an existing one.
pub(crate) fn need_ref(pass: &mut Pass<'_>, reference: &FormKey, why: RefUses) {
    if let Some(entry) = pass.module.refs.get_mut(reference) {
        entry.why.insert(why);
        return;
    }
    if is_marker(pass, reference) {
        // A marker needs no slot: its hex is a constant.
        return;
    }
    add_ref(pass, reference, why);
}

/// True for a trigger volume: a place, and no object.
fn is_volume(pass: &Pass<'_>, reference: &FormKey) -> bool {
    pass.placement(reference)
        .is_some_and(|o| o.marker && o.trigger.is_some())
}

/// True for a reference placed as a marker only.
fn is_marker(pass: &Pass<'_>, reference: &FormKey) -> bool {
    pass.placed
        .get(reference)
        .is_some_and(|list| list.iter().all(|o| o.marker))
}

fn add_ref(pass: &mut Pass<'_>, reference: &FormKey, why: RefUses) {
    let Some(first) = pass.placement(reference).cloned() else {
        return;
    };
    let row = pass.source.refs.get(reference);
    let base = first
        .base
        .clone()
        .or_else(|| row.and_then(|r| r.base.clone()))
        .unwrap_or_else(FormKey::converter);
    pass.module.refs.insert(
        reference.clone(),
        RefEntry {
            form: reference.clone(),
            editor_id: row.and_then(|r| r.editor_id.clone()),
            base,
            area: first.map.clone(),
            mobile: first.kind == PlacedKind::Critter,
            why,
        },
    );
}

/// The references a reference expression names in a context (statically;
/// a variable or the action reference names none).
pub(crate) fn named(pass: &Pass<'_>, context: &Context, r: &RefExpr) -> Vec<FormKey> {
    match r {
        RefExpr::SelfRef => context.selves.clone(),
        RefExpr::Placed(form) => vec![form.clone()],
        RefExpr::Linked(inner) => named(pass, context, inner)
            .iter()
            .filter_map(|s| linked_of(pass, s))
            .collect(),
        RefExpr::Player | RefExpr::Action | RefExpr::Var(_) => Vec::new(),
    }
}

/// The references whose linked reference the code reads.
fn linkers(pass: &Pass<'_>, context: &Context, r: &RefExpr, out: &mut BTreeSet<FormKey>) {
    if let RefExpr::Linked(inner) = r {
        out.extend(named(pass, context, inner));
        linkers(pass, context, inner, out);
    }
}

/// The references whose linked reference the module's scripts read through
/// a `ref` variable ([`crate::ref_flow`]).
fn held_linkers(pass: &Pass<'_>) -> BTreeSet<FormKey> {
    let mut out = BTreeSet::new();
    with_flow(pass, |script, found, references| {
        for r in &found.refs {
            if let RefExpr::Linked(inner) = r
                && matches!(**inner, RefExpr::Var(_))
            {
                out.extend(references(script, inner));
            }
        }
    });
    out
}

/// The trigger volumes and things with `OnActivate` blocks that code
/// activates out of a `ref` variable.
fn activated_by_variable(pass: &Pass<'_>) -> BTreeSet<FormKey> {
    let mut out = BTreeSet::new();
    with_flow(pass, |script, found, references| {
        for call in &found.calls {
            if matches!(&call.func, Func::Known(id) if id.name() == "Activate")
                && let Some(on @ RefExpr::Var(_)) = &call.on
            {
                out.extend(references(script, on));
            }
        }
    });
    out.retain(|r| has_on_activate(pass, r));
    out
}

/// The references a body asks about by name of a variable: compared, or a
/// bare condition (`if rPlace`, `if rPlace != 0 && ..`).
fn asked_about(body: &[Stmt]) -> Vec<RefExpr> {
    fn side(expr: &Expr, out: &mut Vec<RefExpr>) {
        match expr {
            Expr::Ref(r @ (RefExpr::Var(_) | RefExpr::Linked(_))) => out.push(r.clone()),
            Expr::Var(var) if crate::codegen::var_ty(var) == Some(VarTy::Ref) => {
                out.push(RefExpr::Var(var.clone()));
            }
            _ => {}
        }
    }
    fn test(expr: &Expr, out: &mut Vec<RefExpr>) {
        match expr {
            Expr::Unary(_, inner) => test(inner, out),
            Expr::Binary(BinOp::And | BinOp::Or, a, b) => {
                test(a, out);
                test(b, out);
            }
            Expr::Binary(BinOp::Cmp(CmpOp::Eq | CmpOp::Ne), a, b) => {
                side(a, out);
                side(b, out);
            }
            other => side(other, out),
        }
    }
    let mut out = Vec::new();
    for stmt in body {
        if let Stmt::If { arms, otherwise } = stmt {
            for (cond, then) in arms {
                test(cond, &mut out);
                out.extend(asked_about(then));
            }
            out.extend(asked_about(otherwise));
        }
    }
    out
}

/// The markers at which a script makes something (`X.PlaceAtMe`), which it
/// asks about (`if X != 0`), measures from (`GetDistance X`, `X.GetDistance`)
/// or moves somebody onto (`MoveTo X`), and X is a variable or a link: they
/// need a number. So does one whose own link is taken out of a variable
/// (`X.GetLinkedRef`): the way goes on from it.
fn places_by_variable(pass: &Pass<'_>) -> BTreeSet<FormKey> {
    let mut out = BTreeSet::new();
    with_flow(pass, |script, found, references| {
        for call in &found.calls {
            if crate::codegen::made::makes(call)
                && let Some(on @ (RefExpr::Var(_) | RefExpr::Linked(_))) = &call.on
            {
                out.extend(references(script, on));
            }
            for place in crate::codegen::travel::places(call) {
                out.extend(references(script, place));
            }
        }
        for r in &found.asked {
            out.extend(references(script, r));
        }
    });
    let onward = held_linkers(pass).into_iter();
    out.extend(onward.filter(|r| linked_of(pass, r).is_some()));
    out.retain(|r| is_marker(pass, r));
    out
}

/// The guns scripts fire, by weapon, with which way each points
/// ([`crate::runtime_state::RuntimeState::guns`]).
pub(crate) fn guns(
    pass: &Pass<'_>,
) -> BTreeMap<FormKey, BTreeMap<FormKey, crate::runtime_state::Gun>> {
    let mut out: BTreeMap<FormKey, BTreeMap<FormKey, _>> = BTreeMap::new();
    let map = |r: &FormKey| pass.placement(r).map(|o| &o.map);
    let trigger = |gun: &FormKey, at: [i32; 3]| {
        let parents = pass.module.activations.parents.get(gun)?;
        let mut near = parents.iter().filter(|p| map(p) == map(gun));
        near.find_map(|p| {
            let by = pass.source.facings.get(p)?.at;
            Some((p.clone(), [0, 1, 2].map(|i| at[i] - by[i])))
        })
    };
    with_flow(pass, |script, found, references| {
        for call in &found.calls {
            let fires = matches!(&call.func, Func::Known(id) if id.name() == "FireWeapon");
            let Some(weapon) = crate::codegen::runtime::form_at(call, 0).filter(|_| fires) else {
                continue;
            };
            let on = call.on.clone().unwrap_or(RefExpr::SelfRef);
            for gun in references(script, &on) {
                if let Some(facing) = pass.source.facings.get(&gun) {
                    let aimed = crate::runtime_state::Gun {
                        turn: facing.turn,
                        set_off_by: trigger(&gun, facing.at),
                    };
                    let guns = out.entry(weapon.clone()).or_default();
                    guns.insert(gun, aimed);
                }
            }
        }
    });
    out
}

/// The doors whose open state is kept ([`DOOR_AV`]).
struct KeptDoors {
    doors: BTreeSet<FormKey>,
    /// Of those, the ones some code activates.
    activated: BTreeSet<FormKey>,
    /// Of those, the ones code reaches through a variable or a link: they
    /// need a slot.
    by_variable: BTreeSet<FormKey>,
}

/// The inner doors whose open state some code reads or sets
/// (`GetOpenState`, `SetOpenState`), which some code or an activation parent
/// activates (it shuts an open one), or which the source keeps from the
/// player's hand. A teleport door is a passage, not one of them.
fn kept_doors(pass: &Pass<'_>) -> KeptDoors {
    let grids: BTreeSet<&FormKey> = pass
        .slice
        .door_grids
        .values()
        .flatten()
        .map(|(door, _)| door)
        .collect();
    let inner = |r: &FormKey| {
        !pass.module.door_exits.contains_key(r)
            && !grids.contains(r)
            && pass.placement(r).is_some_and(|o| {
                (o.kind == PlacedKind::Door || o.opens) && !o.marker && o.object_id.is_some()
            })
    };
    let activations = &pass.module.activations;
    // What opens and is no door has no other way to: always kept.
    let opening = pass.slice.placement.objects.iter().filter(|o| o.opens);
    let mut out = KeptDoors {
        doors: activations
            .no_hand
            .iter()
            .chain(activations.parents.keys())
            .chain(opening.filter_map(|o| o.reference.as_ref()))
            .filter(|r| inner(r))
            .cloned()
            .collect(),
        activated: BTreeSet::new(),
        by_variable: BTreeSet::new(),
    };
    with_flow(pass, |script, found, references| {
        for call in &found.calls {
            let Func::Known(id) = &call.func else {
                continue;
            };
            let on = call.on.clone().unwrap_or(RefExpr::SelfRef);
            let activates = id.name() == "Activate";
            if !(activates && on != RefExpr::SelfRef
                || matches!(id.name(), "GetOpenState" | "SetOpenState"))
            {
                continue;
            }
            for r in references(script, &on).into_iter().filter(|r| inner(r)) {
                if activates {
                    out.activated.insert(r.clone());
                }
                if !matches!(on, RefExpr::SelfRef | RefExpr::Placed(_)) {
                    out.by_variable.insert(r.clone());
                }
                out.doors.insert(r);
            }
        }
    });
    for cond in crate::ir::visit::module_conditions(pass.module) {
        crate::ir::visit::exprs_in_cond(cond, &mut |e| {
            if let Expr::Call(call) = e
                && matches!(&call.func, Func::Known(id) if id.name() == "GetOpenState")
                && let Some(RefExpr::Placed(r)) = &call.on
                && inner(r)
            {
                out.doors.insert(r.clone());
            }
        });
    }
    out
}

/// Runs `body` over every script body of the module: its script, what it
/// calls and names, and what a reference expression in it can be.
fn with_flow(
    pass: &Pass<'_>,
    mut body: impl FnMut(&SimId, &Found, &dyn Fn(&SimId, &RefExpr) -> BTreeSet<FormKey>),
) {
    let module = &*pass.module;
    let mut by_script: BTreeMap<SimId, Vec<FormKey>> = BTreeMap::new();
    for reference in pass.placed.keys() {
        if let Some(script) = pass.names.ref_script(reference) {
            by_script
                .entry(SimId::of(SimKind::Script, script))
                .or_default()
                .push(reference.clone());
        }
    }
    let linked = |r: &FormKey| linked_of(pass, r);
    let running = |s: &SimId| by_script.get(s).cloned().unwrap_or_default();
    let env = crate::ref_flow::Env {
        linked: &linked,
        running: &running,
        activators: &module.activators,
    };
    let flow = crate::ref_flow::RefFlow::of(module, &env);
    for (script, statements) in crate::ir::visit::module_bodies(module) {
        let mut found = Found::default();
        found.stmts(statements);
        found.asked = asked_about(statements);
        body(script, &found, &|s, r| flow.references(s, r, &env));
    }
}

/// The condition function index of an actor-value function.
fn cond_index(name: &str) -> u16 {
    match name {
        "GetBaseActorValue" => 277,
        "GetPermanentActorValue" => 495,
        _ => 14,
    }
}

/// `cond` with every state-value term whose actor holds no global (by
/// `kept`) replaced by the fallback of spec 4.8 (0, reported), simplified.
/// The names of the reverted terms are pushed to `reverted`, for their
/// fallback diagnostics.
fn revert(cond: &Cond, kept: &dyn Fn(&RefExpr, u32) -> bool, reverted: &mut Vec<String>) -> Cond {
    fn walk(cond: &Cond, kept: &dyn Fn(&RefExpr, u32) -> bool, reverted: &mut Vec<String>) -> Cond {
        match cond {
            Cond::Not(inner) => Cond::Not(Box::new(walk(inner, kept, reverted))),
            Cond::All(items) => Cond::All(items.iter().map(|c| walk(c, kept, reverted)).collect()),
            Cond::Any(items) => Cond::Any(items.iter().map(|c| walk(c, kept, reverted)).collect()),
            Cond::Cmp { lhs, op, rhs } => {
                let Expr::Call(call) = lhs else {
                    return cond.clone();
                };
                let Some(av) = state_av(call) else {
                    return cond.clone();
                };
                let on = call.on.clone().unwrap_or(RefExpr::SelfRef);
                if kept(&on, av) {
                    return cond.clone();
                }
                let Func::Known(id) = &call.func else {
                    return cond.clone();
                };
                reverted.push(id.name().to_owned());
                let leaf = Cond::Fallback {
                    function: cond_index(id.name()),
                    name: id.name().to_owned(),
                    value: 0.0,
                    report: true,
                };
                let literal = match rhs {
                    Expr::Int(v) => Some(f64::from(*v)),
                    Expr::Float(v) => Some(f64::from(*v)),
                    _ => None,
                };
                match literal {
                    Some(value) if op.holds(0.0, value) => leaf,
                    Some(_) => Cond::Not(Box::new(leaf)),
                    None => Cond::Cmp {
                        lhs: Expr::Float(0.0),
                        op: *op,
                        rhs: rhs.clone(),
                    },
                }
            }
            Cond::True | Cond::False | Cond::Fallback { .. } => cond.clone(),
        }
    }
    crate::cond::simplify(&walk(cond, kept, reverted))
}

/// The diagnostic cond lowering writes for an actor-value term with no
/// engine read (spec 4.9), for a reverted term.
fn fallback_diag(owner: &SimId, name: &str) -> crate::diag::Diag {
    crate::diag::Diag::warning(
        crate::diag::Category::ConditionFallback,
        format!("{name} taken as 0"),
    )
    .owned_by(owner)
    .about(name.to_owned())
}

/// Whether a state value of what `on` names, seen from `selves`, has a
/// global.
fn has_global(
    pass: &Pass<'_>,
    selves: &[FormKey],
    actor: bool,
    on: &RefExpr,
    av: u32,
    values: &BTreeSet<(FormKey, u32)>,
) -> bool {
    if *on == RefExpr::SelfRef && !actor {
        return false;
    }
    let context = Context {
        actor,
        selves: selves.to_vec(),
        ..Context::default()
    };
    named(pass, &context, on)
        .into_iter()
        .any(|r| values.contains(&(r, av)))
}

/// Puts back the fallback of every condition term on a state value no
/// global holds, in each condition the lowering reads.
fn revert_conditions(pass: &mut Pass<'_>, values: &BTreeSet<(FormKey, u32)>) {
    let module = &*pass.module;
    // The references `SelfRef` means for each owner of a condition.
    let mut by_info: BTreeMap<SimId, BTreeSet<FormKey>> = BTreeMap::new();
    let mut by_package: BTreeMap<SimId, BTreeSet<FormKey>> = BTreeMap::new();
    let mut by_menu: BTreeMap<SimId, BTreeSet<FormKey>> = BTreeMap::new();
    for actor in module.actors.values() {
        if let Some(dialogue) = module.dialogues.get(&actor.base) {
            for node in &dialogue.nodes {
                by_info
                    .entry(node.info.clone())
                    .or_default()
                    .extend(actor.placements.iter().cloned());
            }
        }
        for package in &actor.packages {
            by_package
                .entry(package.clone())
                .or_default()
                .extend(actor.placements.iter().cloned());
        }
    }
    for program in module.terminal_programs.values() {
        for menu in &program.menus {
            by_menu
                .entry(menu.clone())
                .or_default()
                .extend(program.references.iter().cloned());
        }
    }
    let none = BTreeSet::new();
    let selves = |map: &BTreeMap<SimId, BTreeSet<FormKey>>, id: &SimId| -> Vec<FormKey> {
        map.get(id).unwrap_or(&none).iter().cloned().collect()
    };
    let mut diags = Vec::new();
    let mut copies = Vec::new();
    let mut infos = Vec::new();
    for (id, info) in &module.infos {
        let s = selves(&by_info, id);
        let mut names = Vec::new();
        let kept = |on: &RefExpr, av: u32| has_global(pass, &s, true, on, av, values);
        infos.push((id.clone(), revert(&info.condition, &kept, &mut names)));
        diags.extend(names.iter().map(|n| fallback_diag(id, n)));
    }
    let mut packages = Vec::new();
    for (id, package) in &module.packages {
        let s = selves(&by_package, id);
        let mut names = Vec::new();
        let kept = |on: &RefExpr, av: u32| has_global(pass, &s, true, on, av, values);
        packages.push((id.clone(), revert(&package.condition, &kept, &mut names)));
        diags.extend(names.iter().map(|n| fallback_diag(id, n)));
    }
    let mut nodes = Vec::new();
    for (base, dialogue) in &module.dialogues {
        let s: Vec<FormKey> = module
            .actors
            .get(base)
            .map(|a| a.placements.clone())
            .unwrap_or_default();
        for (i, node) in dialogue.nodes.iter().enumerate() {
            let kept = |on: &RefExpr, av: u32| has_global(pass, &s, true, on, av, values);
            nodes.push((base.clone(), i, revert(&node.condition, &kept, &mut copies)));
        }
    }
    let mut slots = Vec::new();
    for (base, run) in &module.runs {
        let s: Vec<FormKey> = module
            .actors
            .get(base)
            .map(|a| a.placements.clone())
            .unwrap_or_default();
        for (i, slot) in run.slots.iter().enumerate() {
            let kept = |on: &RefExpr, av: u32| has_global(pass, &s, true, on, av, values);
            slots.push((base.clone(), i, revert(&slot.condition, &kept, &mut copies)));
        }
    }
    let mut items = Vec::new();
    for (id, terminal) in &module.terminals {
        let s = selves(&by_menu, id);
        for (i, item) in terminal.items.iter().enumerate() {
            let mut names = Vec::new();
            let kept = |on: &RefExpr, av: u32| has_global(pass, &s, false, on, av, values);
            items.push((id.clone(), i, revert(&item.condition, &kept, &mut names)));
            diags.extend(names.iter().map(|n| fallback_diag(&item.id, n)));
        }
    }
    let mut others = Vec::new();
    for (id, quest) in &module.quests {
        for (si, stage) in quest.stages.iter().enumerate() {
            for (ei, entry) in stage.entries.iter().enumerate() {
                let mut names = Vec::new();
                others.push((
                    id.clone(),
                    si,
                    ei,
                    revert(&entry.condition, &|_, _| false, &mut names),
                ));
                diags.extend(names.iter().map(|n| fallback_diag(&stage.id, n)));
            }
        }
    }
    let mut buttons = Vec::new();
    for (id, message) in &module.messages {
        for (i, (_, c)) in message.buttons.iter().enumerate() {
            let mut names = Vec::new();
            buttons.push((id.clone(), i, revert(c, &|_, _| false, &mut names)));
            diags.extend(names.iter().map(|n| fallback_diag(id, n)));
        }
    }
    let module = &mut *pass.module;
    module.diagnostics.extend(diags);
    for (id, c) in infos {
        if let Some(info) = module.infos.get_mut(&id) {
            info.condition = c;
        }
    }
    for (id, c) in packages {
        if let Some(package) = module.packages.get_mut(&id) {
            package.condition = c;
        }
    }
    for (base, i, c) in nodes {
        if let Some(node) = module
            .dialogues
            .get_mut(&base)
            .and_then(|d| d.nodes.get_mut(i))
        {
            node.condition = c;
        }
    }
    for (base, i, c) in slots {
        if let Some(slot) = module.runs.get_mut(&base).and_then(|r| r.slots.get_mut(i)) {
            slot.condition = c;
        }
    }
    for (id, i, c) in items {
        if let Some(item) = module
            .terminals
            .get_mut(&id)
            .and_then(|t| t.items.get_mut(i))
        {
            item.condition = c;
        }
    }
    for (id, si, ei, c) in others {
        if let Some(entry) = module
            .quests
            .get_mut(&id)
            .and_then(|q| q.stages.get_mut(si))
            .and_then(|s| s.entries.get_mut(ei))
        {
            entry.condition = c;
        }
    }
    for (id, i, c) in buttons {
        if let Some(button) = module
            .messages
            .get_mut(&id)
            .and_then(|m| m.buttons.get_mut(i))
        {
            button.1 = c;
        }
    }
}

/// The player's seat (the sitting model, `codegen::activation`): the
/// furniture the player sat on, packed as an arrival is (`map * 262144 +
/// hex * 4 + elevation`), -1 for none. Allocated only with
/// `Module::furniture`.
pub fn sit_global() -> SimId {
    SimId::new(SimKind::Global, FormKey::converter(), SIT_SUB)
}

/// The sub-index of [`sit_global`] (after the arrival's, 0x100).
pub const SIT_SUB: u32 = 0x101;

/// `Module::furniture`: when some code reads `GetSitting`, every placed
/// furniture reference (base `FURN`) whose script has an `OnActivate`
/// block; with them, [`sit_global`].
fn furniture(pass: &mut Pass<'_>, contexts: &[Context]) {
    let quests = unplaced_contexts(pass);
    let reads = contexts.iter().chain(&quests).any(|c| {
        Found::of(c)
            .calls
            .iter()
            .any(|call| matches!(&call.func, Func::Known(id) if id.name() == "GetSitting"))
    });
    if !reads {
        return;
    }
    let seats: Vec<FormKey> = pass
        .placed
        .keys()
        .filter(|r| {
            let base = pass
                .placement(r)
                .and_then(|o| o.base.clone())
                .or_else(|| pass.source.refs.get(*r).and_then(|x| x.base.clone()));
            base.and_then(|b| pass.source.bases.get(&b))
                .is_some_and(|b| b.sig == "FURN")
                && has_on_activate(pass, r)
        })
        .cloned()
        .collect();
    if seats.is_empty() {
        return;
    }
    pass.module.furniture.extend(seats);
    let id = sit_global();
    pass.module.globals.entry(id.clone()).or_insert(Global {
        id,
        purpose: GlobalPurpose::Runtime,
        name: "PLAYER_SITTING".to_owned(),
        ty: VarTy::Int,
        initial: -1,
    });
}

/// The placed actors `SetRestrained` can hold: those whose run walks a
/// patrol that runs a script, when some code restrains them.
fn restrained(pass: &Pass<'_>, contexts: &[Context]) -> BTreeSet<FormKey> {
    let module = &*pass.module;
    let patrollers: BTreeSet<&FormKey> = module
        .actors
        .values()
        .filter(|a| {
            module.runs.contains_key(&a.base)
                && !crate::packages::patrol_scripts(module, &a.base).is_empty()
        })
        .flat_map(|a| a.placements.iter())
        .collect();
    if patrollers.is_empty() {
        return BTreeSet::new();
    }
    let quests = unplaced_contexts(pass);
    let mut out = BTreeSet::new();
    for context in contexts.iter().chain(&quests) {
        for call in &Found::of(context).calls {
            if matches!(&call.func, Func::Known(id) if id.name() == "SetRestrained")
                && call.args.first() != Some(&Expr::Int(0))
            {
                let on = call.on.clone().unwrap_or(RefExpr::SelfRef);
                out.extend(
                    named(pass, context, &on)
                        .into_iter()
                        .filter(|r| patrollers.contains(r) && is_critter(pass, r)),
                );
            }
        }
    }
    out
}

/// The placed actors another's code switches off or wakes
/// (`X.SetUnconscious`), by name, link or what a `ref` variable can hold.
fn switched(pass: &Pass<'_>, contexts: &[Context]) -> BTreeSet<FormKey> {
    let other = |call: &Call| {
        matches!(&call.func, Func::Known(id) if id.name() == "SetUnconscious")
            && !matches!(call.on, None | Some(RefExpr::SelfRef | RefExpr::Player))
    };
    let mut out = BTreeSet::new();
    let quests = unplaced_contexts(pass);
    for context in contexts.iter().chain(&quests) {
        let found = Found::of(context);
        for call in found.calls.iter().filter(|c| other(c)) {
            if let Some(on) = &call.on {
                out.extend(named(pass, context, on));
            }
            // `set x to GetLinkedRef` and then `x.SetUnconscious`: a
            // terminal's items run for no script of a reference.
            if matches!(call.on, Some(RefExpr::Var(_))) {
                for r in found
                    .refs
                    .iter()
                    .filter(|r| matches!(r, RefExpr::Linked(_)))
                {
                    out.extend(named(pass, context, r));
                }
            }
        }
    }
    with_flow(pass, |script, found, references| {
        for call in found.calls.iter().filter(|c| other(c)) {
            if let Some(on) = &call.on {
                out.extend(references(script, on));
            }
        }
    });
    out.retain(|r| is_critter(pass, r));
    out
}

/// What the slice's code activates (`X.Activate`).
struct ActivatedByCode {
    /// The references named, with those a linked reference names.
    named: BTreeSet<FormKey>,
    /// A reference known only at run time (a `ref` variable, the linked
    /// reference of one) is activated too.
    unknown: bool,
}

fn activated_by_code(pass: &Pass<'_>, contexts: &[Context]) -> ActivatedByCode {
    let mut named_ones: BTreeSet<FormKey> = BTreeSet::new();
    let mut unknown = false;
    // Quest scripts, stage result scripts and watched items' scripts
    // activate too.
    for context in unplaced_contexts(pass).iter().chain(contexts) {
        for call in &Found::of(context).calls {
            if !matches!(&call.func, Func::Known(id) if id.name() == "Activate") {
                continue;
            }
            match &call.on {
                None | Some(RefExpr::SelfRef | RefExpr::Player | RefExpr::Action) => {}
                Some(RefExpr::Var(_)) => unknown = true,
                Some(on) => {
                    let targets = named(pass, context, on);
                    unknown |= targets.is_empty();
                    named_ones.extend(targets);
                }
            }
        }
    }
    ActivatedByCode {
        named: named_ones,
        unknown,
    }
}

/// The references the slice's code opens (`X.SetOpenState`).
fn opened_by_code(pass: &Pass<'_>, contexts: &[Context]) -> BTreeSet<FormKey> {
    let mut out = BTreeSet::new();
    if pass.source.activate_parents.is_empty() && pass.source.nameless_doors.is_empty() {
        return out;
    }
    for context in unplaced_contexts(pass).iter().chain(contexts) {
        for call in &Found::of(context).calls {
            if matches!(&call.func, Func::Known(id) if id.name() == "SetOpenState")
                && !matches!(call.args.first(), Some(Expr::Int(v))
                    if !crate::runtime_state::open_state::opens(*v))
            {
                let on = call.on.clone().unwrap_or(RefExpr::SelfRef);
                out.extend(named(pass, context, &on));
            }
        }
    }
    out
}

/// Whether a placed object (no critter, terminal or marker) has activation
/// parents or children.
fn is_linked_object(pass: &Pass<'_>, reference: &FormKey) -> bool {
    pass.module.activations.runs(reference)
        && pass.placement(reference).is_some_and(|o| {
            !matches!(o.kind, PlacedKind::Critter | PlacedKind::Terminal) && !o.marker
        })
}

/// Records linked references and allocates the state values' globals.
pub fn compile(pass: &mut Pass<'_>) {
    let contexts = contexts(pass);
    let ActivatedByCode {
        named: named_objects,
        unknown: activated_unknown,
    } = activated_by_code(pass, &contexts);
    let opened = opened_by_code(pass, &contexts);
    crate::activation_parents::compile(pass, &named_objects, &opened);
    // An object gets a mailbox only when named.
    let mut activated = named_objects.clone();
    door_exits(pass, &contexts);
    pass.module.asked_by_nobody = asked_by_nobody(pass);
    furniture(pass, &contexts);
    pass.module.beds = (pass.source.own_beds.iter())
        .filter(|r| pass.placed.contains_key(*r))
        .cloned()
        .collect();
    if !pass.source.water_sources.is_empty() {
        let placed_bases: BTreeSet<&FormKey> = pass
            .placed
            .values()
            .flatten()
            .filter_map(|obj| obj.base.as_ref())
            .collect();
        pass.module.water_sources = pass
            .source
            .water_sources
            .iter()
            .filter(|(base, _)| placed_bases.contains(base))
            .map(|(base, effect)| (base.clone(), *effect))
            .collect();
    }
    let KeptDoors {
        doors,
        activated: activated_doors,
        by_variable,
    } = kept_doors(pass);
    pass.module.activations.doors = doors.clone();
    let mut linking: BTreeSet<FormKey> = BTreeSet::new();
    let mut values: BTreeSet<(FormKey, u32)> = BTreeSet::new();
    for context in &contexts {
        let found = Found::of(context);
        for r in &found.refs {
            linkers(pass, context, r, &mut linking);
        }
        for call in &found.calls {
            let Some(av) = state_av(call) else {
                continue;
            };
            let on = call.on.clone().unwrap_or(RefExpr::SelfRef);
            if on == RefExpr::SelfRef && !context.actor {
                continue;
            }
            for reference in named(pass, context, &on) {
                if is_critter(pass, &reference) {
                    values.insert((reference, av));
                }
            }
        }
    }
    let held = held_linkers(pass);
    linking.extend(held.iter().cloned());
    for reference in linking {
        let Some(target) = linked_of(pass, &reference) else {
            continue;
        };
        if held.contains(&reference)
            && is_marker(pass, &target)
            && pass
                .module
                .groups
                .contains_key(&SimId::of(SimKind::Group, &target))
        {
            // A variable takes this link, and code may switch what it
            // holds: the marker's number tells whose group it is. It is no
            // object (`crate::numbering`).
            add_ref(pass, &target, RefUses::LINKED);
        }
        need_ref(pass, &target, RefUses::LINKED);
        pass.module.linked.insert(reference, target);
    }
    if activated_unknown {
        activated.extend(pass.module.linked.values().cloned());
    }
    activated.extend(activated_doors.iter().cloned());
    revert_conditions(pass, &values);
    for reference in activated {
        // A critter, or a named object that runs `OnActivate` blocks or has
        // activation parents or children.
        if is_critter(pass, &reference)
            || ((named_objects.contains(&reference) || activated_doors.contains(&reference))
                && (has_on_activate(pass, &reference) || is_linked_object(pass, &reference)))
        {
            values.insert((reference, ACTIVATION_AV));
        }
    }
    // A trigger volume a script activates: one a variable holds needs a
    // number, by which it is told there (contracts 14.142).
    // So does a thing: the engine's `use_obj` is for a person's hands, and by
    // another thing it does nothing (contracts 14.229).
    for reference in activated_by_variable(pass) {
        if !pass.module.refs.contains_key(&reference) {
            add_ref(pass, &reference, RefUses::NONE);
        }
        let volume = is_volume(pass, &reference);
        if values.insert((reference.clone(), ACTIVATION_AV)) && !volume {
            pass.module.held_things.insert(reference);
        }
    }
    // A marker or a volume where something is made, when a variable or a
    // link names it (contracts 14.162).
    for reference in places_by_variable(pass) {
        if !pass.module.refs.contains_key(&reference) {
            add_ref(pass, &reference, RefUses::NONE);
        }
    }
    // And who activates one that asks.
    let who: BTreeSet<FormKey> = pass.module.activators.values().flatten().cloned().collect();
    for reference in who {
        if !pass.module.refs.contains_key(&reference) {
            add_ref(pass, &reference, RefUses::NONE);
        }
    }
    // The player's step in front of a door with a script of its own asks it.
    for reference in crate::gates::with_a_script(pass) {
        if has_on_activate(pass, &reference) {
            values.insert((reference, ACTIVATION_AV));
        }
    }
    // What a script asks to talk, and the voice of each that borrows one
    // (`crate::voices`).
    for (base, talker) in &pass.module.talkers {
        for reference in &talker.asked {
            values.insert((reference.clone(), ACTIVATION_AV));
        }
        if !talker.voices.is_empty() {
            for reference in &pass.module.actors[base].placements {
                values.insert((reference.clone(), crate::voices::VOICE_AV));
            }
        }
    }
    for reference in restrained(pass, &contexts) {
        values.insert((reference, RESTRAINED_AV));
    }
    for reference in switched(pass, &contexts) {
        if !pass.module.refs.contains_key(&reference) {
            add_ref(pass, &reference, RefUses::SCRIPT);
        }
        values.insert((reference, UNCONSCIOUS_AV));
    }
    for (base, run) in &pass.module.runs {
        let stays = run
            .slots
            .iter()
            .any(|slot| slot.presence.iter().any(|row| row.stays));
        let placements = pass
            .module
            .actors
            .get(base)
            .map(|a| a.placements.as_slice());
        if let (Some([only]), true) = (placements, stays) {
            values.insert((only.clone(), SEEN_AV));
        }
        // With several, each reference with copies has its own.
        for own in &run.references {
            if own.slots.iter().flatten().any(|row| row.stays) {
                values.insert((own.reference.clone(), SEEN_AV));
            }
        }
    }
    // Whom a script sends to the next map (`crate::comes_in`).
    for (base, run) in &pass.module.runs {
        let sent = |rows: &[Vec<crate::ir::SlotPresence>]| rows.iter().flatten().any(|r| r.sent);
        let mut whom: Vec<FormKey> = run
            .references
            .iter()
            .filter(|own| sent(&own.slots))
            .map(|own| own.reference.clone())
            .collect();
        if let Some([only]) = pass
            .module
            .actors
            .get(base)
            .map(|a| a.placements.as_slice())
            && run.slots.iter().any(|s| s.presence.iter().any(|r| r.sent))
        {
            whom.push(only.clone());
        }
        for reference in whom {
            values.insert((reference.clone(), DUE_IN_AV));
            values.insert((reference, CAME_FROM_AV));
        }
    }
    // Those a script kills by name: a death their program has not run yet.
    for reference in crate::deaths::compile(pass) {
        values.insert((reference, crate::deaths::KILLED_AV));
    }
    let aimed = crate::shooting::compile(pass, &contexts);
    for shot in &pass.module.shots {
        values.insert((shot.shooter.clone(), SHOT_AV));
        values.insert((shot.shooter.clone(), SHOT_DUE_AV));
    }
    pass.module.talk_fights = crate::fights::compile(pass);
    for (attacker, opponents) in pass.module.talk_fights.clone() {
        for opponent in opponents.into_iter().flatten() {
            need_ref(pass, &opponent, RefUses::SCRIPT);
        }
        values.insert((attacker, crate::fights::FIGHT_AV));
    }
    values.extend(by_variable.into_iter().map(|r| (r, DOOR_AV)));
    let destroyed = crate::destruction::set_destroyed(pass, &contexts);
    let shared = || {
        destroyed
            .iter()
            .filter(|(_, shared)| **shared)
            .map(|(r, _)| r)
    };
    for reference in shared().filter(|r| is_critter(pass, r)) {
        values.insert((reference.clone(), DESTROYED_AV));
    }
    let mut children = link_values(pass, &mut values);
    // A door is told by its place, like the children.
    children.extend(
        doors
            .into_iter()
            .map(|r| (r, DOOR_AV))
            .filter(|row| !values.contains(row)),
    );
    children.extend(
        shared()
            .filter(|r| !is_critter(pass, r))
            .map(|r| (r.clone(), DESTROYED_AV)),
    );
    pass.module.destroyed = destroyed;
    // A thing's damage needs no slot: its place tells which one it is.
    let made = crate::destruction::made_blasts(pass, &contexts);
    pass.module.blown = crate::destruction::blown_by_scripts(pass, &made);
    pass.module.own_blasts = crate::destruction::own_blasts(pass);
    pass.module.breakables =
        crate::destruction::breakables(pass, &contexts, &aimed, &pass.module.blown);
    let stages = pass.module.breakables.values().flat_map(|b| &b.data.stages);
    pass.module.blasts = stages
        .filter_map(|s| s.explosion.as_ref())
        .filter_map(|form| pass.source.blasts.get_key_value(form))
        .filter(|(_, blast)| blast.damage > 0)
        .chain(
            made.keys()
                .filter_map(|form| pass.source.blasts.get_key_value(form)),
        )
        .map(|(form, blast)| (form.clone(), blast.clone()))
        .collect();
    children.extend(
        pass.module
            .breakables
            .iter()
            .filter(|(_, b)| b.shared)
            .map(|(r, _)| (r.clone(), DAMAGE_AV)),
    );
    for (reference, av) in values {
        if !is_volume(pass, &reference) {
            need_ref(pass, &reference, RefUses::SCRIPT);
        }
        state_global(pass, &reference, av);
    }
    for (reference, av) in children {
        state_global(pass, &reference, av);
    }
}

/// The state values of the activation links ([`crate::activation_parents`]):
/// each child's mailbox, its due time when a link has a delay, its mask on a
/// loop. An actor's join `values`, as its slot tells its program which
/// reference it runs; an object's are returned, as its place does. A parent
/// that is an actor, or whose child asks which object activated it, needs a
/// slot too.
fn link_values(
    pass: &mut Pass<'_>,
    values: &mut BTreeSet<(FormKey, u32)>,
) -> BTreeSet<(FormKey, u32)> {
    use crate::activation_parents::{DUE_AV, WAVE_AV};
    let activations = pass.module.activations.clone();
    let mut objects = BTreeSet::new();
    let members = activations
        .parents
        .keys()
        .flat_map(|r| {
            let delayed = activations.delayed.contains(r);
            [Some(ACTIVATION_AV), delayed.then_some(DUE_AV)]
                .into_iter()
                .flatten()
                .map(move |av| (r, av))
        })
        .chain(activations.loops.keys().map(|r| (r, WAVE_AV)));
    for (reference, av) in members {
        let row = (reference.clone(), av);
        if is_critter(pass, reference) {
            values.insert(row);
        } else if !values.contains(&row) {
            objects.insert(row);
        }
    }
    for (child, parents) in &activations.parents {
        if activations.asks.contains(child) {
            for parent in parents {
                need_ref(pass, parent, RefUses::LINKED);
            }
        }
    }
    for parent in activations.links.keys() {
        if is_critter(pass, parent) {
            need_ref(pass, parent, RefUses::LINKED);
        }
    }
    objects
}

/// Allocates the global of one state value of a placed reference.
fn state_global(pass: &mut Pass<'_>, reference: &FormKey, av: u32) {
    let label = pass
        .source
        .refs
        .get(reference)
        .and_then(|r| r.editor_id.clone())
        .unwrap_or_else(|| {
            let base = pass
                .placement(reference)
                .and_then(|o| o.base.clone())
                .and_then(|b| pass.source.bases.get(&b))
                .and_then(|b| b.editor_id.clone())
                .unwrap_or_default();
            let local = reference
                .as_str()
                .rsplit_once(':')
                .map_or(reference.as_str(), |(_, id)| id);
            format!("{base}_{local}")
        });
    let value = if av == ACTIVATION_AV {
        "ACTIVATION"
    } else if av == RESTRAINED_AV {
        "RESTRAINED"
    } else if av == UNCONSCIOUS_AV {
        "UNCONSCIOUS"
    } else if av == SEEN_AV {
        "SEEN"
    } else if av == DUE_IN_AV {
        "DUE_IN"
    } else if av == CAME_FROM_AV {
        "CAME_FROM"
    } else if av == crate::deaths::KILLED_AV {
        "KILLED"
    } else if av == DOOR_AV {
        "OPEN"
    } else if av == crate::activation_parents::DUE_AV {
        "ACTIVATION_DUE"
    } else if av == crate::activation_parents::WAVE_AV {
        "ACTIVATION_WAVE"
    } else if av == DAMAGE_AV {
        "DAMAGE"
    } else if av == DESTROYED_AV {
        "DESTROYED"
    } else if av == SHOT_AV {
        "SHOT"
    } else if av == SHOT_DUE_AV {
        "SHOT_DUE"
    } else if av == crate::fights::FIGHT_AV {
        "FIGHT"
    } else if av == crate::voices::VOICE_AV {
        "VOICE"
    } else {
        ActorValue(av).name().unwrap_or("AV")
    };
    let initial = if av != DOOR_AV {
        0
    } else if pass.source.open_doors.contains(reference) {
        crate::runtime_state::open_state::OPEN
    } else {
        crate::runtime_state::open_state::CLOSED
    };
    let id = av_global(reference, av);
    pass.module.globals.entry(id.clone()).or_insert(Global {
        id,
        purpose: GlobalPurpose::ActorState,
        name: global_name(&format!("{label}_{value}")),
        ty: VarTy::Int,
        initial,
    });
}
