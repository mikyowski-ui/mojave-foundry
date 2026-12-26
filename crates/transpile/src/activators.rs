//! Who activates what ([`Module::activators`], contracts 14.142).
//!
//! `X.Activate someone` names who does it, and X's `OnActivate` blocks may
//! ask (`GetActionRef`, `IsActionRef`): a gate that opens for its guard
//! alone, a search the greeter starts. The activation waits in X's mailbox
//! until X's own program reads it ([`crate::actor_state::ACTIVATION_AV`]).
//! For an X whose script asks, the mailbox holds who it was, by the number
//! a `ref` variable holds for the same reference
//! (`mailbox::BY_NAMED` + the slot); for any other X only
//! whether it was the player.

use std::collections::{BTreeMap, BTreeSet};

use crate::activation_parents::asks_who;
use crate::ir::{Expr, FormKey, Func, Module, RefExpr, SimId, visit};
use crate::ref_flow::{Env, RefFlow};

/// The references some script activates in the name of somebody else than
/// the player, whose own script (`script_of`) asks who it was, each with
/// everybody it can be.
pub fn who_activates(
    module: &Module,
    linked: &dyn Fn(&FormKey) -> Option<FormKey>,
    running: &dyn Fn(&SimId) -> Vec<FormKey>,
    script_of: impl Fn(&FormKey) -> Option<SimId>,
) -> BTreeMap<FormKey, BTreeSet<FormKey>> {
    let none = BTreeMap::new();
    let env = Env {
        linked,
        running,
        activators: &none,
    };
    let flow = RefFlow::of(module, &env);
    let asks = |r: &FormKey| {
        script_of(r)
            .and_then(|s| module.scripts.get(&s))
            .is_some_and(asks_who)
    };
    let mut out: BTreeMap<FormKey, BTreeSet<FormKey>> = BTreeMap::new();
    for (script, body) in visit::module_bodies(module) {
        for call in visit::calls_in_stmts(body) {
            if !matches!(&call.func, Func::Known(id) if id.name() == "Activate") {
                continue;
            }
            let (Some(on), Some(Expr::Ref(actor))) = (&call.on, call.args.first()) else {
                continue;
            };
            if matches!(on, RefExpr::SelfRef | RefExpr::Player | RefExpr::Action) {
                continue;
            }
            let who = flow.references(script, actor, &env);
            if who.is_empty() {
                continue;
            }
            for target in flow.references(script, on, &env) {
                if asks(&target) {
                    out.entry(target).or_default().extend(who.iter().cloned());
                }
            }
        }
    }
    out
}
