//! Rounds from town to town in an actor's program (`crate::patrol_rounds`,
//! contracts 14.182).
//!
//! - [`Gen::round_step`], at map entry, before the presence move is
//!   applied: the clock says at which post the person is, and the move puts
//!   him there, on this map or another.
//! - [`Gen::stock_step`]: he has one stock, whichever of his copies the
//!   player trades with. After a talk it is counted into globals, and the
//!   copy met next is given what differs.
//! - [`Gen::keeps_post`]: with the player on that map he stands there. The
//!   post changes with the next map entry only.

use super::asm::Proc;
use super::generator::{Gen, locals};
use super::packages::Judged;
use super::words::{self as hw};
use crate::ir::{FormKey, Round, RoundWalker, RunSlot};
use crate::package_bus::{at, presence_global, stock, stock_global};

/// Gives a merchant's shown instance the goods the count says.
const SET_STOCK: &str = "stock_set";

impl Gen<'_, '_> {
    /// The slot number of a walker when the actor has several placed
    /// references; `None` when nobody of the program is this one.
    fn round_slot(&self, walker: &RoundWalker) -> Option<Option<u32>> {
        self.copied_runs()
            .into_iter()
            .find(|run| run.presence.reference == walker.reference)
            .map(|run| run.slot)
    }

    /// Jumps to `label` unless the running instance has this slot number.
    fn unless_slot(p: &mut Proc, slot: Option<u32>, label: &str) {
        if let Some(k) = slot {
            p.branch_false(label, |p| {
                p.push_i(locals::SLOT as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(k as i32);
                p.binary("eq");
            });
        }
    }

    /// Where the clock has the person by now (module notes). Nothing for an
    /// actor without a round.
    pub(crate) fn round_step(&mut self, p: &mut Proc) {
        let slots = self.run_slots();
        if slots.iter().all(|s| s.round.is_none()) {
            return;
        }
        let end = p.label();
        let selected = self.judged_slot(p, Judged::Entering);
        for (i, slot) in slots.iter().enumerate() {
            let Some(round) = &slot.round else { continue };
            for walker in &round.walkers {
                let Some(number) = self.round_slot(walker) else {
                    continue;
                };
                let Some(move_to) = self.ctx.numbers.global(&presence_global(&walker.reference))
                else {
                    continue;
                };
                let mark = p.mark();
                let all = p.mark_all();
                let next = p.label();
                Self::unless_slot(p, number, &next);
                p.branch_false(&next, |p| {
                    p.fetch_local(selected);
                    p.push_i(i as i32 + 1);
                    p.binary("eq");
                });
                let dead = crate::numbering::derived::dead(&walker.reference);
                if let Some(dead) = self.ctx.numbers.global(&dead) {
                    p.branch_false(&end, |p| {
                        self.get_global(p, dead);
                        p.unary("not");
                    });
                }
                self.post_by_clock(p, round, walker, move_to, &end);
                p.jump(&end);
                p.place(&next);
                p.release(mark);
                self.free_alternative(p, all);
            }
        }
        p.place(&end);
    }

    fn post_by_clock(
        &mut self,
        p: &mut Proc,
        round: &Round,
        walker: &RoundWalker,
        move_to: u32,
        end: &str,
    ) {
        let Some(&whole) = round.until.last() else {
            return;
        };
        let now = p.temp();
        p.host(hw::GAME_TIME);
        p.push_i(whole as i32);
        p.binary("mod");
        p.push_i(walker.from as i32);
        p.binary("add");
        p.push_i(whole as i32);
        p.binary("mod");
        p.store_local(now);
        for (until, (map, hex)) in round.until.iter().zip(&walker.posts) {
            // Every map of a round has a number: its people stand there.
            let Some(number) = self.ctx.numbers.map_number(map) else {
                continue;
            };
            let later = p.label();
            p.branch_false(&later, |p| {
                p.fetch_local(now);
                p.push_i(*until as i32);
                p.binary("lt");
            });
            // There already: he keeps the place he has.
            p.branch_false(end, |p| {
                self.get_global(p, move_to);
                p.push_i(at::MAP_UNIT);
                p.binary("div");
                p.push_i(number as i32);
                p.binary("ne");
            });
            self.set_global(p, move_to, at::pack(number, hex.hex, hex.elevation));
            p.jump(end);
            p.place(&later);
        }
    }

    /// Whether a placed person goes such a round.
    pub(super) fn goes_round(&self, reference: &FormKey) -> bool {
        self.ctx.module.runs.values().any(|run| {
            let rounds = run.slots.iter().filter_map(|s| s.round.as_ref());
            rounds
                .flat_map(|r| &r.walkers)
                .any(|w| w.reference == *reference)
        })
    }

    /// Whoever goes the round of this slot stands at his post: jumps to
    /// `done`. True when that is everybody of the program: the slot then has
    /// no other behaviour.
    pub(super) fn keeps_post(&mut self, p: &mut Proc, slot: &RunSlot, done: &str) -> bool {
        let Some(round) = &slot.round else {
            return false;
        };
        for walker in &round.walkers {
            match self.round_slot(walker) {
                Some(None) => return true,
                Some(number) => {
                    let other = p.label();
                    Self::unless_slot(p, number, &other);
                    p.jump(done);
                    p.place(&other);
                }
                None => {}
            }
        }
        false
    }

    /// The walkers of the program with goods: their slot, how their stock
    /// stands, and each kind's PID and global.
    #[allow(clippy::type_complexity)]
    fn stocks(&self) -> Vec<(Option<u32>, u32, Vec<(u32, u32)>)> {
        let numbers = self.ctx.numbers;
        let slots = self.run_slots();
        let rounds = slots.iter().filter_map(|s| s.round.as_ref());
        rounds
            .flat_map(|r| &r.walkers)
            .filter(|w| !w.goods.is_empty())
            .filter_map(|w| {
                let kinds = w.goods.iter().enumerate();
                let kinds = kinds.map(|(i, pid)| {
                    Some((*pid, numbers.global(&stock_global(&w.reference, i + 1))?))
                });
                Some((
                    self.round_slot(w)?,
                    numbers.global(&stock_global(&w.reference, 0))?,
                    kinds.collect::<Option<Vec<_>>>()?,
                ))
            })
            .collect()
    }

    /// The procedure [`SET_STOCK`], for a merchant with a stock.
    pub(crate) fn stock_procedure(&mut self) {
        if self.stocks().is_empty() {
            return;
        }
        let mut p = Proc::new(SET_STOCK);
        self.scope.temps.clear();
        self.stock_step(&mut p, true);
        self.asm.add(p);
    }

    /// The first tick after an entry, once it is known who is shown: the
    /// instance is given what the count says. Not at the entry itself: while
    /// a saved map loads the engine makes no object (SPEC-005 `0x80B7`).
    pub(crate) fn stock_entered(&self, p: &mut Proc) {
        if !self.stocks().is_empty() {
            p.call_stmt(SET_STOCK);
        }
    }

    /// In `talk_p_proc`: whatever the talk does to the goods is to be
    /// counted. A talk before the first tick has the goods set first.
    pub(crate) fn stock_traded(&mut self, p: &mut Proc) {
        let stocks = self.stocks();
        if !stocks.is_empty() {
            let later = p.label();
            Self::unless_flag(p, locals::ENTERED, true, &later);
            p.call_stmt(SET_STOCK);
            p.place(&later);
        }
        for (slot, state, _) in stocks {
            let other = p.label();
            Self::unless_slot(p, slot, &other);
            self.set_global(p, state, stock::TRADED);
            p.place(&other);
        }
    }

    /// One stock for all copies. `entering`: the shown instance is given what
    /// the count says ([`Gen::stock_entered`]); else, each tick, a talk that
    /// is over has the goods counted.
    pub(crate) fn stock_step(&mut self, p: &mut Proc, entering: bool) {
        for (slot, state, kinds) in self.stocks() {
            let mark = p.mark();
            let end = p.label();
            Self::unless_slot(p, slot, &end);
            Self::unless_flag(p, locals::HERE, true, &end);
            p.branch_false(&end, |p| {
                self.get_global(p, state);
                p.push_i(match entering {
                    true => stock::COUNTED,
                    false => stock::TRADED,
                });
                p.binary("eq");
            });
            let carried = |p: &mut Proc, pid: u32| {
                p.host(hw::SELF_OBJ);
                p.push_i(pid as i32);
                p.host(hw::OBJ_IS_CARRYING_OBJ_PID);
            };
            if !entering {
                for (pid, count) in &kinds {
                    self.set_global_with(p, *count, |_, p| carried(p, *pid));
                }
                self.set_global(p, state, stock::COUNTED);
                p.place(&end);
                p.release(mark);
                continue;
            }
            let (more, item) = (p.temp(), p.temp());
            for (pid, count) in &kinds {
                self.get_global(p, *count);
                carried(p, *pid);
                p.binary("sub");
                p.store_local(more);
                let enough = p.label();
                p.branch_false(&enough, |p| {
                    p.fetch_local(more);
                    p.push_i(0);
                    p.binary("gt");
                });
                p.push_i(*pid as i32);
                p.push_i(0);
                p.push_i(0);
                p.push_i(-1);
                p.host(hw::CREATE_OBJECT_SID);
                p.store_local(item);
                p.host(hw::SELF_OBJ);
                p.fetch_local(item);
                p.fetch_local(more);
                p.host_stmt(hw::ADD_MULT_OBJS_TO_INVEN);
                p.place(&enough);
                let done = p.label();
                p.branch_false(&done, |p| {
                    p.fetch_local(more);
                    p.push_i(0);
                    p.binary("lt");
                });
                p.host(hw::SELF_OBJ);
                p.push_i(*pid as i32);
                p.host(hw::OBJ_CARRYING_PID_OBJ);
                p.store_local(item);
                p.host(hw::SELF_OBJ);
                p.fetch_local(item);
                p.push_i(0);
                p.fetch_local(more);
                p.binary("sub");
                p.host_stmt(hw::RM_MULT_OBJS_FROM_INVEN);
                p.fetch_local(item);
                p.host(hw::DESTROY_OBJECT);
                p.place(&done);
            }
            p.place(&end);
            p.release(mark);
        }
    }
}
