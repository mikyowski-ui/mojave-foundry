//! Doors to another map with a lock: one lock for the pair (a middle pass
//! after the terminals; contracts 14.77).
//!
//! The data lock one side of such a pair only, never both. Scripts unlock the
//! side without a lock too, and locks with a house's key stand on the inner
//! side: the lock is read as the pair's. Whoever opens it from either side,
//! by key, by pick or by a script, opens both, on whatever map the player is,
//! and it stays open until a script or a package locks it again.
//!
//! The pair's state is the lock state of the side the data lock
//! ([`crate::ir::Module::lock_side`]). The other side gets the same lock, and
//! both hold the player like any locked door here: their exit grids are away
//! ([`crate::gates`]).
//!
//! One case does not hold: a script moves the player behind such a door, and
//! no script opens it. He came by no door, so the side without a lock lets him
//! out, as in the source.

use std::collections::BTreeSet;

use crate::build::Pass;
use crate::ir::{
    Call, Expr, FormKey, Func, Global, GlobalPurpose, Lock, PlacedKind, RefExpr, RefUses, VarTy,
    global_name, visit,
};

/// `Module::lock_pairs`, the other sides' locks and the pairs' states.
pub(crate) fn compile(pass: &mut Pass<'_>) {
    let pairs: Vec<(FormKey, FormKey)> = pass
        .source
        .lock_pairs
        .iter()
        .map(|(a, b)| (a.clone(), b.clone()))
        .collect();
    let scripts = Scripts::of(pass);
    for (locked, other) in pairs {
        // Shut in the source's data, and placed as a door that is shut.
        let Some(lock) = pass.module.locks.get(&locked).cloned() else {
            continue;
        };
        if !lock.locked_bit || lock.kind != PlacedKind::Door {
            continue;
        }
        crate::package_bus::need_ref(pass, &locked);
        let id = crate::runtime_state::lock_state_global(&locked);
        let name = crate::package_bus::label(pass, &locked);
        pass.module.globals.entry(id.clone()).or_insert(Global {
            id,
            purpose: GlobalPurpose::Runtime,
            name: global_name(&format!("LOCK_{name}")),
            ty: VarTy::Int,
            initial: 1,
        });
        pass.module
            .lock_pairs
            .insert(locked.clone(), locked.clone());
        if !placed_door(pass, &other) || pass.module.locks.contains_key(&other) {
            continue;
        }
        let opened = [&locked, &other]
            .iter()
            .any(|r| scripts.unlocked.contains(*r));
        if !opened && scripts.moved_behind(pass, &other) {
            continue;
        }
        crate::package_bus::need_ref(pass, &other);
        if let Some(entry) = pass.module.refs.get_mut(&other) {
            entry.why.insert(RefUses::LOCK);
        }
        pass.module.locks.insert(
            other.clone(),
            Lock {
                reference: other.clone(),
                locked_bit: false,
                ..lock
            },
        );
        pass.module.lock_pairs.insert(other, locked);
    }
}

/// What the scripts do with doors and with the player.
#[derive(Default)]
struct Scripts {
    /// The references a script unlocks.
    unlocked: BTreeSet<FormKey>,
    /// The maps a script moves the player to.
    player_to: BTreeSet<String>,
}

impl Scripts {
    fn of(pass: &Pass<'_>) -> Self {
        let mut out = Self::default();
        for (_, body) in visit::module_bodies(pass.module) {
            for call in visit::calls_in_stmts(body) {
                out.call(pass, call);
            }
        }
        out
    }

    fn call(&mut self, pass: &Pass<'_>, call: &Call) {
        let Func::Known(id) = &call.func else {
            return;
        };
        if id.name() == "Unlock"
            && let Some(RefExpr::Placed(door)) = &call.on
        {
            self.unlocked.insert(door.clone());
        }
        if crate::package_bus::MOVE_FUNCTIONS.contains(&id.name())
            && call.on == Some(RefExpr::Player)
            && let Some(Expr::Ref(RefExpr::Placed(target))) = call.args.first()
            && let Some((map, _)) = crate::package_bus::target_place(pass, target)
        {
            self.player_to.insert(map);
        }
    }

    /// Whether a script moves the player to the map the door stands on.
    fn moved_behind(&self, pass: &Pass<'_>, door: &FormKey) -> bool {
        pass.placed
            .get(door)
            .is_some_and(|list| list.iter().any(|o| self.player_to.contains(&o.map)))
    }
}

/// Whether the build placed the door.
fn placed_door(pass: &Pass<'_>, reference: &FormKey) -> bool {
    pass.placed.get(reference).is_some_and(|list| {
        list.iter()
            .any(|o| o.kind == PlacedKind::Door && !o.marker && !o.presence)
    })
}
