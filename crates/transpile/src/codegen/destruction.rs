//! Things that break in the programs ([`crate::destruction`]): the damage
//! calls, and the tick of a thing's own program that runs its
//! `OnDestructionStageChange` blocks, each once for each time its stage is
//! reached.
//!
//! A program runs every placed reference of its base, so which one it is
//! must be found before a damage is read there. [`OWN_PROC`] finds it by the
//! place once and keeps the answer in a local: the number of the reference's
//! damage global and 1, or -1 for one that keeps its damage in the instance.

use super::activation::Spot;
use super::asm::Proc;
use super::generator::Gen;
use super::words as hw;
use crate::actor_state::{DAMAGE_AV, DESTROYED_AV, av_global};
use crate::destruction::Destruction;
use crate::gates::Gate;
use crate::ir::{Block, Call, Event, Expr, FormKey, RefExpr, Stmt};
use crate::lowered::Outcome;

/// The procedure that finds which reference the running thing is.
const OWN_PROC: &str = "dmg_own";

/// The locals of a thing's damage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DamageLocals {
    /// Which reference it is: 0 not looked up yet.
    pub own: u32,
    /// Its damage, when no global keeps it.
    pub taken: u32,
    /// How many of its stages it had reached at its last tick.
    pub reached: u32,
}

/// Where a thing's destroyed state is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Destroyed {
    Global(u32),
    /// A local of the running instance.
    Local(u32),
}

/// Where a thing's damage is.
#[derive(Debug, Clone, Copy)]
enum Kept {
    /// In a global.
    Global(u32),
    /// The running thing's own ([`OWN_PROC`] has run).
    Own(DamageLocals),
}

impl Gen<'_, '_> {
    /// The destruction data of the running things, when the layer keeps
    /// their damage.
    fn own_destruction(&self) -> Option<Destruction> {
        if self.actor.is_some() || !self.scope.has_self {
            return None;
        }
        self.own_references()
            .iter()
            .find_map(|r| self.ctx.module.breakables.get(r))
            .map(|b| b.data.clone())
    }

    /// Reserves the locals of an object program whose things break.
    pub fn keeps_damage(&mut self) -> Option<DamageLocals> {
        self.own_destruction()?;
        let first = self.local_count;
        self.local_count += 3;
        Some(DamageLocals {
            own: first,
            taken: first + 1,
            reached: first + 2,
        })
    }

    /// Whether the running thing's program has anything to do with its
    /// damage by itself.
    pub fn damage_ticks(&self, blocks: &[Block]) -> bool {
        self.own_destruction().is_some_and(|d| d.runs())
            || blocks
                .iter()
                .any(|b| matches!(b.event, Event::OnDestructionStageChange { .. }))
    }

    /// The procedure [`OWN_PROC`].
    pub fn damage_procedure(&mut self) {
        let Some(locals) = self.damage else {
            return;
        };
        let mut p = Proc::new(OWN_PROC);
        self.scope.temps.clear();
        let known = p.label();
        p.branch_false(&known, |p| {
            p.push_i(locals.own as i32);
            p.host(hw::LOCAL_VAR);
            p.unary("not");
        });
        self.set_local(&mut p, locals.own, -1);
        for reference in self.own_references() {
            let global = self.ctx.numbers.global(&av_global(&reference, DAMAGE_AV));
            let (Some(global), Some(at)) = (global, self.spot_of(&reference)) else {
                continue;
            };
            let next = p.label();
            Self::unless_self_at(&mut p, &at, &next);
            self.set_local(&mut p, locals.own, global as i32 + 1);
            p.jump(&known);
            p.place(&next);
        }
        p.place(&known);
        self.asm.add(p);
    }

    /// Whether the layer keeps the damage of what `on` names.
    fn damage_known(&self, on: &Option<RefExpr>) -> bool {
        match on {
            None | Some(RefExpr::SelfRef) => {
                self.damage.is_some() && self.own_destruction().is_some()
            }
            _ => self.state_known(on, DAMAGE_AV),
        }
    }

    /// Runs `body` for the thing `on` names, with its destruction data;
    /// false, and nothing emitted, when the layer keeps no damage of it.
    fn with_damage(
        &mut self,
        p: &mut Proc,
        on: &Option<RefExpr>,
        mut body: impl FnMut(&mut Self, &mut Proc, Kept, &Destruction),
    ) -> bool {
        if matches!(on, None | Some(RefExpr::SelfRef)) {
            let (Some(data), Some(locals)) = (self.own_destruction(), self.damage) else {
                return false;
            };
            p.call_stmt(OWN_PROC);
            body(self, p, Kept::Own(locals), &data);
            return true;
        }
        if !self.state_known(on, DAMAGE_AV) {
            return false;
        }
        let of_global = |g: &Self, index: u32| {
            g.ctx
                .module
                .breakables
                .iter()
                .find(|(r, _)| g.ctx.numbers.global(&av_global(r, DAMAGE_AV)) == Some(index))
                .map(|(_, b)| b.data.clone())
        };
        self.with_state(
            p,
            on,
            DAMAGE_AV,
            |g, p, index| {
                if let Some(data) = of_global(g, index) {
                    body(g, p, Kept::Global(index), &data);
                }
            },
            |_, _| {},
        )
    }

    /// A thing's damage into the temporary `t`.
    fn read_damage(&mut self, p: &mut Proc, kept: Kept, t: u32) {
        match kept {
            Kept::Global(g) => {
                self.get_global(p, g);
                p.store_local(t);
            }
            Kept::Own(locals) => {
                let instance = p.label();
                let end = p.label();
                p.branch_false(&instance, |p| Self::has_global(p, locals));
                Self::own_global(p, locals);
                p.host(hw::GLOBAL_VAR);
                p.store_local(t);
                p.jump(&end);
                p.place(&instance);
                self.get_local(p, locals.taken);
                p.store_local(t);
                p.place(&end);
            }
        }
    }

    /// The temporary `t` as a thing's damage.
    fn write_damage(&mut self, p: &mut Proc, kept: Kept, t: u32) {
        match kept {
            Kept::Global(g) => self.set_global_with(p, g, |_, p| p.fetch_local(t)),
            Kept::Own(locals) => {
                let instance = p.label();
                let end = p.label();
                p.branch_false(&instance, |p| Self::has_global(p, locals));
                Self::own_global(p, locals);
                p.fetch_local(t);
                p.host(hw::SET_GLOBAL_VAR);
                p.jump(&end);
                p.place(&instance);
                self.set_local_with(p, locals.taken, |_, p| p.fetch_local(t));
                p.place(&end);
            }
        }
    }

    fn has_global(p: &mut Proc, locals: DamageLocals) {
        p.push_i(locals.own as i32);
        p.host(hw::LOCAL_VAR);
        p.push_i(0);
        p.binary("gt");
    }

    fn own_global(p: &mut Proc, locals: DamageLocals) {
        p.push_i(locals.own as i32);
        p.host(hw::LOCAL_VAR);
        p.push_i(1);
        p.binary("sub");
    }

    /// One blow of the damage in the temporary `blow`: added, but not past
    /// the first stage it reaches that caps it, nor past all the health.
    fn strike(&mut self, p: &mut Proc, kept: Kept, data: &Destruction, blow: u32) {
        // A variable may name dozens of things, and each has its own strike.
        let mark = p.mark();
        let old = p.temp();
        let new = p.temp();
        self.read_damage(p, kept, old);
        let end = p.label();
        p.branch_false(&end, |p| {
            p.fetch_local(blow);
            p.push_i(0);
            p.binary("gt");
        });
        p.fetch_local(old);
        p.fetch_local(blow);
        p.binary("add");
        p.store_local(new);
        let store = p.label();
        for at in data.caps().into_iter().chain([data.health]) {
            let next = p.label();
            // The last bound, the health, holds for every damage.
            if at != data.health {
                p.branch_false(&next, |p| {
                    p.fetch_local(old);
                    p.push_i(at);
                    p.binary("lt");
                });
            }
            p.branch_false(&next, |p| {
                p.fetch_local(new);
                p.push_i(at);
                p.binary("gt");
            });
            p.push_i(at);
            p.store_local(new);
            p.jump(&store);
            p.place(&next);
        }
        p.place(&store);
        self.write_damage(p, kept, new);
        p.place(&end);
        p.release(mark);
    }

    /// `X.DamageObject n`.
    pub fn damage_object(&mut self, p: &mut Proc, call: &Call) {
        let amount = call.args.first().cloned();
        let Some(amount) = amount.filter(|_| self.damage_known(&call.on)) else {
            self.fallback("DamageObject of nothing that can break; dropped");
            return;
        };
        let mark = p.mark();
        let blow = p.temp();
        self.expr_int(p, &amount);
        p.store_local(blow);
        self.with_damage(p, &call.on, |g, p, kept, data| {
            g.strike(p, kept, data, blow);
        });
        p.release(mark);
        self.count(Outcome::Compiled, "");
    }

    /// A shot at the thing `reference` (`super::shooting`).
    pub fn break_thing(&mut self, p: &mut Proc, reference: &FormKey, damage: i32) {
        let mark = p.mark();
        let blow = p.temp();
        p.push_i(damage);
        p.store_local(blow);
        let on = Some(RefExpr::Placed(reference.clone()));
        self.with_damage(p, &on, |g, p, kept, data| g.strike(p, kept, data, blow));
        p.release(mark);
    }

    /// Whether the running object program keeps the state of some of its
    /// things in their instances.
    pub fn keeps_destroyed(&self) -> bool {
        self.actor.is_none()
            && self.scope.has_self
            && self
                .own_references()
                .iter()
                .any(|r| self.ctx.module.destroyed.get(r) == Some(&false))
    }

    /// The running thing's references a script sets destroyed whose state
    /// is in a global: where each stands, and that global.
    fn known_destroyed(&self) -> Vec<(FormKey, Spot, u32)> {
        if self.actor.is_some() || !self.scope.has_self || self.ctx.module.destroyed.is_empty() {
            return Vec::new();
        }
        self.own_references()
            .into_iter()
            .filter(|r| self.ctx.module.destroyed.get(r) == Some(&true))
            .filter_map(|r| {
                let at = self.spot_of(&r)?;
                let state = self.ctx.numbers.global(&av_global(&r, DESTROYED_AV))?;
                Some((r, at, state))
            })
            .collect()
    }

    /// Whether some code sets one of the running things destroyed.
    pub fn may_be_destroyed(&self) -> bool {
        self.destroyed.is_some() || !self.known_destroyed().is_empty()
    }

    /// The running thing's references whose exit grids move, with their
    /// state.
    pub fn own_gates(&self) -> Vec<(Spot, Option<Destroyed>, FormKey, Gate)> {
        let gates = &self.ctx.module.gates;
        if self.actor.is_some() || !self.scope.has_self || gates.is_empty() {
            return Vec::new();
        }
        let known = self.known_destroyed();
        self.own_references()
            .into_iter()
            .filter_map(|r| {
                let gate = gates.get(&r)?.clone();
                let state = known
                    .iter()
                    .find(|(k, _, _)| *k == r)
                    .map(|(_, _, g)| Destroyed::Global(*g))
                    .or(self
                        .destroyed
                        .filter(|_| self.ctx.module.destroyed.contains_key(&r))
                        .map(Destroyed::Local));
                if state.is_none()
                    && !(gate.by_lock || gate.by_state || gate.always || gate.by_step)
                {
                    return None;
                }
                Some((self.spot_of(&r)?, state, r, gate))
            })
            .collect()
    }

    /// Pushes a destroyed state.
    pub fn push_destroyed(&mut self, p: &mut Proc, state: Destroyed) {
        match state {
            Destroyed::Global(g) => self.get_global(p, g),
            Destroyed::Local(l) => {
                p.push_i(l as i32);
                p.host(hw::LOCAL_VAR);
            }
        }
    }

    /// Runs `body` with where the state of what `on` names is; false, and
    /// nothing emitted, when no code sets it destroyed.
    fn with_destroyed(
        &mut self,
        p: &mut Proc,
        on: &Option<RefExpr>,
        mut body: impl FnMut(&mut Self, &mut Proc, Destroyed),
    ) -> bool {
        if self.actor.is_none() && matches!(on, None | Some(RefExpr::SelfRef)) {
            let own = self.known_destroyed();
            let end = p.label();
            for (_, at, state) in &own {
                let next = p.label();
                Self::unless_self_at(p, at, &next);
                body(self, p, Destroyed::Global(*state));
                p.jump(&end);
                p.place(&next);
            }
            if let Some(local) = self.destroyed {
                body(self, p, Destroyed::Local(local));
            }
            p.place(&end);
            return self.may_be_destroyed();
        }
        self.state_known(on, DESTROYED_AV)
            && self.with_state(
                p,
                on,
                DESTROYED_AV,
                |g, p, state| body(g, p, Destroyed::Global(state)),
                |_, _| {},
            )
    }

    /// `X.SetDestroyed n`.
    pub fn set_destroyed(&mut self, p: &mut Proc, call: &Call) {
        let flag = call.args.first().cloned().unwrap_or(Expr::Int(0));
        let set = self.with_destroyed(p, &call.on, |g, p, state| {
            let value = |g: &mut Self, p: &mut Proc| match &flag {
                Expr::Int(v) => p.push_i(i32::from(*v != 0)),
                _ => {
                    g.expr_int(p, &flag);
                    p.push_i(0);
                    p.binary("ne");
                }
            };
            match state {
                Destroyed::Global(global) => g.set_global_with(p, global, value),
                Destroyed::Local(local) => g.set_local_with(p, local, value),
            }
        });
        if set {
            self.gate_at_once(p, &call.on);
            self.count(Outcome::Compiled, "");
        } else {
            self.fallback("SetDestroyed of nothing placed; dropped");
        }
    }

    /// Jumps to `label` when the running thing or person is set destroyed.
    pub fn unless_destroyed(&mut self, p: &mut Proc, label: &str) {
        self.with_destroyed(p, &None, |g, p, state| {
            p.branch_false(label, |p| {
                g.push_destroyed(p, state);
                p.unary("not");
            });
        });
    }

    /// The player's hand on a thing set destroyed: nothing happens, and the
    /// engine does nothing of its own; jumps to `label`. A person who opens
    /// a door on his way is let through.
    pub fn refuse_destroyed(&mut self, p: &mut Proc, label: &str) {
        self.with_destroyed(p, &None, |g, p, state| {
            let whole = p.label();
            p.branch_false(&whole, |p| g.push_destroyed(p, state));
            p.branch_false(&whole, |p| {
                p.host(hw::SOURCE_OBJ);
                p.host(hw::DUDE_OBJ);
                p.binary("eq");
            });
            p.host(hw::SCRIPT_OVERRIDES);
            p.jump(label);
            p.place(&whole);
        });
    }

    /// Pushes `GetDestroyed` or `GetDestructionStage` of `on`.
    pub fn destruction_value(&mut self, p: &mut Proc, call: &Call, name: &str) {
        let value = p.temp();
        p.push_i(0);
        p.store_local(value);
        let set = name == "GetDestroyed"
            && self.with_destroyed(p, &call.on, |g, p, state| {
                g.push_destroyed(p, state);
                p.store_local(value);
            });
        if !self.damage_known(&call.on) {
            if set {
                self.count(Outcome::Compiled, "");
            } else {
                self.fallback(&format!("{name} of a thing nothing breaks; read as 0"));
            }
            p.fetch_local(value);
            return;
        }
        let taken = p.temp();
        self.with_damage(p, &call.on, |g, p, kept, data| {
            g.read_damage(p, kept, taken);
            if name == "GetDestroyed" {
                p.fetch_local(taken);
                p.push_i(data.destroyed_at());
                p.binary("ge");
                if set {
                    p.fetch_local(value);
                    p.binary("bor");
                }
                p.store_local(value);
                return;
            }
            for (at, stage) in data.reached_at().into_iter().zip(&data.stages) {
                let next = p.label();
                p.branch_false(&next, |p| {
                    p.fetch_local(taken);
                    p.push_i(at);
                    p.binary("ge");
                });
                p.push_i(i32::from(stage.number));
                p.store_local(value);
                p.place(&next);
            }
        });
        p.fetch_local(value);
        self.count(Outcome::Compiled, "");
    }

    /// Once a second on a thing's map: what its stage takes from it, and
    /// when it has reached another stage, that stage's blocks and its
    /// "disable". A stage that caps a blow was arrived at whatever came after
    /// it within the second; of the others, those passed over run nothing.
    pub fn damage_tick(&mut self, p: &mut Proc, blocks: &[Block]) {
        let (Some(data), Some(locals)) = (self.own_destruction(), self.damage) else {
            return;
        };
        let kept = Kept::Own(locals);
        p.call_stmt(OWN_PROC);
        let taken = p.temp();
        p.keep(taken);
        self.read_damage(p, kept, taken);
        let bounds = data.reached_at();
        let hurts = p.label();
        for (i, stage) in data.stages.iter().enumerate().rev() {
            let next = p.label();
            p.branch_false(&next, |p| {
                p.fetch_local(taken);
                p.push_i(bounds[i]);
                p.binary("ge");
            });
            if stage.self_damage > 0 && bounds[i] < data.health {
                let whole = p.label();
                p.fetch_local(taken);
                p.push_i(stage.self_damage);
                p.binary("add");
                p.store_local(taken);
                p.branch_false(&whole, |p| {
                    p.fetch_local(taken);
                    p.push_i(data.health);
                    p.binary("gt");
                });
                p.push_i(data.health);
                p.store_local(taken);
                p.place(&whole);
                self.write_damage(p, kept, taken);
            }
            p.jump(&hurts);
            p.place(&next);
        }
        p.place(&hurts);
        let caps = data.caps();
        for (i, stage) in data.stages.iter().enumerate() {
            let next = p.label();
            p.branch_false(&next, |p| {
                p.fetch_local(taken);
                p.push_i(bounds[i]);
                p.binary("ge");
            });
            let reached = i as i32 + 1;
            p.branch_false(&next, |p| {
                p.push_i(locals.reached as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(reached);
                p.binary("lt");
            });
            if let Some(&beyond) = bounds.get(i + 1)
                && !caps.contains(&bounds[i])
            {
                p.branch_false(&next, |p| {
                    p.fetch_local(taken);
                    p.push_i(beyond);
                    p.binary("lt");
                });
            }
            self.set_local(p, locals.reached, reached);
            self.go_off(p, i, stage);
            let bodies: Vec<Vec<Stmt>> = blocks
                .iter()
                .filter(|b| match b.event {
                    Event::OnDestructionStageChange { stage: of } => {
                        of.is_none_or(|n| n == i32::from(stage.number))
                    }
                    _ => false,
                })
                .map(|b| b.body.clone())
                .collect();
            self.run_blocks(p, &bodies);
            if data.disabled_at().is_some_and(|at| at <= bounds[i]) {
                self.enable(p, &None, false);
            }
            p.place(&next);
        }
    }
}
