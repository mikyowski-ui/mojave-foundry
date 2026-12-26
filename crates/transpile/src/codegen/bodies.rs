//! The program of a body ([`crate::bodies`], contracts 14.88).
//!
//! The engine asks a body's script (`pickup_p_proc`) before it opens the
//! loot window, and opens none when the script overrides. That is the
//! source's `OnActivate` of a corpse: the blocks run, and the default action,
//! searching it, follows only when they say `Activate`.

use super::asm::Proc;
use super::generator::Gen;
use super::words as hw;
use crate::ir::{Call, Expr, RefExpr, Stmt};

/// What a body cannot do itself.
const LIVING_ACTS: &[&str] = &[
    "Say",
    "SayTo",
    "StartConversation",
    "StartCombat",
    "EvaluatePackage",
];

/// Changes of an actor value: one of a body's health would have the engine
/// take it for a living person.
const VALUE_CHANGES: &[&str] = &[
    "SetActorValue",
    "ForceActorValue",
    "ModActorValue",
    "RestoreActorValue",
    "DamageActorValue",
];

/// The source's number of the actor value Health.
const HEALTH: i32 = 16;

impl Gen<'_, '_> {
    /// Whether the program's actor is placed only as a body.
    pub(crate) fn is_body(&self) -> bool {
        self.actor
            .as_ref()
            .is_some_and(|b| self.ctx.module.bodies.bases.contains(b))
    }

    /// Whether some placed reference of the program's actor is a body.
    pub(crate) fn some_body(&self) -> bool {
        let module = self.ctx.module;
        self.actor
            .as_ref()
            .and_then(|b| module.actors.get(b))
            .is_some_and(|a| {
                a.placements
                    .iter()
                    .any(|r| module.bodies.people.contains(r))
            })
    }

    /// Whether a statement asks a body for what only the living do: it does
    /// nothing then.
    pub(crate) fn lost_on_a_body(&self, call: &Call, name: &str) -> bool {
        let of_a_body = match &call.on {
            None | Some(RefExpr::SelfRef) => self.is_body(),
            Some(RefExpr::Placed(r)) => self.ctx.module.bodies.people.contains(r),
            Some(_) => false,
        };
        of_a_body
            && (LIVING_ACTS.contains(&name)
                || VALUE_CHANGES.contains(&name)
                    && matches!(call.args.first(), Some(Expr::Int(HEALTH))))
    }

    /// `pickup_p_proc`: the player searches the body, after its `OnActivate`
    /// blocks and only when they let him.
    pub(crate) fn search_body(&mut self, activate: &[Vec<Stmt>]) {
        let mut p = Proc::new("pickup_p_proc");
        self.scope.temps.clear();
        let flag = p.temp();
        self.scope.activation = Some(flag);
        self.scope.action_player = true;
        self.scope.searching = true;
        self.run_blocks(&mut p, activate);
        self.scope.searching = false;
        self.scope.action_player = false;
        self.scope.activation = None;
        let open = p.label();
        p.branch_false(&open, |p| {
            p.fetch_local(flag);
            p.unary("not");
        });
        p.host(hw::SCRIPT_OVERRIDES);
        p.place(&open);
        self.asm.add(p);
    }

    /// Before a menu a body's `OnActivate` opens: the engine does not wait
    /// for the player's answer, it looks for the override as soon as the
    /// program halts. So it is given here, unless `Activate` came first.
    pub(crate) fn hold_the_search(&mut self, p: &mut Proc) {
        let Some(flag) = self.scope.activation.filter(|_| self.scope.searching) else {
            return;
        };
        let open = p.label();
        p.branch_false(&open, |p| {
            p.fetch_local(flag);
            p.unary("not");
        });
        p.host(hw::SCRIPT_OVERRIDES);
        p.place(&open);
    }
}
