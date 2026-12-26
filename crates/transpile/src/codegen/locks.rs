//! The lock of a door while the game runs: one for both sides of a door to
//! another map ([`crate::lock_pairs`], contracts 14.77).

use super::asm::Proc;
use super::generator::Gen;
use super::words as hw;
use crate::ir::FormKey;

impl Gen<'_, '_> {
    /// The global of a door's lock state: its pair's, when it has one lock
    /// for both sides (contracts 14.77).
    pub(super) fn lock_state(&self, door: &FormKey) -> Option<u32> {
        let side = self.ctx.module.lock_pairs.get(door).unwrap_or(door);
        let id = crate::runtime_state::lock_state_global(side);
        self.ctx.numbers.global(&id)
    }

    /// Locks or unlocks a door that is on the player's map. An inner side is
    /// never locked (contracts 14.141).
    pub(super) fn lock_side(&mut self, p: &mut Proc, door: &FormKey, locks: bool) {
        if locks && self.ctx.module.inner_sides.contains(door) {
            return;
        }
        let object = p.temp();
        let next = p.label();
        self.slot_object(p, door);
        p.store_local(object);
        p.branch_false(&next, |p| p.fetch_local(object));
        p.fetch_local(object);
        if locks {
            p.host(hw::OBJ_CLOSE);
            p.fetch_local(object);
            p.host(hw::OBJ_LOCK);
        } else {
            p.host(hw::OBJ_UNLOCK);
        }
        p.place(&next);
        self.gate_at_once(p, &Some(crate::ir::RefExpr::Placed(door.clone())));
    }

    /// The same for the other sides of its pair.
    pub(super) fn lock_other_side(&mut self, p: &mut Proc, door: &FormKey, locks: bool) {
        let pairs = &self.ctx.module.lock_pairs;
        let Some(side) = pairs.get(door) else {
            return;
        };
        let others: Vec<FormKey> = pairs
            .iter()
            .filter(|(r, s)| *s == side && *r != door)
            .map(|(r, _)| r.clone())
            .collect();
        for other in others {
            self.lock_side(p, &other, locks);
        }
    }

    /// Who opened the running door by his key or his pick: no script
    /// locks it again at the next entry, and its other side is open.
    pub(super) fn opened_by_hand(&mut self, p: &mut Proc) {
        for reference in self.own_references() {
            let (Some(g), Some(at)) = (self.lock_state(&reference), self.spot_of(&reference))
            else {
                continue;
            };
            let next = p.label();
            Self::unless_self_at(p, &at, &next);
            self.set_global(p, g, 0);
            self.hours_forgotten(p, &reference);
            self.lock_other_side(p, &reference, false);
            p.place(&next);
        }
        if self.has_gate() {
            p.call_stmt(super::gates::GATE_PROC);
        }
    }
}
