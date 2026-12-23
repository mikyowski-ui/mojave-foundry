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
//!   terminal's menu items; an object base's script.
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
    ActorValue, Call, Cond, Event, Expr, FormKey, Func, Global, GlobalPurpose, HexAt, PlacedKind,
    RefEntry, RefExpr, RefUses, SimId, SimKind, Stmt, VarTy, actor_sub, global_name,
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
struct Context {
    /// Whether the running object is an actor (an actor value of it is
    /// meaningful).
    actor: bool,
    /// The references running it.
    selves: Vec<FormKey>,
    /// Its statements and conditions.
    bodies: Vec<Vec<Stmt>>,
    conds: Vec<Cond>,
}

/// Every call and reference expression of a body, in order.
#[derive(Default)]
struct Found {
    calls: Vec<Call>,
    refs: Vec<RefExpr>,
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

    fn of(context: &Context) -> Self {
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
fn contexts(pass: &Pass<'_>) -> Vec<Context> {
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

/// The code that runs with no object of its own: the quest scripts' and
/// stage result scripts', one context per quest, and the watched items'
/// scripts ([`crate::item_events`]).
fn unplaced_contexts(pass: &Pass<'_>) -> Vec<Context> {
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
    for script in pass.module.item_scripts.values() {
        out.push(Context {
            bodies: script_bodies(pass, script),
            ..Context::default()
        });
    }
    out
}

/// The object script of a placed non-critter reference's base.
fn object_script<'p>(pass: &'p Pass<'_>, reference: &FormKey) -> Option<&'p crate::ir::Script> {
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

/// Whether a placed object (no critter, no marker) runs `OnActivate`
/// blocks: another script's activation of it gets a mailbox its own
/// program reads.
fn has_on_activate(pass: &Pass<'_>, reference: &FormKey) -> bool {
    pass.placement(reference)
        .is_some_and(|o| o.kind != PlacedKind::Critter && !o.marker)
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
/// reference or a linked reference) or by its own script outside an
/// `OnActivate` block.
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

/// A reference's linked reference: the placement index's, else the MIR's.
fn linked_of(pass: &Pass<'_>, reference: &FormKey) -> Option<FormKey> {
    pass.placement(reference)
        .and_then(|o| o.linked_ref.clone())
        .or_else(|| {
            pass.source
                .refs
                .get(reference)
                .and_then(|r| r.linked_ref.clone())
        })
}

fn is_critter(pass: &Pass<'_>, reference: &FormKey) -> bool {
    pass.placement(reference)
        .is_some_and(|o| o.kind == PlacedKind::Critter)
}

/// Adds a reference's entry (spec 5.8) or the reason to an existing one.
fn need_ref(pass: &mut Pass<'_>, reference: &FormKey, why: RefUses) {
    if let Some(entry) = pass.module.refs.get_mut(reference) {
        entry.why.insert(why);
        return;
    }
    let Some(first) = pass.placement(reference).cloned() else {
        return;
    };
    if pass
        .placed
        .get(reference)
        .is_some_and(|list| list.iter().all(|o| o.marker))
    {
        // A marker needs no slot: its hex is a constant.
        return;
    }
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
fn named(pass: &Pass<'_>, context: &Context, r: &RefExpr) -> Vec<FormKey> {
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

/// Records linked references and allocates the state values' globals.
pub fn compile(pass: &mut Pass<'_>) {
    let contexts = contexts(pass);
    door_exits(pass, &contexts);
    furniture(pass, &contexts);
    let mut linking: BTreeSet<FormKey> = BTreeSet::new();
    let mut values: BTreeSet<(FormKey, u32)> = BTreeSet::new();
    // References other code activates: named ones, and whether a
    // reference known only at run time (a `ref` variable, the linked
    // reference of one) is activated. Objects get a mailbox only when named.
    let mut activated: BTreeSet<FormKey> = BTreeSet::new();
    let mut named_objects: BTreeSet<FormKey> = BTreeSet::new();
    let mut activated_unknown = false;
    let mut note_activate = |context: &Context, call: &Call, unknown: &mut bool| {
        if let Func::Known(id) = &call.func
            && id.name() == "Activate"
        {
            match &call.on {
                None | Some(RefExpr::SelfRef | RefExpr::Player | RefExpr::Action) => {}
                Some(RefExpr::Var(_)) => *unknown = true,
                Some(on) => {
                    let targets = named(pass, context, on);
                    if targets.is_empty() {
                        *unknown = true;
                    }
                    named_objects.extend(targets.iter().cloned());
                    activated.extend(targets);
                }
            }
        }
    };
    // Quest scripts, stage result scripts and watched items' scripts
    // activate too (only their activations are read here).
    for context in unplaced_contexts(pass) {
        for call in &Found::of(&context).calls {
            note_activate(&context, call, &mut activated_unknown);
        }
    }
    for context in &contexts {
        let found = Found::of(context);
        for r in &found.refs {
            linkers(pass, context, r, &mut linking);
        }
        for call in &found.calls {
            note_activate(context, call, &mut activated_unknown);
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
    for reference in linking {
        let Some(target) = linked_of(pass, &reference) else {
            continue;
        };
        need_ref(pass, &target, RefUses::LINKED);
        pass.module.linked.insert(reference, target);
    }
    if activated_unknown {
        activated.extend(pass.module.linked.values().cloned());
    }
    revert_conditions(pass, &values);
    for reference in activated {
        // A critter, or a named object that runs `OnActivate` blocks.
        if is_critter(pass, &reference)
            || (named_objects.contains(&reference) && has_on_activate(pass, &reference))
        {
            values.insert((reference, ACTIVATION_AV));
        }
    }
    for reference in restrained(pass, &contexts) {
        values.insert((reference, RESTRAINED_AV));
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
    }
    for (reference, av) in values {
        need_ref(pass, &reference, RefUses::SCRIPT);
        let label = pass
            .source
            .refs
            .get(&reference)
            .and_then(|r| r.editor_id.clone())
            .unwrap_or_else(|| {
                let base = pass
                    .placement(&reference)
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
        } else if av == SEEN_AV {
            "SEEN"
        } else {
            ActorValue(av).name().unwrap_or("AV")
        };
        let id = av_global(&reference, av);
        pass.module.globals.entry(id.clone()).or_insert(Global {
            id,
            purpose: GlobalPurpose::ActorState,
            name: global_name(&format!("{label}_{value}")),
            ty: VarTy::Int,
            initial: 0,
        });
    }
}
