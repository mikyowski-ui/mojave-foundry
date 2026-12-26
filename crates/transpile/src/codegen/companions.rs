//! Companions who are knocked out instead of killed (contracts 14.225,
//! [`crate::companions`]).
//!
//! - In `mzzhelp`: [`SPARE`] at a hit, for the one hit and for one who hurts
//!   himself; [`DOWN`] at each event of a fight.
//! - In a companion's own program: [`LYING`] at his tick, outside fights.
//! - In a program that does damage itself: [`HURT`] in place of
//!   `critter_damage`, and [`Gen::leave_one`] before a loss of Health.

use super::asm::Proc;
use super::generator::Gen;
use super::helpers::unless;
use super::runtime::words;
use super::words as hw;
use crate::companions::{LIES, RISES_WITH, fallen_global};
use crate::ir::RefExpr;

/// The hook program's procedure at a hit.
const SPARE: &str = "spare";
/// Its procedure at a turn's start and end, and at the fight's.
const DOWN: &str = "down";
/// A companion's own: whether he lies.
const LYING: &str = "kd_lies";
/// `critter_damage`, but no companion dies of it.
pub(super) const HURT: &str = "hurt";
/// The program variables [`HURT`] takes its operands from.
const OPERANDS: [&str; 3] = ["h_who", "h_much", "h_kind"];

/// `get_critter_stat`: hit points now, all of them; the first of the damage
/// thresholds and of the resistances, in the order of the damage types.
const HP_NOW: i32 = 35;
const HP_MAX: i32 = 7;
const THRESHOLD: i32 = 17;
const RESISTANCE: i32 = 24;
/// `critter_damage`: past the armour.
const BYPASS: i32 = 0x100;
/// What a hit does to its victim: he dies; he is knocked out or down. The
/// engine would keep the last two beyond the fight.
const DEAD: i32 = 0x80;
const KNOCKED: i32 = 0x03;

/// Pushes a stat of the critter in a temporary.
fn stat(p: &mut Proc, who: u32, stat: i32) {
    p.fetch_local(who);
    p.push_i(stat);
    p.host(hw::GET_CRITTER_STAT);
}

/// Pushes the party's member of the prototype of the critter in `who`.
fn namesake(p: &mut Proc, who: u32) {
    p.fetch_local(who);
    p.host(hw::OBJ_PID);
    p.host(words::PARTY_MEMBER_OBJ);
}

/// Jumps to `label` unless the critter in `who` travels with the player.
fn unless_companion(p: &mut Proc, who: u32, label: &str) {
    unless(p, label, |p| p.fetch_local(who));
    p.branch_false(label, |p| {
        p.fetch_local(who);
        p.host(hw::DUDE_OBJ);
        p.binary("ne");
    });
    p.branch_false(label, |p| {
        namesake(p, who);
        p.fetch_local(who);
        p.binary("eq");
    });
}

/// Lays the critter in `who` down, or wakes it.
fn sleep(p: &mut Proc, who: u32, on: i32) {
    p.fetch_local(who);
    p.push_i(on);
    p.host_stmt(hw::MOD_SET_SLEEPING);
}

/// Lays it down once nothing moves it: an animation in play would leave it
/// standing at its end.
fn lay_down(p: &mut Proc, who: u32) {
    let busy = p.label();
    p.branch_false(&busy, |p| {
        p.fetch_local(who);
        p.host(hw::ANIM_BUSY);
        p.unary("not");
    });
    sleep(p, who, 1);
    p.place(&busy);
}

impl Gen<'_, '_> {
    /// Whether the layer has companions who are knocked out.
    fn spares(&self) -> bool {
        !self.ctx.module.deaths.hired.is_empty()
    }

    /// Since when the running companion lies, if he is one.
    pub(super) fn fallen(&self) -> Option<u32> {
        let base = self.actor.as_ref()?;
        self.ctx.numbers.global(&fallen_global(base))
    }

    /// Whether the person `on` names may be a companion.
    pub(super) fn may_be_hired(&self, on: &Option<RefExpr>) -> bool {
        self.spares()
            && match on {
                Some(RefExpr::Player) => false,
                None | Some(RefExpr::SelfRef) => self.fallen().is_some(),
                Some(RefExpr::Placed(r)) => (self.base_of_ref(r))
                    .is_some_and(|base| self.ctx.module.deaths.hired.contains(&base)),
                Some(_) => true,
            }
    }

    /// Calls [`SPARE`] at a hit.
    pub(super) fn call_spare(&self, p: &mut Proc) {
        if self.spares() {
            p.call_stmt(SPARE);
        }
    }

    /// Calls [`DOWN`] at a turn's event.
    pub(super) fn call_down(&self, p: &mut Proc) {
        if self.spares() {
            p.call_stmt(DOWN);
        }
    }

    /// The hook program's procedures.
    pub(super) fn companion_procs(&mut self) {
        if !self.spares() {
            return;
        }
        let mut proc = Proc::new(SPARE);
        let p = &mut proc;
        // Whom the hit is for, and who strikes and may hurt himself.
        for (who, damage, flags) in [(0, 2, 4), (1, 3, 5)] {
            let mark = p.mark();
            let safe = p.label();
            let [who, much, does] = [who, damage, flags].map(|index| Self::argument(p, index));
            unless(p, &safe, |p| p.fetch_local(who));
            let hp = p.temp();
            stat(p, who, HP_NOW);
            p.store_local(hp);
            p.branch_false(&safe, |p| {
                p.fetch_local(much);
                p.fetch_local(hp);
                p.binary("ge");
                p.fetch_local(does);
                p.push_i(DEAD);
                p.binary("band");
                p.binary("or");
            });
            p.branch_false(&safe, |p| {
                p.fetch_local(hp);
                p.push_i(0);
                p.binary("gt");
            });
            unless_companion(p, who, &safe);
            // The returns: damage and effects lie two before the arguments.
            p.push_i(damage - 2);
            p.fetch_local(hp);
            p.push_i(1);
            p.binary("sub");
            p.host_stmt(hw::MOD_SET_HOOK_RETURN);
            p.push_i(flags - 2);
            p.fetch_local(does);
            p.push_i(!(DEAD | KNOCKED));
            p.binary("band");
            p.host_stmt(hw::MOD_SET_HOOK_RETURN);
            if damage == 2 {
                p.push_i(4);
                p.push_i(0);
                p.host_stmt(hw::MOD_SET_HOOK_RETURN);
            }
            p.place(&safe);
            p.release(mark);
        }
        self.asm.add(proc);

        let mut people: Vec<(u32, u32)> = Vec::new();
        for object in &self.ctx.facts.placement.objects {
            if object.kind == crate::ir::PlacedKind::Critter
                && let (Some(base), Some(pid)) = (&object.base, object.pid)
                && let Some(global) = self.ctx.numbers.global(&fallen_global(base))
            {
                people.push((pid, global));
            }
        }
        people.sort_unstable();
        people.dedup();
        let mut proc = Proc::new(DOWN);
        let p = &mut proc;
        self.scope.temps.clear();
        let event = Self::argument(p, 0);
        let turn = Self::argument(p, 1);
        for (pid, fallen) in people {
            let mark = p.mark();
            let next = p.label();
            let who = p.temp();
            p.push_i(pid as i32);
            p.host(words::PARTY_MEMBER_OBJ);
            p.store_local(who);
            unless(p, &next, |p| p.fetch_local(who));
            let hp = p.temp();
            stat(p, who, HP_NOW);
            p.store_local(hp);
            p.branch_false(&next, |p| {
                p.fetch_local(hp);
                p.push_i(0);
                p.binary("gt");
            });
            let lies = p.label();
            p.branch_false(&lies, |p| {
                p.fetch_local(hp);
                p.push_i(1);
                p.binary("gt");
            });
            // Healed, or never down.
            unless(p, &next, |p| self.get_global(p, fallen));
            sleep(p, who, 0);
            self.set_global(p, fallen, 0);
            p.jump(&next);
            p.place(&lies);
            let over = p.label();
            p.branch_false(&over, |p| {
                p.fetch_local(event);
                p.push_i(0);
                p.binary("ge");
            });
            // Between two turns nothing moves any more.
            p.branch_false(&next, |p| {
                p.fetch_local(event);
                p.push_i(1);
                p.binary("eq");
            });
            self.falls(p, fallen);
            let down = p.label();
            p.branch_false(&down, |p| {
                p.fetch_local(who);
                p.host(hw::MOD_IS_SLEEPING);
                p.unary("not");
            });
            Self::leave_fight(p, |p| p.fetch_local(who));
            lay_down(p, who);
            p.place(&down);
            p.branch_false(&next, |p| {
                p.fetch_local(turn);
                p.fetch_local(who);
                p.binary("eq");
            });
            // His own turn is over before it begins.
            p.push_i(0);
            p.push_i(1);
            p.host_stmt(hw::MOD_SET_HOOK_RETURN);
            p.jump(&next);
            p.place(&over);
            self.rises(p, who, fallen);
            p.place(&next);
            p.release(mark);
        }
        self.asm.add(proc);
    }

    /// Notes since when he lies, once.
    fn falls(&mut self, p: &mut Proc, fallen: u32) {
        let noted = p.label();
        p.branch_false(&noted, |p| {
            self.get_global(p, fallen);
            p.unary("not");
        });
        self.set_global_with(p, fallen, |_, p| p.host(hw::GAME_TIME));
        p.place(&noted);
    }

    /// The companion in `who` gets up, with his share of hit points.
    fn rises(&mut self, p: &mut Proc, who: u32, fallen: u32) {
        sleep(p, who, 0);
        p.fetch_local(who);
        stat(p, who, HP_MAX);
        p.push_i(RISES_WITH);
        p.binary("mul");
        p.push_i(100);
        p.binary("div");
        p.host_stmt(hw::CRITTER_HEAL);
        self.set_global(p, fallen, 0);
    }

    /// [`LYING`], of a companion's own program.
    pub(super) fn lying_proc(&mut self) {
        let Some(fallen) = self.fallen() else {
            return;
        };
        let mut proc = Proc::with_result(LYING);
        let p = &mut proc;
        self.scope.temps.clear();
        let out = p.result_slot().unwrap_or_default();
        p.push_i(0);
        p.store_local(out);
        let end = p.label();
        let (me, mate) = (p.temp(), p.temp());
        p.host(hw::SELF_OBJ);
        p.store_local(me);
        namesake(p, me);
        p.store_local(mate);
        // Not a copy of him while he travels; the one shown when he does
        // not, and that one only gets up: he can die.
        let (own, lies) = (p.label(), p.label());
        unless(p, &own, |p| p.fetch_local(mate));
        p.branch_false(&end, |p| {
            p.fetch_local(mate);
            p.fetch_local(me);
            p.binary("eq");
        });
        let hp = p.temp();
        stat(p, me, HP_NOW);
        p.store_local(hp);
        p.branch_false(&end, |p| {
            p.fetch_local(hp);
            p.push_i(0);
            p.binary("gt");
        });
        p.branch_false(&lies, |p| {
            p.fetch_local(hp);
            p.push_i(1);
            p.binary("gt");
        });
        // Healed, or never down.
        unless(p, &end, |p| self.get_global(p, fallen));
        sleep(p, me, 0);
        self.set_global(p, fallen, 0);
        p.jump(&end);
        p.place(&own);
        unless(p, &end, |p| self.get_global(p, fallen));
        Self::unless_hidden(p, me, &end);
        Self::when_dead(p, me, &end);
        p.place(&lies);
        self.falls(p, fallen);
        let up = p.label();
        p.branch_false(&up, |p| {
            p.host(hw::GAME_TIME);
            self.get_global(p, fallen);
            p.binary("sub");
            p.push_i(LIES);
            p.binary("lt");
        });
        lay_down(p, me);
        p.push_i(1);
        p.store_local(out);
        p.jump(&end);
        p.place(&up);
        self.rises(p, me, fallen);
        p.place(&end);
        self.asm.add(proc);
    }

    /// Ends the companion's tick while he lies.
    pub(super) fn unless_lying(&mut self, p: &mut Proc) {
        if self.fallen().is_none() {
            return;
        }
        let up = p.label();
        p.branch_false(&up, |p| p.call(LYING));
        p.ret();
        p.place(&up);
    }

    /// Ends the companion's talk while he lies.
    pub(super) fn no_talk_lying(&mut self, p: &mut Proc) {
        if self.fallen().is_none() {
            return;
        }
        let up = p.label();
        p.branch_false(&up, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::MOD_IS_SLEEPING);
        });
        p.ret();
        p.place(&up);
    }

    /// `critter_damage` of what is pushed (who, how much, of what kind).
    pub(super) fn hurt(&mut self, p: &mut Proc) {
        if !self.spares() {
            p.host(words::CRITTER_DAMAGE);
            return;
        }
        for name in OPERANDS.iter().rev() {
            let slot = self.asm.pvar(name, 0);
            p.store_global(slot);
        }
        self.pending_procs.insert(HURT.to_owned());
        p.call_stmt(HURT);
    }

    /// [`HURT`]: what the engine would take off a companion after his armour
    /// (SPEC-005, `critter_damage`) leaves him one hit point.
    pub(super) fn hurt_body(&mut self, p: &mut Proc) {
        let [who, much, kind] = OPERANDS.map(|name| {
            let t = p.temp();
            let slot = self.asm.pvar(name, 0);
            p.fetch_global(slot);
            p.store_local(t);
            t
        });
        let safe = p.label();
        unless_companion(p, who, &safe);
        let (net, hp) = (p.temp(), p.temp());
        let armour = |p: &mut Proc, first: i32| {
            p.fetch_local(who);
            p.push_i(first);
            p.fetch_local(kind);
            p.binary("add");
            p.host(hw::GET_CRITTER_STAT);
        };
        p.fetch_local(much);
        armour(p, THRESHOLD);
        p.binary("sub");
        p.store_local(net);
        p.fetch_local(net);
        p.fetch_local(net);
        armour(p, RESISTANCE);
        p.binary("mul");
        p.push_i(100);
        p.binary("div");
        p.binary("sub");
        p.store_local(net);
        stat(p, who, HP_NOW);
        p.store_local(hp);
        p.branch_false(&safe, |p| {
            p.fetch_local(net);
            p.fetch_local(hp);
            p.binary("ge");
            p.fetch_local(hp);
            p.push_i(0);
            p.binary("gt");
            p.binary("and");
        });
        p.fetch_local(hp);
        p.push_i(1);
        p.binary("sub");
        p.store_local(much);
        p.fetch_local(kind);
        p.push_i(BYPASS);
        p.binary("bor");
        p.store_local(kind);
        p.place(&safe);
        for operand in [who, much, kind] {
            p.fetch_local(operand);
        }
        p.host(words::CRITTER_DAMAGE);
    }

    /// Before a loss of Health by script: `amount` leaves the critter in `t`
    /// one hit point, if it is a companion.
    pub(super) fn leave_one(&mut self, p: &mut Proc, t: u32, amount: u32) {
        let safe = p.label();
        unless_companion(p, t, &safe);
        p.branch_false(&safe, |p| {
            p.fetch_local(amount);
            stat(p, t, HP_NOW);
            p.binary("ge");
        });
        stat(p, t, HP_NOW);
        p.push_i(1);
        p.binary("sub");
        p.store_local(amount);
        p.place(&safe);
    }
}
