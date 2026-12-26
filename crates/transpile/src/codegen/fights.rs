//! `StartCombat` of a line said in a talk window ([`crate::fights`]).
//!
//! - **The line** leaves the opponent's number in the attacker's global. The
//!   last one said counts for one attacker; `StopCombat` takes it back.
//! - **The attacker's tick** ([`Gen::fight_tick`]) attacks. The engine runs
//!   no critter's tick while a window is open.
//! - **It waits** while attacker or opponent is on another map or floor than
//!   the player, or the attacker is out cold.
//! - **It lapses** when either is dead or switched off.
//!
//! And the line with which a bystander ends a fight ([`Gen::speak_proc`]).

use super::asm::Proc;
use super::conversation::UNIT;
use super::generator::{Gen, locals};
use super::packages::PICK;
use super::words as hw;
use crate::fights::{FIGHT_AV, number, opponent, stops_a_fight};
use crate::ir::{Call, Conversation, FormKey, RefExpr, RunTarget};
use crate::lowered::Outcome;

/// The attacker's procedure, called by its `critter_p_proc`.
pub(crate) const TICK: &str = "fight_talk";
/// The bystander's procedure, called by his `combat_p_proc`.
pub(crate) const SPEAK: &str = "fight_speak";

impl Gen<'_, '_> {
    /// Whom lines tell the running actor's references to attack.
    fn own_opponents(&self) -> std::collections::BTreeSet<Option<FormKey>> {
        let fights = &self.ctx.module.talk_fights;
        if self.actor.is_none() || fights.is_empty() {
            return Default::default();
        }
        self.own_references()
            .iter()
            .filter_map(|r| fights.get(r))
            .flatten()
            .cloned()
            .collect()
    }

    /// Whether a line tells the running actor to attack somebody.
    pub(crate) fn fights_on_call(&self) -> bool {
        !self.own_opponents().is_empty()
    }

    /// `StartCombat` in a talk window: the opponent's number into the
    /// attacker's global.
    pub(crate) fn fight_after_talk(&mut self, p: &mut Proc, call: &Call) {
        let module = self.ctx.module;
        let whom = match opponent(call) {
            RefExpr::Player => number(module, None),
            // The player's reference by name is in nobody's list.
            RefExpr::Placed(r) => number(module, Some(&r)),
            _ => None,
        };
        if let Some(whom) = whom
            && self.state_known(&call.on, FIGHT_AV)
        {
            self.with_state(
                p,
                &call.on,
                FIGHT_AV,
                |g, p, index| g.set_global(p, index, whom),
                |_, _| {},
            );
            self.count(Outcome::Compiled, "");
        } else {
            self.fallback(
                "StartCombat in a talk by or against someone known only at run time or not \
                 placed: no fight; dropped",
            );
        }
    }

    /// `StopCombat` takes back what a line asked of the actor.
    pub(crate) fn no_fight_after_talk(&mut self, p: &mut Proc, call: &Call) {
        if self.state_known(&call.on, FIGHT_AV) {
            self.with_state(
                p,
                &call.on,
                FIGHT_AV,
                |g, p, index| g.set_global(p, index, 0),
                |_, _| {},
            );
        }
    }

    /// The procedure [`TICK`]: the attack a line asked for. A procedure of its
    /// own, with the global read and cleared apart from the rest: the code
    /// and its locals are there once, however many places the actor has.
    pub(crate) fn fight_tick(&mut self) {
        let opponents = self.own_opponents();
        let mut p = Proc::new(TICK);
        self.scope.temps.clear();
        let (wait, lapse) = (p.label(), p.label());
        let (whom, me, them) = (p.temp(), p.temp(), p.temp());
        p.push_i(0);
        p.store_local(whom);
        self.with_state(
            &mut p,
            &None,
            FIGHT_AV,
            |g, p, index| {
                g.get_global(p, index);
                p.store_local(whom);
            },
            |_, _| {},
        );
        p.branch_false(&wait, |p| p.fetch_local(whom));
        p.host(hw::SELF_OBJ);
        p.store_local(me);
        Self::unless_corpse(&mut p, me, &lapse);
        self.when_disabled(&mut p, &lapse);
        p.branch_false(&wait, |p| {
            p.push_i(locals::FLAGS as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(locals::INACTIVE);
            p.binary("band");
            p.unary("not");
        });
        self.unless_here(&mut p, &wait);
        Self::unless_hidden(&mut p, me, &wait);
        Self::unless_on_players_floor(&mut p, me, &wait);
        for opponent in &opponents {
            let Some(n) = number(self.ctx.module, opponent.as_ref()) else {
                continue;
            };
            let next = p.label();
            p.branch_false(&next, |p| {
                p.fetch_local(whom);
                p.push_i(n);
                p.binary("eq");
            });
            match opponent {
                None => {
                    p.host(hw::DUDE_OBJ);
                    p.store_local(them);
                }
                Some(r) => {
                    // Switched off: `them` holds that for a moment.
                    if self.push_disabled(&mut p, r) {
                        p.store_local(them);
                        p.branch_false(&lapse, |p| {
                            p.fetch_local(them);
                            p.unary("not");
                        });
                    }
                    self.slot_object(&mut p, r);
                    p.store_local(them);
                    p.branch_false(&wait, |p| p.fetch_local(them));
                    Self::unless_corpse(&mut p, them, &lapse);
                    Self::unless_hidden(&mut p, them, &wait);
                    Self::unless_on_players_floor(&mut p, them, &wait);
                }
            }
            // A line sent it at the player: it began the fight (14.126).
            if opponent.is_none() {
                self.began_it(&mut p, me);
            }
            p.fetch_local(me);
            p.fetch_local(them);
            p.host(hw::ATTACK_SETUP);
            p.jump(&lapse);
            p.place(&next);
        }
        p.place(&lapse);
        self.with_state(
            &mut p,
            &None,
            FIGHT_AV,
            |g, p, index| g.set_global(p, index, 0),
            |_, _| {},
        );
        p.place(&wait);
        self.asm.add(p);
    }

    /// Whether `conversation` of the running actor ends a fight.
    pub(crate) fn stops_a_fight(&self, conversation: &Conversation) -> bool {
        stops_a_fight(self.ctx.module, &self.own_references(), conversation)
    }

    /// The conversations that end a fight: the place of its package among
    /// the running actor's slots, its own number, whom it is with.
    fn fight_stoppers(&self) -> Vec<(i32, i32, FormKey)> {
        let slots = self.run_slots();
        let mut out = Vec::new();
        for (k, c) in self.conversations().iter().enumerate() {
            let slot = slots.iter().position(|s| s.package == c.id);
            if let (Some(slot), RunTarget::Ref(target)) = (slot, &c.target)
                && self.stops_a_fight(c)
            {
                out.push((slot as i32 + 1, k as i32 + 1, target.clone()));
            }
        }
        out
    }

    /// Whether the running actor may end a fight he stands by.
    pub(crate) fn speaks_in_fight(&self) -> bool {
        !self.fight_stoppers().is_empty()
    }

    /// The procedure [`SPEAK`]. The engine calls `combat_p_proc` with 5 once
    /// a round, after the first, for everybody on the player's floor who is
    /// not in the fight, is shown, and neither dead nor out cold; with 4 at a
    /// turn of his own. When the package chosen now is the one that ends the
    /// fight, its first line is said from where he stands, by its own
    /// conditions; its script runs, and the fight is over. Not to a dead or
    /// absent fighter.
    pub(crate) fn speak_proc(&mut self) {
        let Some((state, _)) = self.cv_local else {
            return;
        };
        let slots = self.run_slots();
        let mut p = Proc::new(SPEAK);
        self.scope.temps.clear();
        let end = p.label();
        p.branch_false(&end, |p| {
            p.host(hw::FIXED_PARAM);
            p.push_i(4);
            p.binary("eq");
            p.host(hw::FIXED_PARAM);
            p.push_i(5);
            p.binary("eq");
            p.binary("or");
        });
        // Not between the lines of a talk.
        p.branch_false(&end, |p| {
            p.push_i(state as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(UNIT);
            p.binary("mod");
            p.push_i(0);
            p.binary("le");
        });
        let (selected, them) = (p.temp(), p.temp());
        if self.copied() {
            p.call(PICK);
            p.store_local(selected);
        } else {
            self.select_walk(&mut p, &slots, selected);
        }
        for (slot, k, target) in self.fight_stoppers() {
            let next = p.label();
            p.branch_false(&next, |p| {
                p.fetch_local(selected);
                p.push_i(slot);
                p.binary("eq");
            });
            self.slot_object(&mut p, &target);
            p.store_local(them);
            p.branch_false(&end, |p| p.fetch_local(them));
            Self::unless_corpse(&mut p, them, &end);
            p.call_stmt(&format!("cvb_{k}_0"));
            p.jump(&end);
            p.place(&next);
        }
        p.place(&end);
        self.asm.add(p);
    }

    /// Jumps to `label` when the critter in local `t` is dead.
    fn unless_corpse(p: &mut Proc, t: u32, label: &str) {
        p.branch_false(label, |p| {
            p.fetch_local(t);
            p.host(hw::CRITTER_STATE);
            p.push_i(1);
            p.binary("band");
            p.unary("not");
        });
    }

    /// Jumps to `label` when the object in local `t` is on another floor
    /// than the player: the engine begins no fight there.
    fn unless_on_players_floor(p: &mut Proc, t: u32, label: &str) {
        p.branch_false(label, |p| {
            p.fetch_local(t);
            p.host(hw::ELEVATION);
            p.host(hw::DUDE_OBJ);
            p.host(hw::ELEVATION);
            p.binary("eq");
        });
    }
}
