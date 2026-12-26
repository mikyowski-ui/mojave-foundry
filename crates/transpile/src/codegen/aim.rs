//! The program `mzzzzaim` (contracts 14.166, [`crate::aim`]): one procedure
//! on `HOOK_TOHIT` (SPEC-024b 6.8). Argument 6 tells the two questions
//! apart: 1 counts the distance, 0 does not. Argument 5 is the attack type:
//! 0 and 1 are the left hand's, 2 and 3 the right hand's, then punch and kick.

use super::asm::Proc;
use super::generator::{Gen, Section};
use super::runtime::words::CRITTER_INVEN_OBJ;
use super::words::{self as hw};
use crate::aim::{self, CAP, CHANCE, PER_STRENGTH, PLAYER_GETS_BACK, STAND, TURRETS_GET_BACK};

/// The hand people other than the player hold a weapon in.
const RIGHT_HAND: i32 = 1;
/// The other one: the player fights with either.
const LEFT_HAND: i32 = 2;
/// The first attack type of the right hand, and the first of no hand.
const RIGHT: i32 = 2;
const PUNCH: i32 = 4;

/// Weapon PIDs that ask the same strength: first, last, strength.
type Run = (u32, u32, i32);

/// The runs of neighbouring PIDs with one strength, in PID order.
fn runs(strengths: impl IntoIterator<Item = (u32, i32)>) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    for (pid, strength) in strengths {
        match runs.last_mut() {
            Some((_, last, same)) if pid == *last + 1 && strength == *same => *last = pid,
            _ => runs.push((pid, pid, strength)),
        }
    }
    runs
}

/// Stores the strength the PID in `pid` asks in `asked`, by halves. A PID
/// that is not in `runs` leaves `asked` as it is.
fn find(p: &mut Proc, runs: &[Run], pid: u32, asked: u32) {
    match runs {
        [] => {}
        [(first, last, strength)] => {
            let none = p.label();
            for (bound, word) in [(first, "ge"), (last, "le")] {
                p.branch_false(&none, |p| {
                    p.fetch_local(pid);
                    p.push_i(*bound as i32);
                    p.binary(word);
                });
            }
            p.push_i(*strength);
            p.store_local(asked);
            p.place(&none);
        }
        _ => {
            let (low, high) = runs.split_at(runs.len() / 2);
            let (upper, end) = (p.label(), p.label());
            p.branch_false(&upper, |p| {
                p.fetch_local(pid);
                p.push_i(high[0].0 as i32);
                p.binary("lt");
            });
            find(p, low, pid, asked);
            p.jump(&end);
            p.place(&upper);
            find(p, high, pid, asked);
            p.place(&end);
        }
    }
}

impl Gen<'_, '_> {
    /// Does `then` when the critter in `who` has one of `pids`.
    fn when_one_of(p: &mut Proc, pids: &[u32], who: u32, then: impl FnOnce(&mut Proc)) {
        if pids.is_empty() {
            return;
        }
        let (pid, other) = (p.temp(), p.label());
        p.fetch_local(who);
        p.host(hw::OBJ_PID);
        p.store_local(pid);
        Self::unless_one_of(p, pids, pid, &other);
        then(p);
        p.place(&other);
    }

    /// The program's procedures.
    pub fn aim_program(&mut self) {
        self.scope.has_self = false;
        self.scope.owner = "who shoots".to_owned();
        self.scope.section = Some(Section::Scripts);
        self.local_count = 0;
        let runs = runs(self.ctx.facts.strengths.iter().map(|(p, s)| (*p, *s)));
        let cowards = aim::cowards(self.ctx.module, &self.ctx.facts.placement.objects);
        let turrets = aim::turrets(self.ctx.module, &self.ctx.facts.placement.objects);
        self.asm.add(Proc::new("start"));

        let mut proc = Proc::new(CHANCE);
        let p = &mut proc;
        self.scope.temps.clear();
        let end = p.label();
        let who = Self::argument(p, 1);
        let chance = Self::argument(p, 0);
        let counts_distance = Self::argument(p, 6);
        let (hand, back) = (p.temp(), p.temp());
        let (near, others, heavy) = (p.label(), p.label(), p.label());
        p.branch_false(&others, |p| {
            p.fetch_local(who);
            p.host(hw::DUDE_OBJ);
            p.binary("eq");
        });
        // The player: only the chance that is shown and rolled, and only for
        // the hand he attacks with. The other question is the AI's.
        p.branch_false(&end, |p| p.fetch_local(counts_distance));
        let attack = Self::argument(p, 5);
        p.branch_false(&end, |p| {
            p.fetch_local(attack);
            p.push_i(PUNCH);
            p.binary("lt");
        });
        p.push_i(PLAYER_GETS_BACK);
        p.store_local(back);
        p.push_i(LEFT_HAND);
        p.store_local(hand);
        p.branch_false(&heavy, |p| {
            p.fetch_local(attack);
            p.push_i(RIGHT);
            p.binary("ge");
        });
        p.push_i(RIGHT_HAND);
        p.store_local(hand);
        p.jump(&heavy);

        p.place(&others);
        p.branch_false(&near, |p| p.fetch_local(counts_distance));
        p.push_i(RIGHT_HAND);
        p.store_local(hand);
        p.push_i(PER_STRENGTH);
        p.store_local(back);
        Self::when_one_of(p, &turrets, who, |p| {
            p.push_i(TURRETS_GET_BACK);
            p.store_local(back);
        });

        // The chance that is rolled, without the penalty for strength or
        // with a part of it.
        p.place(&heavy);
        let (weapon, asked, short) = (p.temp(), p.temp(), p.temp());
        p.fetch_local(who);
        p.fetch_local(hand);
        p.host(CRITTER_INVEN_OBJ);
        p.store_local(weapon);
        p.branch_false(&end, |p| p.fetch_local(weapon));
        p.fetch_local(weapon);
        p.host(hw::OBJ_PID);
        p.store_local(weapon);
        p.push_i(0);
        p.store_local(asked);
        find(p, &runs, weapon, asked);
        p.fetch_local(asked);
        p.fetch_local(who);
        p.push_i(0);
        p.host(hw::GET_CRITTER_STAT);
        p.binary("sub");
        p.store_local(short);
        p.branch_false(&end, |p| {
            p.fetch_local(short);
            p.push_i(0);
            p.binary("gt");
        });
        // Only ever added, so capping again gives the engine's own number.
        p.fetch_local(chance);
        p.fetch_local(short);
        p.fetch_local(back);
        p.binary("mul");
        p.binary("add");
        p.store_local(chance);
        let fits = p.label();
        p.branch_false(&fits, |p| {
            p.fetch_local(chance);
            p.push_i(CAP);
            p.binary("gt");
        });
        p.push_i(CAP);
        p.store_local(chance);
        p.place(&fits);
        p.push_i(0);
        p.fetch_local(chance);
        p.host_stmt(hw::MOD_SET_HOOK_RETURN);
        p.jump(&end);

        // Whether to run: not because the chance is low.
        p.place(&near);
        p.branch_false(&end, |p| {
            p.fetch_local(chance);
            p.push_i(STAND);
            p.binary("lt");
        });
        Self::when_one_of(p, &cowards, who, |p| p.jump(&end));
        p.push_i(0);
        p.push_i(STAND);
        p.host_stmt(hw::MOD_SET_HOOK_RETURN);
        p.place(&end);
        self.asm.add(proc);
    }
}
