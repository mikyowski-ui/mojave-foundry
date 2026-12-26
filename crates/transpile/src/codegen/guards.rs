//! Whom somebody guards he also defends (contracts 14.116).
//!
//! The engine lets a critter join a fight when it was hurt itself, or when
//! somebody of its team attacks or is attacked. A guard with a team of its
//! own (its faction's) would look on. So while a slot with
//! [`RunSlot::guards`] runs, the guard has the team of the one it guards
//! (the player's is 0), and its own again when the slot ends. The own team
//! is kept in a saved local, plus one; 0: nothing is lent.
//!
//! A package that guards the player may belong to his enemy (contracts
//! 14.173): the Legion's men at the dam wait for him by such a one. As long
//! as one of the guard's factions is his enemy, by the records or by a
//! script's word, it keeps its own team, also when that comes later.

use super::asm::Proc;
use super::generator::Gen;
use super::words::{self as hw};
use crate::ir::RunSlot;

/// The team in `has_trait` and `critter_add_trait` (kind 1).
const TEAM: i32 = 6;

impl Gen<'_, '_> {
    /// Allocates the local when some slot of the actor guards a person.
    pub(crate) fn declare_side_local(&mut self) {
        self.side_local = None;
        if self.run_slots().iter().any(|s| s.guards.is_some()) {
            self.side_local = Some(self.local_count);
            self.local_count += 1;
        }
    }

    /// Takes the team of the object in local `t`; whoever is the player's
    /// enemy (`of_player`: it guards him) has its own instead.
    pub(super) fn side_with(&mut self, p: &mut Proc, t: u32, of_player: bool) {
        let Some(own) = self.side_local else {
            return;
        };
        let end = p.label();
        if of_player && self.guard_may_turn() {
            let (enemy, join) = (p.label(), p.label());
            self.if_enemy(p, &enemy);
            p.jump(&join);
            p.place(&enemy);
            self.own_team_again(p);
            p.jump(&end);
            p.place(&join);
        }
        let team_of = |p: &mut Proc, object: &dyn Fn(&mut Proc)| {
            p.push_i(hw::OBJECT_TRAIT);
            object(p);
            p.push_i(TEAM);
            p.host(hw::HAS_TRAIT);
        };
        let kept = p.label();
        p.branch_false(&kept, |p| {
            p.push_i(own as i32);
            p.host(hw::LOCAL_VAR);
            p.unary("not");
        });
        self.set_local_with(p, own, |_, p| {
            team_of(p, &|p| p.host(hw::SELF_OBJ));
            p.push_i(1);
            p.binary("add");
        });
        p.place(&kept);
        p.host(hw::SELF_OBJ);
        p.push_i(hw::OBJECT_TRAIT);
        p.push_i(TEAM);
        team_of(p, &|p| p.fetch_local(t));
        p.host_stmt(hw::CRITTER_ADD_TRAIT);
        p.place(&end);
    }

    /// At the end of a slot that guards: the own team again.
    pub(super) fn leave_guarded(&mut self, p: &mut Proc, slot: &RunSlot) {
        if slot.guards.is_some() {
            self.own_team_again(p);
        }
    }

    /// In a fight, at its own turn: who guards the player and has become his
    /// enemy since is no longer on his side.
    pub(crate) fn turned_enemy(&mut self, p: &mut Proc) {
        if !self.guard_may_turn() {
            return;
        }
        let (enemy, end) = (p.label(), p.label());
        self.if_enemy(p, &enemy);
        p.jump(&end);
        p.place(&enemy);
        self.own_team_again(p);
        p.place(&end);
    }

    /// Whether the running actor guards the player and may be his enemy.
    pub(crate) fn guard_may_turn(&self) -> bool {
        self.side_local.is_some()
            && self
                .actor
                .as_ref()
                .is_some_and(|b| self.ctx.module.guards.contains_key(b))
    }

    /// The own team, when another is lent.
    fn own_team_again(&mut self, p: &mut Proc) {
        let Some(own) = self.side_local else {
            return;
        };
        let skip = p.label();
        p.branch_false(&skip, |p| {
            p.push_i(own as i32);
            p.host(hw::LOCAL_VAR);
        });
        p.host(hw::SELF_OBJ);
        p.push_i(hw::OBJECT_TRAIT);
        p.push_i(TEAM);
        p.push_i(own as i32);
        p.host(hw::LOCAL_VAR);
        p.push_i(1);
        p.binary("sub");
        p.host_stmt(hw::CRITTER_ADD_TRAIT);
        self.set_local(p, own, 0);
        p.place(&skip);
    }
}
