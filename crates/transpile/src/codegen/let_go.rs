//! A script's package is let go when it completes (contracts 14.81).
//!
//! `AddScriptPackage` puts a package before the actor's own list. The source
//! takes it away again when the package is done, and the actor goes back to
//! his day. So the completion of a slot a script gives
//! ([`crate::ir::RunSlot::let_go`]) clears the held package, on the bus
//! global and in `L_SCRIPTPKG`, *before* its `End` event and `OnPackageDone`
//! blocks run: these may give the next one. Only the package that completes
//! is let go; another one given meanwhile stays.
//!
//! **Given again and again.** A script that runs all the time and does not
//! look whether it gave the package already would otherwise send its actor
//! off and back without end. Two locals ([`Gen::ended_local`]) keep the slot
//! that ended last and when. The same package given again within
//! [`AGAIN_TICKS`] of its end, with no other in between, is *held*: the slot
//! is selected, but its `Begin` and `End` events do not run again, and every
//! further gift renews the time. Without one for that long it is let go. A
//! package given again later is a new one and runs from its beginning.
//!
//! **Staying.** A journey with a duration ([`crate::ir::RunSlot::stays`])
//! is held in the same way from its arrival, for its hours (contracts
//! 14.220): the second local lies that far ahead.

use super::asm::Proc;
use super::generator::{Gen, locals};
use super::words::{self as hw};
use crate::ir::{RunSlot, SimId};
use crate::package_bus::bits;

/// How long after its end the same package counts as given again (game
/// ticks): twice the period of a quest script that names none.
pub(crate) const AGAIN_TICKS: i32 = 100;

/// Game ticks of an hour.
const TICKS_PER_HOUR: i32 = 36_000;

impl Gen<'_, '_> {
    /// Allocates the two locals when some package of the actor is let go:
    /// the ordinal of the slot that ended last (negative while it is held
    /// again), and since when.
    pub(crate) fn declare_ended_locals(&mut self) {
        self.ended_local = None;
        if self.run_slots().iter().any(|s| self.lets_go(s)) {
            self.ended_local = Some(self.local_count);
            self.local_count += 2;
        }
    }

    /// Whether the slot is let go at its completion.
    pub(crate) fn lets_go(&self, slot: &RunSlot) -> bool {
        slot.let_go && self.completes(slot)
    }

    fn push_local(p: &mut Proc, local: u32) {
        p.push_i(local as i32);
        p.host(hw::LOCAL_VAR);
    }

    /// Of a slot that completes only because a script gave it: jumps to
    /// `label` unless a script holds it now. Nothing for one whose
    /// completion has something to run in any case.
    pub(crate) fn unless_it_ends(&self, p: &mut Proc, package: &SimId, label: &str) {
        if self.has_completion_event(package) {
            return;
        }
        let slots = self.run_slots();
        let Some(i) = slots.iter().position(|s| s.package == *package) else {
            return;
        };
        p.branch_false(label, |p| {
            Self::push_local(p, locals::SCRIPTPKG);
            p.push_i(i as i32 + 1);
            p.binary("eq");
        });
    }

    /// At the completion of `package`: lets it go when a script holds it.
    pub(crate) fn let_go(&mut self, p: &mut Proc, package: &SimId) {
        let Some(ended) = self.ended_local else {
            return;
        };
        let slots = self.run_slots();
        let Some(i) = slots
            .iter()
            .position(|s| s.package == *package && self.lets_go(s))
        else {
            return;
        };
        let ordinal = i as i32 + 1;
        let end = p.label();
        p.branch_false(&end, |p| {
            Self::push_local(p, locals::SCRIPTPKG);
            p.push_i(ordinal);
            p.binary("eq");
        });
        if let Some(hours) = slots[i].stays {
            self.set_local(p, ended, -ordinal);
            self.set_local_with(p, ended + 1, |_, p| {
                p.host(hw::GAME_TIME);
                p.push_i(hours.saturating_mul(TICKS_PER_HOUR) - AGAIN_TICKS);
                p.binary("add");
            });
        } else {
            self.set_local(p, ended, ordinal);
            self.set_local_with(p, ended + 1, |_, p| p.host(hw::GAME_TIME));
            self.drop_held(p, |p| p.push_i(ordinal));
        }
        p.place(&end);
    }

    /// Clears the held package: the local, and the instance's bus global
    /// while it still names the slot `held` pushes.
    fn drop_held(&mut self, p: &mut Proc, held: impl Fn(&mut Proc)) {
        let end = p.label();
        for (k, g) in self.own_bus() {
            let next = p.label();
            if let Some(k) = k {
                p.branch_false(&next, |p| {
                    Self::push_local(p, locals::SLOT);
                    p.push_i(k as i32);
                    p.binary("eq");
                });
            }
            p.branch_false(&end, |p| {
                self.get_global(p, g);
                p.push_i(bits::SCRIPT_UNIT);
                p.binary("div");
                p.push_i(bits::MAX_ORDINAL as i32);
                p.binary("band");
                held(p);
                p.binary("eq");
            });
            self.set_global_with(p, g, |gw, p| {
                gw.get_global(p, g);
                p.push_i(!bits::SCRIPT_MASK);
                p.binary("band");
            });
            p.jump(&end);
            p.place(&next);
        }
        p.place(&end);
        self.set_local(p, locals::SCRIPTPKG, 0);
        self.set_local(p, locals::EVP, 1);
    }

    /// Where the running actor takes a package call: one more gift of the
    /// package he holds again.
    pub(crate) fn given_again(&mut self, p: &mut Proc) {
        let Some(ended) = self.ended_local else {
            return;
        };
        let end = p.label();
        p.branch_false(&end, |p| {
            Self::push_local(p, ended);
            p.push_i(0);
            p.binary("lt");
        });
        if self.run_slots().iter().any(|s| s.stays.is_some()) {
            // His hours there may last longer.
            p.branch_false(&end, |p| {
                Self::push_local(p, ended + 1);
                p.host(hw::GAME_TIME);
                p.binary("lt");
            });
        }
        self.set_local_with(p, ended + 1, |_, p| p.host(hw::GAME_TIME));
        p.place(&end);
    }

    /// `pk_ended`, before the runner selects: is the held package the one
    /// that has just ended? Returns whether it was made.
    pub(crate) fn ended_procedure(&mut self) -> bool {
        let Some(ended) = self.ended_local else {
            return false;
        };
        let mut p = Proc::new(ENDED);
        self.scope.temps.clear();
        let end = p.label();
        p.branch_false(&end, |p| Self::push_local(p, ended));
        let recent = |p: &mut Proc| {
            p.host(hw::GAME_TIME);
            Self::push_local(p, ended + 1);
            p.binary("sub");
            p.push_i(AGAIN_TICKS);
            p.binary("lt");
        };
        // Let go, and given again?
        let held = p.label();
        p.branch_false(&held, |p| {
            Self::push_local(p, locals::SCRIPTPKG);
            Self::push_local(p, ended);
            p.binary("eq");
        });
        let anew = p.label();
        p.branch_false(&anew, recent);
        self.set_local_with(&mut p, ended, |_, p| {
            p.push_i(0);
            Self::push_local(p, ended);
            p.binary("sub");
        });
        self.set_local_with(&mut p, ended + 1, |_, p| p.host(hw::GAME_TIME));
        p.jump(&end);
        p.place(&held);
        // Held again: until nobody gives it any more.
        let other = p.label();
        p.branch_false(&other, |p| {
            Self::push_local(p, locals::SCRIPTPKG);
            Self::push_local(p, ended);
            p.binary("add");
            p.push_i(0);
            p.binary("eq");
        });
        let over = p.label();
        p.branch_false(&over, recent);
        p.jump(&end);
        p.place(&over);
        self.drop_held(&mut p, |p| {
            p.push_i(0);
            Self::push_local(p, ended);
            p.binary("sub");
        });
        p.jump(&anew);
        p.place(&other);
        // Another package, or none any more: one let go is still remembered.
        p.branch_false(&anew, |p| {
            Self::push_local(p, locals::SCRIPTPKG);
            p.push_i(0);
            p.binary("eq");
            Self::push_local(p, ended);
            p.push_i(0);
            p.binary("gt");
            p.binary("band");
        });
        p.jump(&end);
        p.place(&anew);
        self.set_local(&mut p, ended, 0);
        p.place(&end);
        self.asm.add(p);
        true
    }

    /// In the runner, once `selected` is the slot: of one held again, the
    /// events have run (`DONE`), and the switch goes on at `label`, after
    /// the `Begin` event.
    pub(crate) fn unless_held_again(&mut self, p: &mut Proc, selected: u32, label: &str) {
        let Some(ended) = self.ended_local else {
            return;
        };
        let anew = p.label();
        p.branch_false(&anew, |p| p.fetch_local(selected));
        p.branch_false(&anew, |p| {
            p.fetch_local(selected);
            Self::push_local(p, ended);
            p.binary("add");
            p.push_i(0);
            p.binary("eq");
        });
        self.flag_bit(p, locals::DONE, true);
        p.jump(label);
        p.place(&anew);
    }
}

/// [`Gen::ended_procedure`]'s name.
pub(crate) const ENDED: &str = "pk_ended";
