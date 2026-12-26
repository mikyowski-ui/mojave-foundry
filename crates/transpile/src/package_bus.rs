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
//!   outside get one, and those with copies on other maps who give
//!   themselves a script package (contracts 14.210): a layer whose code
//!   never does gains no global.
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
//! - **Presence moves** (spec 7.6). A placed actor reference moved to a
//!   target on another map where the map stage placed a presence copy of
//!   it gets [`presence_global`] (`MF_ACTOR_<name>_AT`, 0 none) holding
//!   [`at::pack`] of the destination; once the copy there has moved onto
//!   the hex the low bits read [`at::SETTLED`]. Every instance of the actor
//!   hides itself on any other map and shows itself on the destination,
//!   until the actor's packages take it elsewhere (contracts 14.38): the
//!   global is 0 again then. A move to a map with no copy of it is not made.
//! - **State targets** ([`state_targets`]): the references `Enable`,
//!   `Disable`, `MarkForDelete` and `GetDisabled` run on, for the front
//!   end's groups of one (spec 8.1).

use std::collections::{BTreeMap, BTreeSet};

use crate::build::Pass;
use crate::diag::{Category, Diag};
use crate::ir::{
    Anchor, Call, Cond, Event, Expr, FormKey, Func, Global, GlobalPurpose, HexAt, Module,
    PlacedKind, RefEntry, RefExpr, RefUses, SimId, SimKind, Stmt, VarRef, VarTy, global_name,
    visit,
};

/// Under a [`SimKind::Ref`]: the actor's package bus.
pub const PKG_SUB: u32 = 0x300;
/// Under a [`SimKind::Ref`]: the actor's presence move.
pub const PRESENCE_SUB: u32 = 0x301;
/// Under a [`SimKind::Ref`]: the leg of its patrol (contracts 14.69).
pub const LEG_SUB: u32 = 0x302;
/// Under a [`SimKind::Ref`]: when that leg is over without the player.
pub const LEG_DUE_SUB: u32 = 0x303;
/// Under a [`SimKind::Ref`]: where a script moved a marker to (contracts
/// 14.169).
pub const PLACE_SUB: u32 = 0x304;
/// Under a [`SimKind::Ref`]: until when a talk between two people holds the
/// one spoken to (contracts 14.231).
pub const TALK_SUB: u32 = 0x305;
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

/// The global of the place a script moved a marker to ([`at::pack`]); 0:
/// where the source put it.
pub fn place_global(marker: &FormKey) -> SimId {
    SimId::new(SimKind::Ref, marker.clone(), PLACE_SUB)
}

/// The global of the game time until which a talk holds the actor spoken to;
/// 0: nobody holds him.
pub fn talk_global(reference: &FormKey) -> SimId {
    SimId::new(SimKind::Ref, reference.clone(), TALK_SUB)
}

/// The global of the leg a placed actor's patrol is on (contracts 14.69).
pub fn leg_global(reference: &FormKey) -> SimId {
    SimId::new(SimKind::Ref, reference.clone(), LEG_SUB)
}

/// The global of the game time that leg is over at; 0: not reckoned yet.
pub fn leg_due_global(reference: &FormKey) -> SimId {
    SimId::new(SimKind::Ref, reference.clone(), LEG_DUE_SUB)
}

/// Under a [`SimKind::Ref`]: the stock of a merchant on a round (contracts
/// 14.182), first how it stands ([`stock`]), then how many of each kind.
pub const STOCK_SUB: u32 = 0x400;

/// The global of a merchant's stock: 0 how it stands, `n` from 1 on how many
/// of the kind `n - 1`.
pub fn stock_global(reference: &FormKey, n: usize) -> SimId {
    SimId::new(SimKind::Ref, reference.clone(), STOCK_SUB + n as u32)
}

/// How a merchant's stock stands; 0: nobody has traded yet.
pub mod stock {
    /// Counted: whatever copy the player meets has these goods.
    pub const COUNTED: i32 = 1;
    /// Just traded with: to be counted.
    pub const TRADED: i32 = 2;
}

/// The fields of a leg global: 0 while no patrol has begun.
pub mod leg {
    /// The slot's ordinal is stored times this.
    pub const SLOT_UNIT: i32 = 256;
    /// The leg field once the patrol has ended.
    pub const DONE: i32 = 255;

    /// The value for leg `n` of the slot with this ordinal.
    pub fn code(ordinal: i32, n: usize) -> i32 {
        ordinal * SLOT_UNIT + n as i32 + 1
    }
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
    /// Moved to a place no map of the layer has: shown on none, until the
    /// next move (contracts 14.95). No map has the number it reads as.
    pub const NOWHERE: i32 = -MAP_UNIT;

    /// `map * MAP_UNIT + hex * HEX_UNIT + elevation`.
    pub fn pack(map: u32, hex: u32, elevation: u8) -> i32 {
        (map as i32) * MAP_UNIT + (hex as i32) * HEX_UNIT + i32::from(elevation.min(2))
    }
}

/// The presence copies that never learn whom they stand for, in words, each
/// with its reason (contracts 14.95). A copy waits hidden until its program
/// shows it, and the program tells several people of one base apart by the
/// slot of the place they were put on; a copy without one stays hidden for
/// good, and nothing in the game would say so.
pub fn lost_copies(module: &Module, facts: &crate::lowered::LowerFacts) -> Vec<String> {
    let programs = crate::numbering::actor_programs(module, facts);
    let people = || {
        let all = facts.placement.objects.iter();
        all.filter(|o| o.kind == PlacedKind::Critter)
    };
    let mut on_spot: BTreeMap<(&FormKey, u32, u8, u32), BTreeSet<&FormKey>> = BTreeMap::new();
    for o in people() {
        if let (Some(base), Some(who)) = (&o.base, &o.reference) {
            let spot = (base, o.map_number, o.elevation, o.hex);
            on_spot.entry(spot).or_default().insert(who);
        }
    }
    let mut lost = Vec::new();
    for o in people().filter(|o| o.presence) {
        let Some(who) = &o.reference else {
            continue;
        };
        let several = |base: &FormKey| {
            let actor = module.actors.get(base);
            actor.is_some_and(|a| a.placements.len() > 1)
        };
        let why = match &o.base {
            None => "the placement index does not say of what base it is",
            Some(base) if !programs.contains(base) => "its base has no program",
            Some(base) if several(base) && !module.refs.contains_key(who) => "it has no slot",
            Some(base)
                if several(base)
                    && on_spot[&(base, o.map_number, o.elevation, o.hex)].len() > 1 =>
            {
                "another of its base stands on the same hex"
            }
            Some(_) => continue,
        };
        lost.push(format!(
            "the hidden copy of {who} on map {} (elevation {}, hex {}) finds no slot and would \
             never be shown: {why}",
            o.map, o.elevation, o.hex
        ));
    }
    lost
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
/// of one (`linked`), run on the running object, the references whose
/// base runs the script (`running`), and what a `ref` variable can hold
/// ([`crate::ref_flow`]).
pub fn state_targets(
    module: &Module,
    linked: impl Fn(&FormKey) -> Option<FormKey>,
    running: impl Fn(&SimId) -> Vec<FormKey>,
) -> BTreeSet<FormKey> {
    let env = crate::ref_flow::Env {
        linked: &linked,
        running: &running,
        activators: &module.activators,
    };
    let flow = crate::ref_flow::RefFlow::of(module, &env);
    let mut out = BTreeSet::new();
    let take = |call: &Call, script: Option<&SimId>, out: &mut BTreeSet<FormKey>| {
        if !name_of(call).is_some_and(|n| STATE_FUNCTIONS.contains(&n)) {
            return;
        }
        let on = call.on.as_ref().unwrap_or(&RefExpr::SelfRef);
        match (on, script) {
            (on, Some(script)) => out.extend(flow.references(script, on, &env)),
            (RefExpr::Placed(r), None) => {
                out.insert(r.clone());
            }
            (RefExpr::Linked(inner), None) => {
                if let RefExpr::Placed(r) = &**inner {
                    out.extend(linked(r));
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

/// Whether a reference expression goes through a variable.
fn names_variable(r: &RefExpr) -> bool {
    match r {
        RefExpr::Var(_) => true,
        RefExpr::Linked(inner) => names_variable(inner),
        RefExpr::SelfRef | RefExpr::Placed(_) | RefExpr::Player | RefExpr::Action => false,
    }
}

/// What the `ref` variables of a module can hold ([`crate::ref_flow`]).
struct Variables {
    flow: crate::ref_flow::RefFlow,
    /// The placed references whose base runs a script.
    running: BTreeMap<SimId, Vec<FormKey>>,
}

impl Variables {
    fn of(pass: &Pass<'_>) -> Self {
        let mut running: BTreeMap<SimId, Vec<FormKey>> = BTreeMap::new();
        for reference in pass.placed.keys() {
            if let Some(script) = pass.names.ref_script(reference) {
                running
                    .entry(SimId::of(SimKind::Script, script))
                    .or_default()
                    .push(reference.clone());
            }
        }
        let flow = crate::ref_flow::RefFlow::of(
            pass.module,
            &crate::ref_flow::Env {
                linked: &|r| linked_of(pass, r),
                running: &|s| running.get(s).cloned().unwrap_or_default(),
                activators: &pass.module.activators,
            },
        );
        Self { flow, running }
    }

    fn references(&self, var: &VarRef) -> Vec<FormKey> {
        let held = self.flow.of_var(var);
        let own = held.own.iter().filter_map(|s| self.running.get(s));
        let all: BTreeSet<FormKey> = own.flatten().cloned().chain(held.refs).collect();
        all.into_iter().collect()
    }
}

/// The references a reference expression can name: the running object only
/// in an actor's code, a variable all it can hold (contracts 14.95).
fn named(pass: &Pass<'_>, variables: &Variables, context: &Context, r: &RefExpr) -> Vec<FormKey> {
    match r {
        RefExpr::SelfRef => context.selves.clone(),
        RefExpr::Placed(form) => vec![form.clone()],
        RefExpr::Linked(inner) => named(pass, variables, context, inner)
            .iter()
            .filter_map(|s| linked_of(pass, s))
            .collect(),
        RefExpr::Var(var) => variables.references(var),
        RefExpr::Player | RefExpr::Action => Vec::new(),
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

/// Whether a reference has objects on more than one map: his copies.
fn on_several_maps(pass: &Pass<'_>, reference: &FormKey) -> bool {
    let objects = pass.placed.get(reference).into_iter().flatten();
    let maps: BTreeSet<&str> = objects.map(|o| o.map.as_str()).collect();
    maps.len() > 1
}

/// The script packages code gives each actor base: `AddScriptPackage p`
/// run on a placed actor, the linked reference of one, or (in the actor's
/// own code) on itself; `p` a package of the module.
pub fn script_packages(pass: &Pass<'_>) -> BTreeMap<FormKey, BTreeSet<SimId>> {
    let mut out: BTreeMap<FormKey, BTreeSet<SimId>> = BTreeMap::new();
    let variables = Variables::of(pass);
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
            for target in named(pass, &variables, &context, &on) {
                if let Some(base) = base_of(pass, &target) {
                    out.entry(base).or_default().insert(package.clone());
                }
            }
        }
    }
    out
}

/// The packages `AddScriptPackage` gives an actor known only at run time (a
/// variable, the action reference): whoever has one in his run may be meant.
pub fn packages_given_to_anyone(module: &Module) -> BTreeSet<SimId> {
    let mut out = BTreeSet::new();
    for (_, body) in visit::module_bodies(module) {
        let mut calls = Vec::new();
        calls_of(body, &mut calls);
        for call in calls {
            if name_of(&call) == Some("AddScriptPackage")
                && matches!(call.on, Some(RefExpr::Var(_) | RefExpr::Action))
                && let Some(Expr::Form(form)) = call.args.first()
            {
                out.insert(SimId::of(SimKind::Package, form));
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
pub(crate) fn label(pass: &Pass<'_>, reference: &FormKey) -> String {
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
pub(crate) fn need_ref(pass: &mut Pass<'_>, reference: &FormKey) {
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

/// The map and elevation of the placement a move to `target` goes to: its
/// own (not a presence copy's), markers included.
pub(crate) fn target_place(pass: &Pass<'_>, target: &FormKey) -> Option<(String, u8)> {
    let list = pass.placed.get(target)?;
    list.iter()
        .find(|o| !o.presence)
        .or_else(|| list.first())
        .map(|o| (o.map.clone(), o.elevation))
}

/// Notes, for each map a script moves `reference` to, the packages that
/// take it away again once selected ([`crate::ir::SlotPresence::leaves`]).
fn note_leaving(pass: &mut Pass<'_>, reference: &FormKey, maps: &BTreeSet<String>) {
    let Some(run) = base_of(pass, reference).and_then(|b| pass.module.runs.get(&b)) else {
        return;
    };
    let own = run.references.iter().find(|r| r.reference == *reference);
    let mut notes = Vec::new();
    for map in maps {
        let packages: Vec<String> = run
            .slots
            .iter()
            .enumerate()
            .filter(|(i, slot)| {
                own.map_or(&slot.presence, |r| &r.slots[*i])
                    .iter()
                    .any(|row| row.map == *map && row.leaves)
            })
            .map(|(_, slot)| {
                pass.module
                    .packages
                    .get(&slot.package)
                    .map(|p| p.editor_id.clone())
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| slot.package.form.to_string())
            })
            .collect();
        if !packages.is_empty() {
            notes.push(format!(
                "moved to {map}, taken on by {}",
                packages.join(", ")
            ));
        }
    }
    let label = label(pass, reference);
    for note in notes {
        pass.diag(Diag::note(Category::PresenceCopy, note).about(label.clone()));
    }
}

/// The slots of a run (from 0) that are already fulfilled where their actor
/// stands, `at` on `map`, and whose goal a trigger box covers (`covers`):
/// the actor runs one of them without a step, and is then in the box
/// (contracts 14.54).
pub(crate) fn fulfilled_in_box(
    run: &crate::ir::ActorRun,
    map: &str,
    at: HexAt,
    covers: impl Fn(u32) -> bool,
) -> Vec<usize> {
    run.slots
        .iter()
        .enumerate()
        .filter(|(_, slot)| {
            slot.places.iter().any(|place| match &place.anchor {
                Anchor::Hex(goal) => {
                    place.map == map
                        && goal.elevation == at.elevation
                        && covers(goal.hex)
                        && vault_formats::HexGrid::lattice_distance(at.hex as i32, goal.hex as i32)
                            .is_ok_and(|d| d <= place.radius as i32)
                }
                _ => false,
            })
        })
        .map(|(i, _)| i)
        .collect()
}

/// The people a trigger box waits for by name whose package brings them into
/// it without a step ([`fulfilled_in_box`]): the volume's program reads which
/// package they run.
fn waited_for(pass: &Pass<'_>) -> Vec<FormKey> {
    let mut out = Vec::new();
    for object in pass.placed.values().flatten() {
        if object.trigger_outside.is_empty() {
            continue;
        }
        let Some(script) = object
            .base
            .as_ref()
            .and_then(|b| pass.source.base_scripts.get(b))
            .and_then(|s| pass.module.scripts.get(&SimId::of(SimKind::Script, s)))
        else {
            continue;
        };
        let named = crate::numbering::trigger_names(&script.blocks);
        for mover in &object.trigger_outside {
            let waits = named.contains(mover)
                || script.blocks.iter().any(|b| {
                    matches!(
                        &b.event,
                        Event::OnTrigger { by: Some(RefExpr::Placed(r)) }
                            | Event::OnTriggerEnter { by: Some(RefExpr::Placed(r)) }
                            | Event::OnTriggerLeave { by: Some(RefExpr::Placed(r)) }
                            if r == mover
                    )
                });
            let Some(run) = base_of(pass, mover)
                .filter(|b| {
                    pass.module
                        .actors
                        .get(b)
                        .is_some_and(|a| a.placements.len() == 1)
                })
                .and_then(|b| pass.module.runs.get(&b))
                .filter(|r| waits && r.slots.len() <= bits::MAX_ORDINAL)
            else {
                continue;
            };
            let covers = |hex: u32| object.trigger_covers(hex);
            let starts = pass.placed.get(mover).into_iter().flatten().filter(|o| {
                !o.presence && o.map == object.map && object.trigger_reaches(o.elevation)
            });
            for start in starts {
                let at = HexAt {
                    elevation: start.elevation,
                    hex: start.hex,
                };
                if !fulfilled_in_box(run, &object.map, at, covers).is_empty() {
                    out.push(mover.clone());
                }
            }
        }
    }
    out
}

/// The markers scripts move by name and also ask for by name: to make
/// something there, to move somebody there, or how far it is (contracts
/// 14.169). One that stands on no built map is known by its base, which other
/// markers have.
fn moving_markers(pass: &Pass<'_>, contexts: &[Context]) -> BTreeSet<FormKey> {
    let is_place = |o: &crate::ir::PlacedObject| o.marker && o.trigger.is_none();
    let placed = pass.placed.values().flatten();
    let bases: BTreeSet<FormKey> = placed
        .filter(|o| is_place(o))
        .filter_map(|o| o.base.clone())
        .collect();
    let marker = |r: Option<&RefExpr>| {
        let Some(RefExpr::Placed(form)) = r else {
            return None;
        };
        let known = match pass.placed.get(form) {
            Some(list) => list.iter().all(&is_place),
            None => {
                let base = pass.source.ref_bases.get(form);
                base.is_some_and(|b| bases.contains(b))
            }
        };
        known.then(|| form.clone())
    };
    let (mut moved, mut asked) = (BTreeSet::new(), BTreeSet::new());
    for call in contexts.iter().flat_map(|c| &c.calls) {
        let target = match call.args.first() {
            Some(Expr::Ref(target)) => marker(Some(target)),
            _ => None,
        };
        let on = marker(call.on.as_ref());
        match name_of(call) {
            Some(name) if MOVE_FUNCTIONS.contains(&name) => {
                moved.extend(on);
                asked.extend(target);
            }
            Some("GetDistance") => asked.extend(on.into_iter().chain(target)),
            _ if crate::codegen::made::makes(call) => asked.extend(on),
            _ => {}
        }
    }
    moved.retain(|r| asked.contains(r));
    moved
}

/// Allocates the package bus, presence and arrival globals.
pub fn compile(pass: &mut Pass<'_>) {
    let contexts = contexts(pass.module);
    let variables = Variables::of(pass);
    let layer_maps: BTreeSet<&str> = pass
        .placed
        .values()
        .flatten()
        .map(|o| o.map.as_str())
        .collect();
    let mut bus: BTreeSet<FormKey> = BTreeSet::new();
    // Who moves, and to which maps.
    let mut presence: BTreeMap<FormKey, BTreeSet<String>> = BTreeMap::new();
    // Every place code moves a person to, on its own map too.
    let mut moved: BTreeMap<FormKey, BTreeSet<(String, u8)>> = BTreeMap::new();
    let mut arrival = false;
    for context in &contexts {
        for call in &context.calls {
            let Some(name) = name_of(call) else {
                continue;
            };
            if PACKAGE_FUNCTIONS.contains(&name) {
                // Run on the actor itself, the locals serve, unless he gives
                // himself a package that a copy of him on another map runs.
                let on = call.on.as_ref().unwrap_or(&RefExpr::SelfRef);
                let himself = *on == RefExpr::SelfRef;
                if himself && name != "AddScriptPackage" {
                    continue;
                }
                for reference in named(pass, &variables, context, on) {
                    if himself && !on_several_maps(pass, &reference) {
                        continue;
                    }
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
                // A target only the running game knows moves nobody to
                // another map (`codegen::travel`), but a marker a variable
                // holds does (contracts 14.169).
                let mut targets = named(pass, &variables, context, target);
                if names_variable(target) {
                    targets.retain(|t| {
                        let mut placed = pass.placed.get(t).into_iter().flatten().peekable();
                        placed.peek().is_some() && placed.all(|o| o.marker)
                    });
                } else {
                    targets.truncate(1);
                }
                let on = call.on.clone().unwrap_or(RefExpr::SelfRef);
                for (map, elevation) in targets.iter().filter_map(|t| target_place(pass, t)) {
                    if on == RefExpr::Player {
                        arrival |= layer_maps.len() > 1;
                        continue;
                    }
                    for subject in named(pass, &variables, context, &on) {
                        if is_critter(pass, &subject) {
                            moved
                                .entry(subject.clone())
                                .or_default()
                                .insert((map.clone(), elevation));
                        }
                        // One reference among several of its base only when the
                        // map stage gave it a copy (`ActorRun::references`).
                        let own = base_of(pass, &subject)
                            .and_then(|b| pass.module.actors.get(&b))
                            .map(|a| a.placements.len());
                        let objects = pass.placed.get(&subject).cloned().unwrap_or_default();
                        let travels = match own {
                            Some(1) => true,
                            Some(_) => objects.iter().any(|o| o.presence),
                            None => false,
                        };
                        // Someone whose home is not built stands on no map until
                        // a move brings him, on one map too (contracts 14.95).
                        let homeless = objects.iter().all(|o| o.presence);
                        if travels
                            && is_critter(pass, &subject)
                            && objects.iter().any(|o| o.map == map)
                            && (homeless || objects.iter().any(|o| o.map != map))
                        {
                            presence.entry(subject).or_default().insert(map.clone());
                        }
                    }
                }
            }
        }
    }
    bus.extend(waited_for(pass));
    pass.module.moved = moved;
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
    for (reference, maps) in presence {
        need_ref(pass, &reference);
        note_leaving(pass, &reference, &maps);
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
    for (reference, kinds) in crate::patrol_rounds::walkers(pass) {
        need_ref(pass, &reference);
        let mut ids = vec![(presence_global(&reference), "AT".to_owned())];
        if kinds > 0 {
            ids.extend((0..=kinds).map(|n| (stock_global(&reference, n), format!("STOCK{n}"))));
        }
        for (id, suffix) in ids {
            let name = global_name(&format!("{}_{suffix}", label(pass, &reference)));
            pass.module.globals.entry(id.clone()).or_insert(Global {
                id,
                purpose: GlobalPurpose::Actor,
                name,
                ty: VarTy::Int,
                initial: 0,
            });
        }
    }
    for reference in crate::patrol_legs::walkers(pass) {
        need_ref(pass, &reference);
        for (id, suffix) in [
            (presence_global(&reference), "AT"),
            (leg_global(&reference), "LEG"),
            (leg_due_global(&reference), "LEGDUE"),
        ] {
            let name = global_name(&format!("{}_{suffix}", label(pass, &reference)));
            pass.module.globals.entry(id.clone()).or_insert(Global {
                id,
                purpose: GlobalPurpose::Actor,
                name,
                ty: VarTy::Int,
                initial: 0,
            });
        }
    }
    for marker in moving_markers(pass, &contexts) {
        let id = place_global(&marker);
        let name = global_name(&format!("{}_PLACE", label(pass, &marker)));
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
