//! Death by script (`Kill`, `KillActor`, a lethal loss of Health; a middle
//! pass, before [`crate::actor_state`]).
//!
//! The engine's `kill_critter` makes a body and asks nobody's program for
//! `destroy_p_proc` (SPEC-004: that one is for combat damage and destroyed
//! objects). What a death does (the `_DEAD` flag, the kill count, the
//! `OnDeath` blocks) is therefore the converter's own code
//! (`codegen::deaths`). This pass finds who needs it:
//!
//! - [`Deaths::victims`]: the actor bases some script can kill. Their
//!   program has the death procedures.
//! - The placed references a script kills by name get a `_DEAD` flag and a
//!   mailbox global ([`KILLED_AV`]), which holds a death their own program
//!   has not run yet: they may be on another map.
//! - [`Deaths::killers`]: the references an `OnDeath` block asks for, by
//!   its filter or by `IsKiller`. The mailbox names the killer by number.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::build::Pass;
use crate::ir::{
    Call, Event, Expr, FormKey, Func, Module, PlacedKind, RefExpr, SimId, SimKind, Stmt, VarRef,
    visit,
};

/// The pseudo actor value of the death mailbox: 0, or the killer's number
/// (see [`Deaths::killer_code`]) with [`BODY`] and [`DONE_FREE`].
pub const KILLED_AV: u32 = 0xF7;

/// The mailbox bit of one whose body already lies on some map: only that
/// instance runs the death. Without it he dies where the player meets him.
pub const BODY: i32 = 0x1_0000;
/// The mailbox bit of a death whose blocks that need nothing of the
/// person's own ([`is_free`]) ran at the killer's side.
pub const DONE_FREE: i32 = 0x2_0000;
/// The number of a killer no block asks for, or of none.
pub const NOBODY: i32 = 1;
/// The player's number.
pub const PLAYER: i32 = 2;

/// Who can die by script, and by whom.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deaths {
    /// The actor bases some script can kill.
    pub victims: BTreeSet<FormKey>,
    /// The placed references an `OnDeath` block asks for.
    pub killers: BTreeSet<FormKey>,
    /// Of the victims, those a script takes into the party.
    pub teammates: BTreeSet<FormKey>,
    /// All a script takes into the party, in a game that knocks companions
    /// out ([`crate::companions`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub hired: BTreeSet<FormKey>,
}

impl Deaths {
    /// Whether no script kills anyone.
    pub fn is_empty(&self) -> bool {
        self.victims.is_empty() && self.killers.is_empty()
    }

    /// The number of a killer named at build time.
    pub fn killer_code(&self, killer: Option<&RefExpr>) -> i32 {
        match killer {
            Some(RefExpr::Player) => PLAYER,
            Some(RefExpr::Placed(form)) => self
                .killers
                .iter()
                .position(|k| k == form)
                .map_or(NOBODY, |i| PLAYER + 1 + i as i32),
            _ => NOBODY,
        }
    }
}

/// A call that can end a person: `Kill`, or a loss of Health (a set to 1
/// or more leaves him alive).
fn can_kill(call: &Call) -> bool {
    let Func::Known(id) = &call.func else {
        return false;
    };
    let amount = match call.args.get(1) {
        Some(Expr::Int(n)) => Some(*n as f32),
        Some(Expr::Float(n)) => Some(*n),
        _ => None,
    };
    let health = call.args.first() == Some(&Expr::Int(16));
    match id.name() {
        "Kill" => true,
        "DamageActorValue" => health,
        "ModActorValue" => health && amount.is_none_or(|n| n < 0.0),
        "SetActorValue" => health && amount.is_none_or(|n| n < 1.0),
        _ => false,
    }
}

fn joins(call: &Call) -> bool {
    matches!(&call.func, Func::Known(id) if id.name() == "SetPlayerTeammate")
}

/// A call that takes somebody into the party: any but one with a plain 0.
fn hires(call: &Call) -> bool {
    joins(call) && !matches!(call.args.first(), Some(Expr::Int(0)))
}

fn is_critter(pass: &Pass<'_>, reference: &FormKey) -> bool {
    pass.placement(reference)
        .is_some_and(|o| o.kind == PlacedKind::Critter)
}

/// The scripts of an actor's program: its own, its packages' events', its
/// patrol points' and those of the lines it says.
fn actor_scripts(module: &Module, base: &FormKey) -> BTreeSet<SimId> {
    let Some(actor) = module.actors.get(base) else {
        return BTreeSet::new();
    };
    let packages = actor
        .packages
        .iter()
        .filter_map(|p| module.packages.get(p))
        .flat_map(|p| p.events.iter().filter_map(|(_, s)| s.clone()));
    actor
        .script
        .iter()
        .cloned()
        .chain(packages)
        .chain(crate::packages::patrol_scripts(module, base))
        .collect()
}

/// Whether code of an actor's program calls `what` on the running actor.
fn on_itself(module: &Module, base: &FormKey, what: fn(&Call) -> bool) -> bool {
    let kills = |body: &[Stmt]| {
        visit::calls_in_stmts(body)
            .iter()
            .any(|c| what(c) && matches!(c.on, None | Some(RefExpr::SelfRef)))
    };
    let own = actor_scripts(module, base)
        .iter()
        .filter_map(|s| module.scripts.get(s))
        .flat_map(|s| &s.blocks)
        .any(|b| kills(&b.body));
    own || module.dialogues.get(base).is_some_and(|d| {
        d.nodes
            .iter()
            .filter_map(|n| module.infos.get(&n.info))
            .flat_map(|i| i.begin.iter().chain(&i.end))
            .any(|b| kills(&b.body))
    })
}

/// Finds the victims and killers, and allocates the flags of those killed
/// by name. Returns the references that get a mailbox.
pub fn compile(pass: &mut Pass<'_>) -> BTreeSet<FormKey> {
    let mut by_script: BTreeMap<SimId, Vec<FormKey>> = BTreeMap::new();
    for reference in pass.placed.keys() {
        if let Some(script) = pass.names.ref_script(reference) {
            by_script
                .entry(SimId::of(SimKind::Script, script))
                .or_default()
                .push(reference.clone());
        }
    }
    let linked = |r: &FormKey| crate::actor_state::linked_of(pass, r);
    let running = |s: &SimId| by_script.get(s).cloned().unwrap_or_default();
    let env = crate::ref_flow::Env {
        linked: &linked,
        running: &running,
        activators: &pass.module.activators,
    };
    let module = &*pass.module;
    let flow = crate::ref_flow::RefFlow::of(module, &env);
    let mut named = BTreeSet::new();
    let mut all = BTreeSet::new();
    let mut friends = BTreeSet::new();
    let mut hired = BTreeSet::new();
    let mut note = |call: &Call, script: Option<&SimId>| {
        if joins(call)
            && let Some(on) = &call.on
        {
            let them: Vec<FormKey> = match (on, script) {
                (RefExpr::Placed(r), _) => vec![r.clone()],
                (_, Some(script)) => flow.references(script, on, &env).into_iter().collect(),
                _ => Vec::new(),
            };
            if hires(call) {
                hired.extend(them.iter().cloned());
            }
            friends.extend(them);
        }
        if !can_kill(call) {
            return;
        }
        let kill = matches!(&call.func, Func::Known(id) if id.name() == "Kill");
        match &call.on {
            Some(RefExpr::Placed(r)) => {
                all.insert(r.clone());
                if kill {
                    named.insert(r.clone());
                }
            }
            Some(on) => {
                if let Some(script) = script {
                    all.extend(flow.references(script, on, &env));
                }
            }
            None => {}
        }
    };
    for (script, body) in visit::module_bodies(module) {
        for call in visit::calls_in_stmts(body) {
            note(call, Some(script));
        }
    }
    for info in module.infos.values() {
        for block in info.begin.iter().chain(&info.end) {
            for call in visit::calls_in_stmts(&block.body) {
                note(call, None);
            }
        }
    }
    let mut deaths = Deaths::default();
    let bases = |references: &BTreeSet<FormKey>, what: fn(&Call) -> bool| -> BTreeSet<FormKey> {
        references
            .iter()
            .filter_map(|r| pass.placement(r))
            .filter(|o| o.kind == PlacedKind::Critter)
            .filter_map(|o| o.base.clone())
            .chain(
                module
                    .actors
                    .keys()
                    .filter(|base| on_itself(module, base, what))
                    .cloned(),
            )
            .collect()
    };
    deaths.victims = bases(&all, can_kill)
        .difference(&module.bodies.bases)
        .cloned()
        .collect();
    deaths.teammates = bases(&friends, joins)
        .intersection(&deaths.victims)
        .cloned()
        .collect();
    if crate::companions::are_knocked_out(pass.source) {
        deaths.hired = bases(&hired, hires);
    }
    for script in module.scripts.values() {
        for block in &script.blocks {
            let Event::OnDeath { killer } = &block.event else {
                continue;
            };
            if let Some(RefExpr::Placed(form)) = killer {
                deaths.killers.insert(form.clone());
            }
            visit::exprs_in_stmts(&block.body, &mut |e| {
                if let Expr::Call(call) = e
                    && matches!(&call.func, Func::Known(id) if id.name() == "IsKiller")
                    && let Some(Expr::Ref(RefExpr::Placed(form))) = call.args.first()
                {
                    deaths.killers.insert(form.clone());
                }
            });
        }
    }
    named.retain(|r| is_critter(pass, r));
    for reference in &named {
        crate::state::dead_global(pass, reference);
    }
    pass.module.deaths = deaths;
    named
}

/// Functions that need no running object, statements and values.
const FREE: &[&str] = &[
    "SetStage",
    "StartQuest",
    "StopQuest",
    "CompleteQuest",
    "SetObjectiveDisplayed",
    "SetObjectiveCompleted",
    "ShowMap",
    "AddTopic",
    "AddReputation",
    "RemoveReputation",
    "RewardXP",
    "RewardKarma",
    "GetStage",
    "GetStageDone",
    "GetQuestRunning",
    "GetQuestCompleted",
    "GetObjectiveCompleted",
    "GetObjectiveDisplayed",
    "GetDeadCount",
    "GetCurrentTime",
    "GetRandomPercent",
    "GetHasNote",
    "GetReputation",
    "GetReputationPct",
    "GetReputationThreshold",
    "IsKiller",
];

/// Whether a function needs no running object.
pub(crate) fn is_free_function(id: crate::ir::FuncId) -> bool {
    FREE.contains(&id.name())
}

/// Whether a block needs nothing of the running person's own: no variable
/// of his script, no function on himself, no action reference. Such a block
/// runs in any program.
pub fn is_free(body: &[Stmt]) -> bool {
    let known = |r: &RefExpr| matches!(r, RefExpr::Player | RefExpr::Placed(_));
    let mut free = visit::calls_in_stmts(body)
        .iter()
        .all(|call| match (&call.func, &call.on) {
            (Func::Known(id), None) => FREE.contains(&id.name()),
            (Func::Known(id), Some(r)) => known(r) && !matches!(id.name(), "Say" | "SayTo"),
            (Func::Unsupported { .. }, _) => false,
        });
    visit::vars_in_stmts(body, &mut |var| {
        free &= !matches!(var, VarRef::Local { .. } | VarRef::Temp(_));
    });
    visit::exprs_in_stmts(body, &mut |e| {
        free &= !matches!(e, Expr::Ref(r) if !known(r));
    });
    free
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::FuncId;

    #[test]
    fn a_loss_of_health_can_end_a_person_and_a_gain_cannot() {
        let call = |name: &str, av: i32, amount: Expr| Call {
            func: Func::Known(FuncId::named(name).expect("a table function")),
            on: None,
            args: vec![Expr::Int(av), amount],
        };
        let asked = Expr::Var(VarRef::Temp(0));
        for (name, av, amount, ends) in [
            ("Kill", 0, Expr::Int(0), true),
            ("DamageActorValue", 16, Expr::Int(5), true),
            ("DamageActorValue", 12, Expr::Int(5), false),
            ("ModActorValue", 16, Expr::Int(-50), true),
            ("ModActorValue", 16, asked.clone(), true),
            ("ModActorValue", 16, Expr::Int(50), false),
            ("SetActorValue", 16, Expr::Float(0.0), true),
            ("SetActorValue", 16, Expr::Int(1), false),
            ("SetActorValue", 16, asked, true),
            ("RestoreActorValue", 16, Expr::Int(50), false),
        ] {
            assert_eq!(can_kill(&call(name, av, amount)), ends, "{name} {av}");
        }
    }
}
