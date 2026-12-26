//! Health by number (contracts 14.73).
//!
//! A script's Health is in the source's scale; the layer's hit points were
//! scaled down (`hp_scale` of the rebalance table for people, the Fallout 2
//! rule for the player). Every read, set, add and take of Health goes
//! through one factor `f` = our maximum over the source's, so a script's
//! `Health <= 10` and `DamageActorValue Health 25` mean the same share of
//! the person as in the source:
//!
//! * a person: `f` is the table's `hp_scale` (`LowerFacts::health`);
//! * the player: `f` is his maximum (Fallout 2's own rule) over the
//!   source's rule for him (the record's base health, endurance times
//!   `fAVDHealthEnduranceMult` and level times `fAVDHealthLevelMult`),
//!   computed at run time.
//!
//! Current hit points are read by one helper ([`Gen::push_hp_now`]): the
//! engine's stat 35 when it answers (above 0), else the maximum for a
//! living critter ("not known to be hurt"); a dead one reads 0.

use super::asm::Proc;
use super::generator::{Gen, Ty};
use super::words::{self as hw};
use crate::ir::Expr;
use crate::item_events::LIMBS;

/// The smallest source figure that is an instant kill, not a share of the
/// person's hit points.
const KILL: i32 = 1000;

impl Gen<'_, '_> {
    /// Pushes the critter in temporary `t`'s current hit points in our
    /// scale: 0 for a dead one, stat 35 when above 0, else its maximum.
    pub(crate) fn push_hp_now(&mut self, p: &mut Proc, t: u32) {
        let out = p.temp();
        let cur = p.temp();
        let done = p.label();
        let unknown = p.label();
        p.push_i(0);
        p.store_local(out);
        p.branch_false(&done, |p| {
            p.fetch_local(t);
            p.host(hw::CRITTER_STATE);
            p.push_i(1);
            p.binary("band");
            p.push_i(0);
            p.binary("eq");
        });
        p.fetch_local(t);
        p.push_i(35);
        p.host(hw::GET_CRITTER_STAT);
        p.store_local(cur);
        p.branch_false(&unknown, |p| {
            p.fetch_local(cur);
            p.push_i(0);
            p.binary("gt");
        });
        p.fetch_local(cur);
        p.store_local(out);
        p.jump(&done);
        p.place(&unknown);
        self.push_hp_max(p, t);
        p.store_local(out);
        p.place(&done);
        p.fetch_local(out);
    }

    /// Pushes the critter in temporary `t`'s maximum hit points.
    pub(crate) fn push_hp_max(&mut self, p: &mut Proc, t: u32) {
        p.fetch_local(t);
        p.push_i(7);
        p.host(hw::GET_CRITTER_STAT);
    }

    /// Pushes `f`, our hit points over the source's, as a float: the
    /// player's by Fallout 2's maximum over the source's rule for him,
    /// anyone else's the table's `hp_scale`.
    pub(crate) fn push_hp_factor(&mut self, p: &mut Proc, t: u32) {
        let people = self.ctx.facts.health.people;
        let [base, per_end, per_level] = self.ctx.facts.health.player;
        if base + per_end + per_level == 0 {
            p.push_f(people);
            return;
        }
        let out = p.temp();
        let source = p.temp();
        let done = p.label();
        p.push_f(people);
        p.store_local(out);
        // Not the player: the table's figure.
        p.branch_false(&done, |p| {
            p.fetch_local(t);
            p.host(hw::DUDE_OBJ);
            p.binary("eq");
        });
        p.push_i(base);
        p.host(hw::DUDE_OBJ);
        p.push_i(2);
        p.host(hw::GET_CRITTER_STAT);
        p.push_i(per_end);
        p.binary("mul");
        p.binary("add");
        p.push_i(1);
        p.host(hw::GET_PC_STAT);
        p.push_i(per_level);
        p.binary("mul");
        p.binary("add");
        p.store_local(source);
        p.push_f(1.0);
        p.store_local(out);
        p.branch_false(&done, |p| {
            p.fetch_local(source);
            p.push_i(0);
            p.binary("gt");
        });
        self.push_hp_max(p, t);
        p.push_f(1.0);
        p.binary("mul");
        p.fetch_local(source);
        p.binary("div");
        p.store_local(out);
        p.place(&done);
        p.fetch_local(out);
    }

    /// `GetActorValue Health` (`maximum` false) or `GetBaseActorValue` and
    /// `GetPermanentActorValue` (true) of the subject, in the source's
    /// scale, as a float.
    pub(crate) fn health_read(
        &mut self,
        p: &mut Proc,
        on: &Option<crate::ir::RefExpr>,
        maximum: bool,
    ) -> Ty {
        let t = p.temp();
        self.subject(p, on);
        p.store_local(t);
        if maximum {
            self.push_hp_max(p, t);
        } else {
            self.push_hp_now(p, t);
        }
        p.push_f(1.0);
        p.binary("mul");
        self.push_hp_factor(p, t);
        p.binary("div");
        Ty::Float
    }

    /// `GetHealthPercentage`: current over maximum, 0 to 1; 0 for a dead
    /// one or one with no maximum.
    pub(crate) fn health_fraction(&mut self, p: &mut Proc, on: &Option<crate::ir::RefExpr>) -> Ty {
        let t = p.temp();
        let m = p.temp();
        let out = p.temp();
        let done = p.label();
        self.subject(p, on);
        p.store_local(t);
        self.push_hp_max(p, t);
        p.store_local(m);
        p.push_f(0.0);
        p.store_local(out);
        p.branch_false(&done, |p| {
            p.fetch_local(m);
            p.push_i(0);
            p.binary("gt");
        });
        if self.scope.talk_condition {
            // About the player, an unanswered stat 35 is lightly hurt (0.9,
            // below 1 and below no lower step), so a doctor offers to heal.
            let normal = p.label();
            p.branch_false(&normal, |p| {
                p.fetch_local(t);
                p.host(hw::DUDE_OBJ);
                p.binary("eq");
            });
            p.branch_false(&normal, |p| {
                p.fetch_local(t);
                p.host(hw::CRITTER_STATE);
                p.push_i(1);
                p.binary("band");
                p.push_i(0);
                p.binary("eq");
            });
            p.branch_false(&normal, |p| {
                p.fetch_local(t);
                p.push_i(35);
                p.host(hw::GET_CRITTER_STAT);
                p.push_i(0);
                p.binary("le");
            });
            p.push_f(0.9);
            p.store_local(out);
            p.jump(&done);
            p.place(&normal);
        }
        self.push_hp_now(p, t);
        p.push_f(1.0);
        p.binary("mul");
        p.fetch_local(m);
        p.binary("div");
        p.store_local(out);
        p.place(&done);
        p.fetch_local(out);
        Ty::Float
    }

    /// Pushes a source change of `amount` hit points (an expression) in our
    /// scale, an int: `amount * f` rounded, at least 1 for a positive one
    /// and at most -1 for a negative one; a figure of 1000 or more is an
    /// instant kill and stays as it is. With `chance` (a gain: regeneration
    /// adds a little every tick) a positive figure that scales below 1 is 1
    /// with the chance of its fraction and 0 otherwise, so that over time the
    /// amount is right; a loss keeps its at least 1.
    pub(crate) fn scaled_hp(&mut self, p: &mut Proc, t: u32, amount: &Expr, chance: bool) {
        let n = p.temp();
        let out = p.temp();
        let done = p.label();
        self.expr_int(p, amount);
        p.store_local(n);
        p.fetch_local(n);
        p.store_local(out);
        // Zero stays zero; an instant kill stays whole.
        p.branch_false(&done, |p| p.fetch_local(n));
        p.branch_false(&done, |p| {
            p.fetch_local(n);
            p.push_i(KILL);
            p.binary("lt");
            p.fetch_local(n);
            p.push_i(-KILL);
            p.binary("gt");
            p.binary("band");
        });
        p.fetch_local(n);
        p.push_f(1.0);
        p.binary("mul");
        self.push_hp_factor(p, t);
        p.binary("mul");
        // Round half away from zero.
        let neg = p.label();
        let rounded = p.label();
        p.store_local(out);
        p.branch_false(&neg, |p| {
            p.fetch_local(out);
            p.push_i(0);
            p.binary("gt");
        });
        if chance {
            let whole = p.label();
            let limit = p.temp();
            p.branch_false(&whole, |p| {
                p.fetch_local(out);
                p.push_f(1.0);
                p.binary("lt");
            });
            // Below 1: 1 with the chance of the fraction (per mille).
            p.fetch_local(out);
            p.push_f(1000.0);
            p.binary("mul");
            p.unary("ftoi");
            p.store_local(limit);
            p.push_i(0);
            p.store_local(out);
            p.branch_false(&rounded, |p| {
                p.push_i(1);
                p.push_i(1000);
                p.host(hw::RANDOM);
                p.fetch_local(limit);
                p.binary("le");
            });
            p.push_i(1);
            p.store_local(out);
            p.jump(&rounded);
            p.place(&whole);
        }
        p.fetch_local(out);
        p.push_f(0.5);
        p.binary("add");
        p.unary("ftoi");
        p.store_local(out);
        p.branch_false(&rounded, |p| {
            p.fetch_local(out);
            p.push_i(1);
            p.binary("lt");
        });
        p.push_i(1);
        p.store_local(out);
        p.jump(&rounded);
        p.place(&neg);
        p.fetch_local(out);
        p.push_f(0.5);
        p.binary("sub");
        p.unary("ftoi");
        p.store_local(out);
        p.branch_false(&rounded, |p| {
            p.fetch_local(out);
            p.push_i(-1);
            p.binary("gt");
        });
        p.push_i(-1);
        p.store_local(out);
        p.place(&rounded);
        p.place(&done);
        p.fetch_local(out);
    }

    /// Takes `amount` (a temporary, our scale, above 0) hit points from the
    /// critter in `t`. This is the one place a loss of Health is made; who has
    /// none left dies as by a `Kill` (`Gen::take_health`).
    pub(crate) fn take_hp(
        &mut self,
        p: &mut Proc,
        on: &Option<crate::ir::RefExpr>,
        t: u32,
        amount: u32,
    ) {
        let spare = self.may_be_hired(on);
        self.take_health(p, t, amount, spare);
    }

    /// `SetActorValue`, `ModActorValue` and `RestoreActorValue` of Health.
    /// A set to N takes the person to N in the source's scale (at least 1
    /// for an N of 1 or more, so no set kills), from his current hit points
    /// as [`Gen::push_hp_now`] reads them (his maximum while the engine
    /// does not say he is hurt); an add or restore changes by N scaled.
    pub(crate) fn health_write(&mut self, p: &mut Proc, call: &crate::ir::Call, name: &str) {
        let amount = call.args.get(1).cloned().unwrap_or(Expr::Int(0));
        let set = name == "SetActorValue";
        self.with_object(p, &call.on, |g, p, t| {
            let delta = p.temp();
            g.scaled_hp(p, t, &amount, !set);
            if set {
                // The target in our scale (at least 1 for a source 1 or
                // more) less his maximum, after he is made whole: with
                // today's engine his hit points cannot be read, and taking
                // the difference from the maximum of one who is hurt would
                // kill him.
                let alive = p.label();
                p.branch_false(&alive, |p| {
                    p.fetch_local(t);
                    p.host(hw::CRITTER_STATE);
                    p.push_i(1);
                    p.binary("band");
                    p.push_i(0);
                    p.binary("eq");
                });
                p.fetch_local(t);
                g.push_hp_max(p, t);
                p.host_stmt(hw::CRITTER_HEAL);
                p.place(&alive);
                g.push_hp_max(p, t);
                p.binary("sub");
            }
            p.store_local(delta);
            let up = p.label();
            let end = p.label();
            p.branch_false(&up, |p| {
                p.fetch_local(delta);
                p.push_i(0);
                p.binary("lt");
            });
            // A loss.
            let loss = p.temp();
            p.push_i(0);
            p.fetch_local(delta);
            p.binary("sub");
            p.store_local(loss);
            g.take_hp(p, &call.on, t, loss);
            p.jump(&end);
            p.place(&up);
            // The dead are not raised.
            p.branch_false(&end, |p| {
                p.fetch_local(t);
                p.host(hw::CRITTER_STATE);
                p.push_i(1);
                p.binary("band");
                p.push_i(0);
                p.binary("eq");
            });
            p.fetch_local(t);
            p.fetch_local(delta);
            p.host_stmt(hw::CRITTER_HEAL);
            p.place(&end);
        });
        self.count(crate::lowered::Outcome::Compiled, "");
    }

    /// Heals crippled limbs (`bits`) with `mod_critter_heal_injury`, which clears `mask & 0x7C` of a
    /// living critter (contracts 14.79).
    pub(crate) fn cure_limbs(&mut self, p: &mut Proc, t: u32, bits: i32) {
        p.fetch_local(t);
        p.push_i(bits);
        p.host_stmt(hw::MOD_CRITTER_HEAL_INJURY);
    }

    /// `ResetHealth`: the critter's hit points to its maximum (a dead one is
    /// not raised) and, where the engine allows, its limbs whole.
    pub(crate) fn reset_health(&mut self, p: &mut Proc, call: &crate::ir::Call) {
        self.with_object(p, &call.on, Self::make_whole);
        self.count(crate::lowered::Outcome::Compiled, "");
    }

    /// The hit points of the critter in temporary `t` to its maximum and its
    /// limbs whole; a dead one is left as it is.
    pub(crate) fn make_whole(&mut self, p: &mut Proc, t: u32) {
        let end = p.label();
        p.branch_false(&end, |p| {
            p.fetch_local(t);
            p.host(hw::CRITTER_STATE);
            p.push_i(1);
            p.binary("band");
            p.push_i(0);
            p.binary("eq");
        });
        // The engine caps a heal at the maximum.
        p.fetch_local(t);
        self.push_hp_max(p, t);
        p.host_stmt(hw::CRITTER_HEAL);
        self.cure_limbs(p, t, LIMBS.iter().sum());
        p.place(&end);
    }

    /// `RestoreActorValue RadiationRads N` and `ModActorValue RadiationRads
    /// N` of the player: `radiation_dec` and `radiation_inc` by `N` in our
    /// scale (the table's `aid.radiation_scale`, as a drug's rads).
    pub(crate) fn radiation_write(
        &mut self,
        p: &mut Proc,
        call: &crate::ir::Call,
        name: &str,
    ) -> bool {
        let amount = call.args.get(1).cloned().unwrap_or(Expr::Int(0));
        let down = match (name, &amount) {
            ("RestoreActorValue", _) => true,
            ("ModActorValue", Expr::Int(v)) => *v < 0,
            _ => {
                self.fallback(&format!(
                    "{name} of radiation, not a restore or a constant add; dropped"
                ));
                return true;
            }
        };
        if !matches!(call.on, Some(crate::ir::RefExpr::Player)) {
            self.fallback(&format!(
                "{name} of radiation on someone but the player: Fallout 2 keeps the player's \
                 only; dropped"
            ));
            return true;
        }
        let rads = self.ctx.facts.health.rads;
        p.host(hw::DUDE_OBJ);
        match &amount {
            Expr::Int(v) => p.push_i(v.abs()),
            other => self.expr_int(p, other),
        }
        p.push_f(rads);
        p.binary("mul");
        p.push_f(0.5);
        p.binary("add");
        p.unary("ftoi");
        p.host_stmt(if down {
            super::runtime::words::RADIATION_DEC
        } else {
            super::runtime::words::RADIATION_INC
        });
        self.count(crate::lowered::Outcome::Compiled, "");
        true
    }
}
