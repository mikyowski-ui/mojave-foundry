//! Death by script ([`crate::deaths`]).
//!
//! `kill_critter` on another critter lays the body down and asks for no
//! procedure; the dead person's script stays attached and keeps its turns
//! (SPEC-006 section 3.7) and its timers. `kill_critter` on the running
//! object stops its program for good (SPEC-005 section 3.2). So:
//!
//! - **Killing another** (`kill_named`, `kill_object`): the `_DEAD` flag
//!   and the kill count at once, then the body, then a timer of delay 0 on
//!   the victim. His own program runs the death (`dk_die`): the quick way
//!   is the timer, the sure one his next turn, which finds the mailbox or a
//!   body whose death has not run (`dk_tick`), after a load too.
//! - **Killing oneself** (`doom`): the flag, the count and a mark in the
//!   program's own local. The rest of the block runs; the next tick runs
//!   the death and calls `kill_critter` last. In a fight there is no such
//!   tick: the end of `damage_p_proc` and the start of `combat_p_proc` do it.
//! - **Someone elsewhere**: the flag and the count at once; the `OnDeath`
//!   blocks that need nothing of his own at once too (`dk_f<n>` in the
//!   killer's program); the rest, and the body, where the player next meets
//!   him (the mailbox).
//!
//! `locals::DIED` says a death has run: no second one, whatever asks.
//! Someone placed dead starts with it. Nothing here asks for
//! `damage_p_proc`, prints a combat line or credits the player.

use super::asm::Proc;
use super::generator::{Gen, Section, locals};
use super::runtime::words;
use super::words as hw;
use crate::deaths::{BODY, DONE_FREE, KILLED_AV, NOBODY, is_free};
use crate::ir::{Block, Call, Event, Expr, FormKey, PlacedKind, RefExpr, Stmt};
use crate::lowered::Outcome;
use crate::numbering::derived;

/// The timer of a scripted death: this, plus the killer's number with
/// [`BODY`] when only the timer carries it.
const TIMER: i32 = 0x40_0000;
/// The timer of a scripted shot that hit the person: this, plus the
/// shooter's place in the person's list (`Module::strikers`).
const HIT: i32 = 0x20_0000;
/// The part of the death local that names the killer.
const CODE: i32 = 0xFFFF;

/// Who killed, inside an `OnDeath` block.
#[derive(Debug, Clone)]
pub(crate) enum Killer {
    /// The running person dies: the program's death local, else the
    /// engine's `source_obj`.
    Running,
    /// Another person's block, run at the killer's side: known here.
    Known {
        /// The dead person's base.
        victim: FormKey,
        /// The killer's number.
        code: i32,
    },
}

impl Gen<'_, '_> {
    /// Whether some script can kill the program's actor: it then has the
    /// death local ([`Gen::doom_local`]) and procedures.
    pub(crate) fn declare_death_local(&mut self) {
        self.doom_local = None;
        if let Some(base) = &self.actor
            && self.ctx.module.deaths.victims.contains(base)
        {
            self.doom_local = Some(self.local_count);
            self.local_count += 1;
        }
    }

    /// `kill_critter`'s fall-back animation: lying (the default of 0 would
    /// leave the body standing).
    const LYING: i32 = 48;

    /// Pushes 1 when the critter in `t` is dead.
    fn push_dead(p: &mut Proc, t: u32) {
        p.fetch_local(t);
        p.host(hw::CRITTER_STATE);
        p.push_i(1);
        p.binary("band");
    }

    /// Jumps to `label` when the critter in `t` is dead.
    pub(super) fn when_dead(p: &mut Proc, t: u32, label: &str) {
        p.branch_false(label, |p| {
            Self::push_dead(p, t);
            p.unary("not");
        });
    }

    /// Ends the procedure when the running person is dead.
    pub(super) fn unless_dead(p: &mut Proc) {
        let alive = p.label();
        p.branch_false(&alive, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::CRITTER_STATE);
            p.push_i(1);
            p.binary("band");
        });
        p.ret();
        p.place(&alive);
    }

    /// Jumps to `label` when the running person's death has run.
    pub(super) fn when_died(p: &mut Proc, label: &str) {
        p.branch_false(label, |p| {
            p.push_i(locals::FLAGS as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(locals::DIED);
            p.binary("band");
            p.unary("not");
        });
    }

    /// The killer's number: one some `OnDeath` block asks for, or nobody's.
    fn killer_code(&self, killer: Option<&RefExpr>) -> i32 {
        let deaths = &self.ctx.module.deaths;
        match killer {
            Some(RefExpr::SelfRef) => {
                let own = self.actor.as_ref().and_then(|b| {
                    let actor = self.ctx.module.actors.get(b)?;
                    match actor.placements.as_slice() {
                        [only] => Some(RefExpr::Placed(only.clone())),
                        _ => None,
                    }
                });
                own.map_or(NOBODY, |r| deaths.killer_code(Some(&r)))
            }
            other => deaths.killer_code(other),
        }
    }

    /// `Kill [killer]`: the call's subject dies.
    pub(crate) fn kill(&mut self, p: &mut Proc, call: &Call) {
        let killer = match call.args.first() {
            Some(Expr::Ref(r)) => Some(r.clone()),
            _ => None,
        };
        let code = self.killer_code(killer.as_ref());
        let named = match &call.on {
            Some(RefExpr::Placed(r)) => Some(r.clone()),
            Some(RefExpr::Linked(inner)) => match &**inner {
                RefExpr::Placed(r) => self.linked_target(r),
                _ => None,
            },
            _ => None,
        };
        if matches!(call.on, None | Some(RefExpr::SelfRef)) && self.doom_local.is_some() {
            self.doom(p, code);
        } else if call.on == Some(RefExpr::Player) {
            p.host(hw::DUDE_OBJ);
            p.push_i(0);
            p.host(hw::KILL_CRITTER);
        } else if !named.is_some_and(|r| self.kill_named(p, &r, code)) {
            self.with_object(p, &call.on, |g, p, t| g.kill_object(p, t, code));
        }
        self.count(Outcome::Compiled, "");
    }

    /// Adds 1 to the kill count of `base` (`GetDeadCount`), when kept.
    fn count_death(&mut self, p: &mut Proc, base: &FormKey) {
        if let Some(g) = self.ctx.numbers.global(&derived::dead_count(base)) {
            self.set_global_with(p, g, |gw, p| {
                gw.get_global(p, g);
                p.push_i(1);
                p.binary("add");
            });
        }
    }

    /// Kills a placed person, wherever he is. False when no flag or mailbox
    /// is kept for the reference (no actor of the slice).
    fn kill_named(&mut self, p: &mut Proc, reference: &FormKey, code: i32) -> bool {
        let numbers = self.ctx.numbers;
        let placed = numbers.slots.get(reference).and_then(|s| s.placed.clone());
        let (Some(dead), Some(mailbox), Some(placed)) = (
            numbers.global(&derived::dead(reference)),
            numbers.global(&crate::actor_state::av_global(reference, KILLED_AV)),
            placed,
        ) else {
            return false;
        };
        let Some(base) = placed
            .base
            .clone()
            .filter(|_| placed.kind == PlacedKind::Critter)
        else {
            return false;
        };
        let end = p.label();
        p.branch_false(&end, |p| {
            self.get_global(p, dead);
            p.unary("not");
        });
        let t = p.temp();
        let away = p.label();
        let found = p.label();
        // One who can travel with the player is where the party is.
        if self.ctx.module.deaths.teammates.contains(&base)
            && let Some(pid) = placed.pid
        {
            let absent = p.label();
            p.push_i(pid as i32);
            p.host(words::PARTY_MEMBER_OBJ);
            p.store_local(t);
            p.branch_false(&absent, |p| p.fetch_local(t));
            p.jump(&found);
            p.place(&absent);
        }
        self.slot_object(p, reference);
        p.store_local(t);
        p.branch_false(&away, |p| p.fetch_local(t));
        if !self.copy_places(reference).is_empty() {
            // Only a hidden copy of him is here.
            Self::unless_hidden(p, t, &away);
        }
        p.place(&found);
        if self.program_owns(&placed) && self.doom_local.is_some() {
            let other = p.label();
            p.branch_false(&other, |p| {
                p.fetch_local(t);
                p.host(hw::SELF_OBJ);
                p.binary("eq");
            });
            self.doom(p, code);
            p.jump(&end);
            p.place(&other);
        }
        Self::when_dead(p, t, &end);
        self.set_global(p, dead, 1);
        self.count_death(p, &base);
        self.set_global(p, mailbox, code | BODY);
        Self::end_object(p, t, 0);
        p.jump(&end);
        p.place(&away);
        self.set_global(p, dead, 1);
        self.count_death(p, &base);
        let free = self.free_blocks(&base, code);
        let done = if free.is_empty() { 0 } else { DONE_FREE };
        self.set_global(p, mailbox, code | done);
        if !free.is_empty() {
            let row = (base, code);
            let n = self
                .free_deaths
                .iter()
                .position(|r| *r == row)
                .unwrap_or_else(|| {
                    self.free_deaths.push(row);
                    self.free_deaths.len() - 1
                });
            p.call_stmt(&format!("dk_f{n}"));
        }
        p.place(&end);
        true
    }

    /// Kills the critter in `t`, known only at run time.
    fn kill_object(&mut self, p: &mut Proc, t: u32, code: i32) {
        let end = p.label();
        self.unless_other(p, t, &end, |g, p| g.doom(p, code));
        Self::when_dead(p, t, &end);
        Self::end_object(p, t, code | BODY);
        p.place(&end);
    }

    /// Runs `own` and jumps to `end` when `t` is the running person; kills
    /// the player, for whom no program of ours counts, when it is him.
    fn unless_other(
        &mut self,
        p: &mut Proc,
        t: u32,
        end: &str,
        own: impl FnOnce(&mut Self, &mut Proc),
    ) {
        if self.doom_local.is_some() {
            let other = p.label();
            p.branch_false(&other, |p| {
                p.fetch_local(t);
                p.host(hw::SELF_OBJ);
                p.binary("eq");
            });
            own(self, p);
            p.jump(end);
            p.place(&other);
        }
        let other = p.label();
        p.branch_false(&other, |p| {
            p.fetch_local(t);
            p.host(hw::DUDE_OBJ);
            p.binary("eq");
        });
        p.fetch_local(t);
        p.push_i(0);
        p.host(hw::KILL_CRITTER);
        p.jump(end);
        p.place(&other);
    }

    /// The body of another critter, and the timer that makes its program
    /// run the death: `carried` is what the timer alone can say.
    fn end_object(p: &mut Proc, t: u32, carried: i32) {
        // The engine's own deaths leave the party (SPEC-005, party_remove
        // does nothing for one who is not in it).
        p.fetch_local(t);
        p.host(words::PARTY_REMOVE);
        p.fetch_local(t);
        p.push_i(Self::LYING);
        p.host(hw::KILL_CRITTER);
        // After it: a death drops the object's queued events.
        p.fetch_local(t);
        p.push_i(0);
        p.push_i(TIMER + carried);
        p.host(hw::ADD_TIMER_EVENT);
    }

    /// The running person is to die, once the running block is over.
    fn doom(&mut self, p: &mut Proc, code: i32) {
        let end = p.label();
        p.branch_false(&end, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::CRITTER_STATE);
            p.push_i(1);
            p.binary("band");
            p.unary("not");
        });
        self.doom_now(p, code, &end);
        p.place(&end);
    }

    /// [`Self::doom`] for one who may have no hit points left; jumps to
    /// `end` when he is marked or his death has run.
    fn doom_now(&mut self, p: &mut Proc, code: i32, end: &str) {
        let Some(doom) = self.doom_local else {
            return;
        };
        p.branch_false(end, |p| {
            self.get_local(p, doom);
            p.unary("not");
        });
        Self::when_died(p, end);
        self.set_local(p, doom, code);
        p.call_stmt("dk_mark");
        p.host(hw::SELF_OBJ);
        p.push_i(0);
        p.push_i(TIMER);
        p.host(hw::ADD_TIMER_EVENT);
    }

    /// Takes `amount` hit points (a temporary, in the layer's scale) from
    /// the critter in `t`, and ends one who has none left. Asks for no
    /// `damage_p_proc`: the source's `OnHit` is for hits. `spare`: it may be
    /// a companion, whom it leaves one hit point ([`crate::companions`]).
    pub(crate) fn take_health(&mut self, p: &mut Proc, t: u32, amount: u32, spare: bool) {
        let end = p.label();
        Self::when_dead(p, t, &end);
        if spare {
            self.leave_one(p, t, amount);
        }
        p.fetch_local(t);
        p.push_i(0);
        p.fetch_local(amount);
        p.binary("sub");
        p.host_stmt(hw::CRITTER_HEAL);
        p.branch_false(&end, |p| Self::push_dead(p, t));
        let own = end.clone();
        self.unless_other(p, t, &end, |g, p| g.doom_now(p, NOBODY, &own));
        Self::end_object(p, t, NOBODY | BODY);
        p.place(&end);
    }

    /// The `OnDeath` blocks of `base` that need nothing of his own and run
    /// for the killer `code`.
    fn free_blocks(&self, base: &FormKey, code: i32) -> Vec<Vec<Stmt>> {
        let module = self.ctx.module;
        module
            .actors
            .get(base)
            .and_then(|a| a.script.as_ref())
            .and_then(|s| module.scripts.get(s))
            .map(|s| s.blocks.as_slice())
            .unwrap_or_default()
            .iter()
            .filter(|b| is_free(&b.body))
            .filter(|b| match &b.event {
                Event::OnDeath { killer: None } => true,
                Event::OnDeath { killer: Some(k) } => {
                    let asked = module.deaths.killer_code(Some(k));
                    asked != NOBODY && asked == code
                }
                _ => false,
            })
            .map(|b| b.body.clone())
            .collect()
    }

    /// The blocks other people's deaths run here ([`Self::kill_named`]);
    /// a block may kill again.
    pub(crate) fn free_death_procs(&mut self) {
        let mut n = 0;
        while let Some((victim, code)) = self.free_deaths.get(n).cloned() {
            let bodies = self.free_blocks(&victim, code);
            let mut p = Proc::new(&format!("dk_f{n}"));
            self.scope.temps.clear();
            self.scope.killer = Some(Killer::Known { victim, code });
            self.run_blocks(&mut p, &bodies);
            self.scope.killer = None;
            self.asm.add(p);
            n += 1;
        }
    }

    /// Runs the `OnDeath` blocks the killer allows. Those already run at
    /// the killer's side are left out.
    pub(crate) fn death_blocks(&mut self, p: &mut Proc, blocks: &[Block]) {
        self.scope.killer = Some(Killer::Running);
        for block in blocks {
            let Event::OnDeath { killer } = &block.event else {
                continue;
            };
            let mark = p.mark();
            let skip = p.label();
            if let (Some(doom), true) = (self.doom_local, is_free(&block.body)) {
                p.branch_false(&skip, |p| {
                    self.get_local(p, doom);
                    p.push_i(DONE_FREE);
                    p.binary("band");
                    p.unary("not");
                });
            }
            if let Some(killer) = killer {
                let t = p.temp();
                self.push_killer_is(p, killer);
                p.store_local(t);
                p.branch_false(&skip, |p| p.fetch_local(t));
            }
            self.run_blocks(p, std::slice::from_ref(&block.body));
            p.place(&skip);
            p.release(mark);
        }
        self.scope.killer = None;
    }

    /// Runs the `OnHit` blocks: one that names who hits runs for him only.
    pub(crate) fn hit_blocks(&mut self, p: &mut Proc, blocks: &[Block]) {
        for block in blocks {
            let Event::OnHit { by } = &block.event else {
                continue;
            };
            let mark = p.mark();
            let skip = p.label();
            if let Some(by) = by {
                let t = p.temp();
                self.push_source_is(p, by);
                p.store_local(t);
                p.branch_false(&skip, |p| p.fetch_local(t));
            }
            self.run_blocks(p, std::slice::from_ref(&block.body));
            p.place(&skip);
            p.release(mark);
        }
    }

    /// Pushes 1 when the engine's source object is `who`; nobody (0) is no
    /// one.
    fn push_source_is(&mut self, p: &mut Proc, who: &RefExpr) {
        let t = p.temp();
        self.object(p, who);
        p.store_local(t);
        self.nonzero_or(p, t, |g, p| {
            match g.scope.action_mover {
                Some(shooter) => p.fetch_local(shooter),
                None => p.host(hw::SOURCE_OBJ),
            }
            p.fetch_local(t);
            p.binary("eq");
        });
    }

    /// Pushes 1 when `who` killed the person whose `OnDeath` block runs.
    fn push_killer_is(&mut self, p: &mut Proc, who: &RefExpr) {
        let asked = self.killer_code(Some(who));
        let Some(doom) = self.doom_local else {
            self.push_source_is(p, who);
            return;
        };
        let t = p.temp();
        let engine = p.label();
        let end = p.label();
        p.branch_false(&engine, |p| self.get_local(p, doom));
        if asked == NOBODY {
            p.push_i(0);
        } else {
            self.get_local(p, doom);
            p.push_i(CODE);
            p.binary("band");
            p.push_i(asked);
            p.binary("eq");
        }
        p.store_local(t);
        p.jump(&end);
        p.place(&engine);
        self.push_source_is(p, who);
        p.store_local(t);
        p.place(&end);
        p.fetch_local(t);
    }

    /// `IsKiller who`, inside an `OnDeath` block of the dead person.
    pub(crate) fn is_killer(&mut self, p: &mut Proc, call: &Call) {
        let who = match call.args.first() {
            Some(Expr::Ref(r)) => r.clone(),
            _ => {
                self.fallback("IsKiller of no reference; read as 0");
                p.push_i(0);
                return;
            }
        };
        let base = match &self.scope.killer {
            Some(Killer::Running) => self.actor.clone(),
            Some(Killer::Known { victim, .. }) => Some(victim.clone()),
            None => None,
        };
        let of_him = match &call.on {
            None | Some(RefExpr::SelfRef) => base.is_some(),
            Some(RefExpr::Placed(r)) => {
                base.is_some()
                    && self
                        .ctx
                        .numbers
                        .slots
                        .get(r)
                        .and_then(|s| s.placed.as_ref())
                        .is_some_and(|o| o.base == base)
            }
            _ => false,
        };
        match (&self.scope.killer, of_him) {
            (Some(Killer::Running), true) => self.push_killer_is(p, &who),
            (Some(Killer::Known { code, .. }), true) => {
                let code = *code;
                let asked = self.killer_code(Some(&who));
                p.push_i(i32::from(asked != NOBODY && asked == code));
            }
            _ => {
                self.fallback("IsKiller outside the dead person's OnDeath block; read as 0");
                p.push_i(0);
                return;
            }
        }
        self.count(Outcome::Compiled, "");
    }

    /// One placed dead has no death to run (`start`, once).
    pub(crate) fn dead_from_the_start(&mut self, p: &mut Proc) {
        if self.doom_local.is_none() {
            return;
        }
        let alive = p.label();
        p.branch_false(&alive, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::CRITTER_STATE);
            p.push_i(1);
            p.binary("band");
        });
        self.flag_bit(p, locals::DIED, true);
        p.place(&alive);
    }

    /// A scripted shot of shooter `n` hits the person in `t`: a timer has
    /// his own program run his `OnHit` blocks.
    pub(super) fn send_hit(p: &mut Proc, t: u32, n: i32) {
        p.fetch_local(t);
        p.push_i(0);
        p.push_i(HIT + n);
        p.host(hw::ADD_TIMER_EVENT);
    }

    /// Who hits the running person in scripted shots, by number.
    fn strikers(&self) -> Vec<FormKey> {
        let own = self.own_references();
        let mut lists = self.ctx.module.strikers.iter();
        lists
            .find(|(person, _)| own.contains(person))
            .map(|(_, by)| by.clone())
            .unwrap_or_default()
    }

    /// `timed_event_p_proc` of a person whom scripted shots hit or scripts
    /// kill, or who is made by one and is told a number. A `body` takes no
    /// shot and dies no more.
    pub(super) fn person_timer(&mut self, blocks: &[Block], body: bool) {
        let strikers = if body { Vec::new() } else { self.strikers() };
        let dies = !body && self.doom_local.is_some();
        if strikers.is_empty() && !dies && self.made_numbers().is_empty() {
            return;
        }
        let mut p = Proc::new("timed_event_p_proc");
        self.scope.temps.clear();
        self.told_a_number(&mut p);
        if !strikers.is_empty() {
            self.shot_hits(&mut p, blocks, &strikers);
        }
        if dies {
            self.death_timer(&mut p);
        }
        self.asm.add(p);
    }

    /// The hit of a scripted shot: the `OnHit` blocks, the shooter being who
    /// acts.
    fn shot_hits(&mut self, p: &mut Proc, blocks: &[Block], strikers: &[FormKey]) {
        let other = p.label();
        p.branch_false(&other, |p| {
            p.host(hw::FIXED_PARAM);
            p.push_i(HIT);
            p.binary("ge");
            p.host(hw::FIXED_PARAM);
            p.push_i(TIMER);
            p.binary("lt");
            p.binary("and");
        });
        Self::unless_dead(p);
        let by = p.temp();
        p.push_i(0);
        p.store_local(by);
        for (n, shooter) in strikers.iter().enumerate() {
            let next = p.label();
            p.branch_false(&next, |p| {
                p.host(hw::FIXED_PARAM);
                p.push_i(HIT + n as i32);
                p.binary("eq");
            });
            self.slot_object(p, shooter);
            p.store_local(by);
            p.place(&next);
        }
        let mover = self.scope.action_mover.replace(by);
        self.hit_blocks(p, blocks);
        self.scope.action_mover = mover;
        self.die_if_doomed(p);
        p.ret();
        p.place(&other);
    }

    /// `if doomed: dk_die`, at the end of a hit: in a fight no tick comes.
    pub(crate) fn die_if_doomed(&mut self, p: &mut Proc) {
        let Some(doom) = self.doom_local else {
            return;
        };
        let end = p.label();
        p.branch_false(&end, |p| self.get_local(p, doom));
        p.call_stmt("dk_die");
        p.place(&end);
    }

    /// The death procedures of a person some script can kill: `dk_mark`
    /// (the flag and the count, `mark`), `dk_die`, `dk_tick` and the timer.
    pub(crate) fn death_procs(
        &mut self,
        blocks: &[Block],
        mark: impl FnOnce(&mut Self, &mut Proc),
    ) {
        let Some(doom) = self.doom_local else {
            return;
        };
        let mut p = Proc::new("dk_mark");
        self.scope.temps.clear();
        mark(self, &mut p);
        self.asm.add(p);

        let mut p = Proc::new("dk_die");
        self.scope.temps.clear();
        let end = p.label();
        Self::when_died(&mut p, &end);
        self.flag_bit(&mut p, locals::DIED, true);
        self.death_blocks(&mut p, blocks);
        p.host(hw::SELF_OBJ);
        p.host(words::PARTY_REMOVE);
        p.branch_false(&end, |p| {
            self.get_local(p, doom);
            p.push_i(BODY);
            p.binary("band");
            p.unary("not");
        });
        // Last: it stops the program.
        p.host(hw::SELF_OBJ);
        p.push_i(Self::LYING);
        p.host(hw::KILL_CRITTER);
        p.place(&end);
        self.asm.add(p);

        let mut p = Proc::new("dk_tick");
        self.scope.temps.clear();
        let end = p.label();
        Self::when_died(&mut p, &end);
        if self.state_known(&None, KILLED_AV) {
            // One for all of them: the number of people adds none.
            let v = p.temp();
            self.with_state(
                &mut p,
                &None,
                KILLED_AV,
                |g, p, index| {
                    let next = p.label();
                    g.get_global(p, index);
                    p.store_local(v);
                    p.branch_false(&next, |p| p.fetch_local(v));
                    // One instance runs it: the one that lay down here, or
                    // else the one his day shows here. The presence rule
                    // has hidden every other copy.
                    g.unless_here(p, &next);
                    g.set_global(p, index, 0);
                    g.set_local_with(p, doom, |_, p| p.fetch_local(v));
                    p.place(&next);
                },
                |_, _| {},
            );
        }
        // A body with no word of who killed him: the timer that knew was
        // lost (the player left the map at that moment).
        let known = p.label();
        p.branch_false(&known, |p| {
            self.get_local(p, doom);
            p.unary("not");
        });
        p.branch_false(&known, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::CRITTER_STATE);
            p.push_i(1);
            p.binary("band");
        });
        self.set_local(&mut p, doom, NOBODY | BODY);
        p.call_stmt("dk_mark");
        p.place(&known);
        self.die_if_doomed(&mut p);
        p.place(&end);
        self.asm.add(p);

        self.count_in(Section::Scripts, Outcome::Compiled, "death by script");
    }

    /// The timer of a scripted death.
    fn death_timer(&mut self, p: &mut Proc) {
        let Some(doom) = self.doom_local else {
            return;
        };
        let end = p.label();
        p.branch_false(&end, |p| {
            p.host(hw::FIXED_PARAM);
            p.push_i(TIMER);
            p.binary("ge");
        });
        let marked = p.label();
        p.branch_false(&marked, |p| {
            p.host(hw::FIXED_PARAM);
            p.push_i(TIMER);
            p.binary("gt");
        });
        p.branch_false(&marked, |p| {
            self.get_local(p, doom);
            p.unary("not");
        });
        Self::when_died(p, &marked);
        self.set_local_with(p, doom, |_, p| {
            p.host(hw::FIXED_PARAM);
            p.push_i(TIMER);
            p.binary("sub");
        });
        p.call_stmt("dk_mark");
        p.place(&marked);
        p.call_stmt("dk_tick");
        p.place(&end);
    }
}
