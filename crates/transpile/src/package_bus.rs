//! What one program asks of an actor another program runs (a middle pass,
//! after [`crate::actor_state`]; contracts 11.3, "Package bus, arrivals and
//! presence moves").
//!
//! - **The package bus** (spec 5.9, 7.2, 7.4). A package call run on another
//!   actor (`X.EvaluatePackage`, `X.AddScriptPackage p`,
//!   `X.RemoveScriptPackage`, `X.ResetAI`) or a read of its current package
//!   (`X.GetIsCurrentPackage p`, `X.GetCurrentAIPackage`, in a script or a
//!   condition) needs the actor's runner state, which lives in its own
//!   program's locals. Each placed actor some code names that way, and that
//!   has a runner (package slots), gets one campaign global
//!   ([`bus_global`], `MF_ACTOR_<name>_PKG`, initially 0) packing
//!   ([`bits`]): bit 0 "re-evaluate", bit 1 "reset" (the running package's
//!   behaviour restarts: `L_PHASE`, `L_STUCK`), bits 2 to 9 the script
//!   package's slot ordinal (0 none) and bits 10 to 17 the slot the runner
//!   last selected. Any program writes it; the actor's own program reads it
//!   at map entry and at the start of each `critter_p_proc` tick (the
//!   request bits are cleared once taken) and publishes its selection. Calls
//!   on the actor itself go through the same global when it has one, else
//!   through its locals as before. Only actors that something names from
//!   outside get one: a layer whose code never does gains no global.
//! - **Script packages** ([`script_packages`]): a package `AddScriptPackage`
//!   gives an actor that is not in the actor's own list (most are not)
//!   becomes an extra slot of its run, after its own, selected only while a
//!   script holds it (`RunSlot::script_only`). The source stage loads every
//!   package a script names; the build compiles those that compiled code
//!   gives an actor ([`script_package_forms`]).
//! - **Arrivals** (spec 5.9, `MoveTo`; gap M). The player moved to a target
//!   on another built map: [`arrival_global`] (`MF_ACTOR_ARRIVAL`, -1 none)
//!   is set to [`at::pack`] of the target's map number, hex and elevation,
//!   and `load_map(map, 0)` runs; every map script's `map_enter_p_proc`
//!   calls `override_map_start` when the map number is its own, and clears
//!   it to -1 in any case. The global exists only in a layer of two or more
//!   maps whose code moves the player to a placed target; then every built
//!   map has a map script.
//! - **Presence moves** (spec 7.6). A named actor (one placement) moved to a
//!   target on another map where the map stage placed a presence copy of
//!   it gets [`presence_global`] (`MF_ACTOR_<name>_AT`, 0 none) holding
//!   [`at::pack`] of the destination; once the copy there has moved onto
//!   the hex the low bits read [`at::SETTLED`]. Every instance of the actor
//!   hides itself on any other map and shows itself on the destination.
//! - **State targets** ([`state_targets`]): the references `Enable`,
//!   `Disable`, `MarkForDelete` and `GetDisabled` run on, for the front
//!   end's groups of one (spec 8.1).

use std::collections::{BTreeMap, BTreeSet};

use crate::build::Pass;
use crate::ir::{
    Call, Cond, Expr, FormKey, Func, Global, GlobalPurpose, Module, PlacedKind, RefEntry, RefExpr,
    RefUses, SimId, SimKind, Stmt, VarTy, global_name, visit,
};

/// Under a [`SimKind::Ref`]: the actor's package bus.
pub const PKG_SUB: u32 = 0x300;
/// Under a [`SimKind::Ref`]: the actor's presence move.
pub const PRESENCE_SUB: u32 = 0x301;
/// Under [`SimKind::Global`] of [`FormKey::converter`]: the arrival.
pub const ARRIVAL_SUB: u32 = 0x100;

/// The package bus global of a placed actor.
pub fn bus_global(reference: &FormKey) -> SimId {
    SimId::new(SimKind::Ref, reference.clone(), PKG_SUB)
}

/// The presence move global of a placed actor.
pub fn presence_global(reference: &FormKey) -> SimId {
    SimId::new(SimKind::Ref, reference.clone(), PRESENCE_SUB)
}

/// The arrival global.
pub fn arrival_global() -> SimId {
    SimId::new(SimKind::Global, FormKey::converter(), ARRIVAL_SUB)
}

/// The fields of a package bus global.
pub mod bits {
    /// "Re-evaluate the packages now".
    pub const EVALUATE: i32 = 1;
    /// "Reset the runner" (`ResetAI`), with re-evaluate.
    pub const RESET: i32 = 2;
    /// Both request bits.
    pub const REQUESTS: i32 = 3;
    /// The script package's ordinal is stored times this.
    pub const SCRIPT_UNIT: i32 = 4;
    /// The script package's field.
    pub const SCRIPT_MASK: i32 = 0x3FC;
    /// The selected slot's ordinal is stored times this.
    pub const CURRENT_UNIT: i32 = 1024;
    /// The selected slot's field.
    pub const CURRENT_MASK: i32 = 0x3_FC00;
    /// The largest ordinal a field holds; an actor with more slots gets no
    /// bus.
    pub const MAX_ORDINAL: usize = 255;
}

/// The packed place of an arrival or a presence move.
pub mod at {
    /// The map number is stored times this (2^18).
    pub const MAP_UNIT: i32 = 262_144;
    /// The hex is stored times this.
    pub const HEX_UNIT: i32 = 4;
    /// The hexes of a map (0 to 39,999 fit the field).
    pub const HEX_FIELD: i32 = 65_536;
    /// The elevation field of a presence move once the instance on the
    /// destination has moved onto the hex.
    pub const SETTLED: i32 = 3;

    /// `map * MAP_UNIT + hex * HEX_UNIT + elevation`.
    pub fn pack(map: u32, hex: u32, elevation: u8) -> i32 {
        (map as i32) * MAP_UNIT + (hex as i32) * HEX_UNIT + i32::from(elevation.min(2))
    }
}

/// The package calls and reads the bus carries.
pub const PACKAGE_FUNCTIONS: &[&str] = &[
    "EvaluatePackage",
    "AddScriptPackage",
    "RemoveScriptPackage",
    "ResetAI",
    "GetIsCurrentPackage",
    "GetCurrentAIPackage",
];

/// The calls that move an object to a reference.
pub const MOVE_FUNCTIONS: &[&str] = &["MoveTo", "MoveToMarker", "MoveToMarkerWithFade"];

/// The calls that switch or read a reference's enabled state.
pub const STATE_FUNCTIONS: &[&str] = &["Enable", "Disable", "MarkForDelete", "GetDisabled"];

fn name_of(call: &Call) -> Option<&'static str> {
    match &call.func {
        Func::Known(id) => Some(id.name()),
        Func::Unsupported { .. } => None,
    }
}

/// Every call of a statement list, nested ones included.
fn calls_of(stmts: &[Stmt], out: &mut Vec<Call>) {
    for call in visit::calls_in_stmts(stmts) {
        out.push(call.clone());
    }
    visit::exprs_in_stmts(stmts, &mut |e| {
        if let Expr::Call(call) = e {
            out.push((**call).clone());
        }
    });
}

/// Every call of a condition.
fn calls_of_cond(cond: &Cond, out: &mut Vec<Call>) {
    visit::exprs_in_cond(cond, &mut |e| {
        if let Expr::Call(call) = e {
            out.push((**call).clone());
        }
    });
}

/// The references `Enable`, `Disable`, `MarkForDelete` and `GetDisabled`
/// run on anywhere in the module: a placed reference, the linked reference
/// of one (`linked`), and, run on the running object, the references whose
/// base runs the script (`running`).
pub fn state_targets(
    module: &Module,
    linked: impl Fn(&FormKey) -> Option<FormKey>,
    running: impl Fn(&SimId) -> Vec<FormKey>,
) -> BTreeSet<FormKey> {
    let mut out = BTreeSet::new();
    let take = |call: &Call, script: Option<&SimId>, out: &mut BTreeSet<FormKey>| {
        if !name_of(call).is_some_and(|n| STATE_FUNCTIONS.contains(&n)) {
            return;
        }
        match &call.on {
            Some(RefExpr::Placed(r)) => {
                out.insert(r.clone());
            }
            Some(RefExpr::Linked(inner)) => {
                if let RefExpr::Placed(r) = &**inner
                    && let Some(target) = linked(r)
                {
                    out.insert(target);
                }
            }
            None | Some(RefExpr::SelfRef) => {
                if let Some(script) = script {
                    out.extend(running(script));
                }
            }
            _ => {}
        }
    };
    for (script, body) in visit::module_bodies(module) {
        let mut calls = Vec::new();
        calls_of(body, &mut calls);
        for call in &calls {
            take(call, Some(script), &mut out);
        }
    }
    for cond in visit::module_conditions(module) {
        let mut calls = Vec::new();
        calls_of_cond(cond, &mut calls);
        for call in &calls {
            take(call, None, &mut out);
        }
    }
    out
}

/// The code of one actor (its script, the INFOs it says, its packages'
/// events and conditions), or the rest of the module's (no placements: the
/// running object is not known).
struct Context {
    /// The placements of the actor running the code: what the running object can be.
    selves: Vec<FormKey>,
    calls: Vec<Call>,
}

fn script_calls(module: &Module, script: &SimId, out: &mut Vec<Call>) {
    if let Some(s) = module.scripts.get(script) {
        for block in &s.blocks {
            calls_of(&block.body, out);
        }
    }
}

fn contexts(module: &Module) -> Vec<Context> {
    let mut out = Vec::new();
    for actor in module.actors.values() {
        if actor.placements.is_empty() {
            continue;
        }
        let mut calls = Vec::new();
        if let Some(script) = &actor.script {
            script_calls(module, script, &mut calls);
        }
        if let Some(dialogue) = module.dialogues.get(&actor.base) {
            for node in &dialogue.nodes {
                calls_of_cond(&node.condition, &mut calls);
                if let Some(info) = module.infos.get(&node.info) {
                    for block in info.begin.iter().chain(&info.end) {
                        calls_of(&block.body, &mut calls);
                    }
                }
            }
        }
        for script in crate::packages::patrol_scripts(module, &actor.base) {
            script_calls(module, &script, &mut calls);
        }
        for package in &actor.packages {
            if let Some(p) = module.packages.get(package) {
                calls_of_cond(&p.condition, &mut calls);
                for script in p.events.iter().filter_map(|(_, s)| s.as_ref()) {
                    script_calls(module, script, &mut calls);
                }
            }
        }
        out.push(Context {
            selves: actor.placements.clone(),
            calls,
        });
    }
    let mut calls = Vec::new();
    for (_, body) in visit::module_bodies(module) {
        calls_of(body, &mut calls);
    }
    for cond in visit::module_conditions(module) {
        calls_of_cond(cond, &mut calls);
    }
    out.push(Context {
        selves: Vec::new(),
        calls,
    });
    out
}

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

/// The references a reference expression names statically; the running
/// object only in an actor's code.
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

fn base_of(pass: &Pass<'_>, reference: &FormKey) -> Option<FormKey> {
    pass.placement(reference)
        .and_then(|o| o.base.clone())
        .or_else(|| pass.source.refs.get(reference).and_then(|r| r.base.clone()))
}

fn is_critter(pass: &Pass<'_>, reference: &FormKey) -> bool {
    pass.placement(reference)
        .is_some_and(|o| o.kind == PlacedKind::Critter)
}

/// The script packages code gives each actor base: `AddScriptPackage p`
/// run on a placed actor, the linked reference of one, or (in the actor's
/// own code) on itself; `p` a package of the module.
pub fn script_packages(pass: &Pass<'_>) -> BTreeMap<FormKey, BTreeSet<SimId>> {
    let mut out: BTreeMap<FormKey, BTreeSet<SimId>> = BTreeMap::new();
    for context in contexts(pass.module) {
        for call in &context.calls {
            if name_of(call) != Some("AddScriptPackage") {
                continue;
            }
            let Some(Expr::Form(form)) = call.args.first() else {
                continue;
            };
            let package = SimId::of(SimKind::Package, form);
            if !pass.module.packages.contains_key(&package) {
                continue;
            }
            let on = call.on.clone().unwrap_or(RefExpr::SelfRef);
            for target in named(pass, &context, &on) {
                if let Some(base) = base_of(pass, &target) {
                    out.entry(base).or_default().insert(package.clone());
                }
            }
        }
    }
    out
}

/// The packages `AddScriptPackage` names anywhere in the module's code.
pub fn script_package_forms(module: &Module) -> BTreeSet<FormKey> {
    let mut out = BTreeSet::new();
    for (_, body) in visit::module_bodies(module) {
        let mut calls = Vec::new();
        calls_of(body, &mut calls);
        for call in calls {
            if name_of(&call) == Some("AddScriptPackage")
                && let Some(Expr::Form(form)) = call.args.first()
            {
                out.insert(form.clone());
            }
        }
    }
    out
}

/// The editor id a reference's globals are named by.
fn label(pass: &Pass<'_>, reference: &FormKey) -> String {
    pass.source
        .refs
        .get(reference)
        .and_then(|r| r.editor_id.clone())
        .unwrap_or_else(|| {
            let base = base_of(pass, reference)
                .and_then(|b| pass.source.bases.get(&b))
                .and_then(|b| b.editor_id.clone())
                .unwrap_or_default();
            let local = reference
                .as_str()
                .rsplit_once(':')
                .map_or(reference.as_str(), |(_, id)| id);
            format!("{base}_{local}")
        })
}

/// Adds a reference's entry (spec 5.8) or the reason to an existing one.
fn need_ref(pass: &mut Pass<'_>, reference: &FormKey) {
    if let Some(entry) = pass.module.refs.get_mut(reference) {
        entry.why.insert(RefUses::SCRIPT);
        return;
    }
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
            why: RefUses::SCRIPT,
        },
    );
}

/// The map of the placement a move to `target` goes to: its own (not a
/// presence copy's), markers included.
fn target_map(pass: &Pass<'_>, target: &FormKey) -> Option<String> {
    let list = pass.placed.get(target)?;
    list.iter()
        .find(|o| !o.presence)
        .or_else(|| list.first())
        .map(|o| o.map.clone())
}

/// Allocates the package bus, presence and arrival globals.
pub fn compile(pass: &mut Pass<'_>) {
    let contexts = contexts(pass.module);
    let layer_maps: BTreeSet<&str> = pass
        .placed
        .values()
        .flatten()
        .map(|o| o.map.as_str())
        .collect();
    let mut bus: BTreeSet<FormKey> = BTreeSet::new();
    let mut presence: BTreeSet<FormKey> = BTreeSet::new();
    let mut arrival = false;
    for context in &contexts {
        for call in &context.calls {
            let Some(name) = name_of(call) else {
                continue;
            };
            if PACKAGE_FUNCTIONS.contains(&name) {
                // Run on the actor itself, the locals serve.
                let Some(on) = call.on.as_ref().filter(|r| **r != RefExpr::SelfRef) else {
                    continue;
                };
                for reference in named(pass, context, on) {
                    let runs = base_of(pass, &reference)
                        .and_then(|b| pass.module.runs.get(&b))
                        .is_some_and(|r| !r.slots.is_empty() && r.slots.len() <= bits::MAX_ORDINAL);
                    if runs && is_critter(pass, &reference) {
                        bus.insert(reference);
                    }
                }
            } else if MOVE_FUNCTIONS.contains(&name) {
                let Some(Expr::Ref(target)) = call.args.first() else {
                    continue;
                };
                let Some(map) = named(pass, context, target)
                    .first()
                    .and_then(|t| target_map(pass, t))
                else {
                    continue;
                };
                let on = call.on.clone().unwrap_or(RefExpr::SelfRef);
                if on == RefExpr::Player {
                    arrival |= layer_maps.len() > 1;
                    continue;
                }
                for subject in named(pass, context, &on) {
                    let named_actor = base_of(pass, &subject)
                        .and_then(|b| pass.module.actors.get(&b))
                        .is_some_and(|a| a.placements.len() == 1);
                    let objects = pass.placed.get(&subject).cloned().unwrap_or_default();
                    if named_actor
                        && is_critter(pass, &subject)
                        && objects.iter().any(|o| o.map == map)
                        && objects.iter().any(|o| o.map != map)
                    {
                        presence.insert(subject);
                    }
                }
            }
        }
    }
    for reference in bus {
        need_ref(pass, &reference);
        let id = bus_global(&reference);
        let name = global_name(&format!("{}_PKG", label(pass, &reference)));
        pass.module.globals.entry(id.clone()).or_insert(Global {
            id,
            purpose: GlobalPurpose::Actor,
            name,
            ty: VarTy::Int,
            initial: 0,
        });
    }
    for reference in presence {
        need_ref(pass, &reference);
        let id = presence_global(&reference);
        let name = global_name(&format!("{}_AT", label(pass, &reference)));
        pass.module.globals.entry(id.clone()).or_insert(Global {
            id,
            purpose: GlobalPurpose::Actor,
            name,
            ty: VarTy::Int,
            initial: 0,
        });
    }
    if arrival {
        let id = arrival_global();
        pass.module.globals.entry(id.clone()).or_insert(Global {
            id,
            purpose: GlobalPurpose::Actor,
            name: "ARRIVAL".to_owned(),
            ty: VarTy::Int,
            initial: -1,
        });
    }
}
