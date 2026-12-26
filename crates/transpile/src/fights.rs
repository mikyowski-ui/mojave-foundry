//! Fights a line starts in a talk (contracts 14.130).
//!
//! The engine takes no attack while a talk window is open, and the source's
//! result scripts call `StartCombat` just there. So the call of a line said
//! in a window only leaves whom to attack in the attacker's own global
//! ([`FIGHT_AV`]); the attacker's next tick, which the engine runs with no
//! window open, attacks (`codegen::fights`). A line said without a window
//! attacks at once.

//!
//! **A bystander who ends a fight** (contracts 14.134). A fighter's
//! `OnStartCombat` block may ask somebody else to look at his packages
//! (`X.evp`), and X's dialogue package has a line whose script calls
//! `StopCombat`: he shouts at them, and they stop. The engine runs nobody's
//! tick in a fight, but asks who stands by, once a round, whether he joins;
//! there he says it ([`stops_a_fight`]).

use std::collections::{BTreeMap, BTreeSet};

use crate::actor_state::{Found, is_critter, named, talk_contexts};
use crate::build::Pass;
use crate::conversation::calls_named;
use crate::ir::{Call, Conversation, Event, Expr, FormKey, Func, Module, RefExpr, RunTarget};

/// The pseudo actor value of whom an actor attacks once no window is open:
/// 0 nobody, else [`number`].
pub const FIGHT_AV: u32 = 0xF4;

/// The number of the player as an opponent.
pub const PLAYER: i32 = 1;

/// Whom a `StartCombat` call names; none is the player, as everywhere.
pub(crate) fn opponent(call: &Call) -> RefExpr {
    match call.args.first() {
        Some(Expr::Ref(r)) => r.clone(),
        _ => RefExpr::Player,
    }
}

/// The number an opponent has in the global: the player's (`None`), or a
/// place among all the opponents that lines name.
pub fn number(module: &Module, opponent: Option<&FormKey>) -> Option<i32> {
    let Some(wanted) = opponent else {
        return Some(PLAYER);
    };
    let all: BTreeSet<&FormKey> = module.talk_fights.values().flatten().flatten().collect();
    let at = all.iter().position(|r| *r == wanted)?;
    Some(at as i32 + PLAYER + 1)
}

/// Whether `conversation`, which a dialogue package of an actor with the
/// placed `references` runs, ends a fight: it is with another actor, one of
/// its first lines calls `StopCombat`, and an `OnStartCombat` block asks one
/// of the references to look at its packages.
pub(crate) fn stops_a_fight(
    module: &Module,
    references: &[FormKey],
    conversation: &Conversation,
) -> bool {
    let stops = |info: &crate::ir::SimId| {
        module.infos.get(info).is_some_and(|i| {
            let mut scripts = i.begin.iter().chain(&i.end);
            scripts.any(|b| !calls_named(&b.body, "StopCombat").is_empty())
        })
    };
    let asked =
        |call: &&Call| matches!(&call.on, Some(RefExpr::Placed(r)) if references.contains(r));
    !conversation.by_script
        && matches!(conversation.target, RunTarget::Ref(_))
        && conversation
            .beats
            .first()
            .is_some_and(|b| b.lines.iter().any(|l| stops(&l.info)))
        && module
            .scripts
            .values()
            .flat_map(|s| &s.blocks)
            .filter(|b| b.event == Event::OnStartCombat)
            .any(|b| calls_named(&b.body, "EvaluatePackage").iter().any(asked))
}

/// Whom each actor may be told to attack by a line said in a window
/// (`None`: the player). An attacker or an opponent only known at run time
/// is left out, and counted where the line is lowered.
pub(crate) fn compile(pass: &Pass<'_>) -> BTreeMap<FormKey, BTreeSet<Option<FormKey>>> {
    let mut out: BTreeMap<FormKey, BTreeSet<Option<FormKey>>> = BTreeMap::new();
    for context in talk_contexts(pass) {
        for call in &Found::of(&context).calls {
            if !matches!(&call.func, Func::Known(id) if id.name() == "StartCombat") {
                continue;
            }
            let whom: Vec<Option<FormKey>> = match opponent(call) {
                RefExpr::Player => vec![None],
                RefExpr::Placed(r) if crate::packages::is_player(pass, &r) => vec![None],
                RefExpr::Placed(r) => vec![Some(r)],
                _ => continue,
            };
            for attacker in named(
                pass,
                &context,
                call.on.as_ref().unwrap_or(&RefExpr::SelfRef),
            ) {
                if is_critter(pass, &attacker) {
                    out.entry(attacker).or_default().extend(whom.clone());
                }
            }
        }
    }
    out
}
