//! The program `mzzzhold` (contracts 14.122, [`crate::immobile`]): holds
//! the creatures that cannot move where they stand while they fight.
//!
//! - `turn`, on `HOOK_COMBATTURN`, opens whatever is still shut, at every
//!   event (a turn's start and end, the fight's end); then, at the start of
//!   an immobile creature's turn, it shuts the six hexes around it. A hex
//!   where somebody or something stands keeps its first occupant for the
//!   engine's rays and routes, so a wall still stops a shot and an enemy
//!   beside the creature is still struck.
//! - `map_enter_p_proc` opens what is left over on the map entered.
//! - `hit`, on `HOOK_COMBATDAMAGE`, takes the push out of a hit on one.
//!
//! What is shut is written down first ([`crate::immobile::shut_global`]).

use super::asm::Proc;
use super::generator::{Gen, Section};
use super::words::{self as hw};
use crate::immobile::{self, BLOCKER, HEXES, HIT, MAP_HEXES, TURN};
use crate::lowered::Outcome;

/// The procedure that opens what is shut on the current map.
const OPEN: &str = "open";

/// Pushes the hex beside the one `from` pushes.
fn beside(p: &mut Proc, from: impl FnOnce(&mut Proc), side: i32) {
    from(p);
    p.push_i(side);
    p.push_i(1);
    p.host(hw::TILE_NUM_IN_DIRECTION);
}

/// Shuts the hex in a temporary, when that is a hex and not the creature's
/// own, `at` (a step off the grid's edge gives no hex or the same one).
fn shut(p: &mut Proc, hex: u32, at: u32, elevation: u32) {
    let off = p.label();
    p.branch_false(&off, |p| {
        p.fetch_local(hex);
        p.push_i(0);
        p.binary("gt");
    });
    p.branch_false(&off, |p| {
        p.fetch_local(hex);
        p.fetch_local(at);
        p.binary("ne");
    });
    p.push_i(BLOCKER as i32);
    p.fetch_local(hex);
    p.fetch_local(elevation);
    p.push_i(-1);
    p.host_stmt(hw::CREATE_OBJECT_SID);
    p.place(&off);
}

/// Takes the program's thing off the hex in a temporary.
fn open(p: &mut Proc, hex: u32, elevation: u32, found: u32) {
    p.fetch_local(hex);
    p.fetch_local(elevation);
    p.push_i(BLOCKER as i32);
    p.host(hw::TILE_CONTAINS_PID_OBJ);
    p.store_local(found);
    let none = p.label();
    p.branch_false(&none, |p| p.fetch_local(found));
    p.fetch_local(found);
    p.host(hw::DESTROY_OBJECT);
    p.place(&none);
}

impl Gen<'_, '_> {
    /// Jumps to `other` unless the PID in `pid` is one of `pids` (sorted).
    pub(super) fn unless_one_of(p: &mut Proc, pids: &[u32], pid: u32, other: &str) {
        let one = p.label();
        for run in runs(pids) {
            let next = p.label();
            if run.0 == run.1 {
                p.branch_false(&next, |p| {
                    p.fetch_local(pid);
                    p.push_i(run.0 as i32);
                    p.binary("eq");
                });
            } else {
                p.branch_false(&next, |p| {
                    p.fetch_local(pid);
                    p.push_i(run.0 as i32);
                    p.binary("ge");
                });
                p.branch_false(&next, |p| {
                    p.fetch_local(pid);
                    p.push_i(run.1 as i32);
                    p.binary("le");
                });
            }
            p.jump(&one);
            p.place(&next);
        }
        p.jump(other);
        p.place(&one);
    }

    /// The program's procedures.
    pub fn hold_program(&mut self) {
        self.scope.has_self = false;
        self.scope.owner = "immobile creatures".to_owned();
        self.scope.section = Some(Section::Scripts);
        self.local_count = 0;
        let objects = &self.ctx.facts.placement.objects;
        let pids = immobile::pids(self.ctx.module, objects);
        let doors = immobile::beside_doors(self.ctx.module, objects);
        let Some(g) = self.ctx.numbers.global(&immobile::shut_global()) else {
            return;
        };
        self.asm.add(Proc::new("start"));

        let mut turn = Proc::new(TURN);
        let p = &mut turn;
        let end = p.label();
        p.call_stmt(OPEN);
        p.branch_false(&end, |p| {
            p.push_i(0);
            p.host(hw::MOD_GET_HOOK_ARG);
            p.push_i(1);
            p.binary("eq");
        });
        let (who, pid) = (p.temp(), p.temp());
        p.push_i(1);
        p.host(hw::MOD_GET_HOOK_ARG);
        p.store_local(who);
        p.branch_false(&end, |p| p.fetch_local(who));
        p.fetch_local(who);
        p.host(hw::OBJ_PID);
        p.store_local(pid);
        Self::unless_one_of(p, &pids, pid, &end);
        // Hexes still shut on another map are not forgotten for these.
        p.branch_false(&end, |p| {
            p.push_i(g as i32);
            p.host(hw::GLOBAL_VAR);
            p.push_i(0);
            p.binary("eq");
        });
        let (at, elevation, hex) = (p.temp(), p.temp(), p.temp());
        p.fetch_local(who);
        p.host(hw::TILE_NUM);
        p.store_local(at);
        p.fetch_local(who);
        p.host(hw::ELEVATION);
        p.store_local(elevation);
        p.branch_false(&end, |p| {
            p.fetch_local(at);
            p.push_i(0);
            p.binary("gt");
        });
        let place = p.temp();
        p.host(hw::CUR_MAP_INDEX);
        p.push_i(MAP_HEXES);
        p.binary("mul");
        p.fetch_local(elevation);
        p.push_i(HEXES);
        p.binary("mul");
        p.binary("add");
        p.fetch_local(at);
        p.binary("add");
        p.push_i(1);
        p.binary("add");
        p.store_local(place);
        p.push_i(g as i32);
        p.fetch_local(place);
        p.host(hw::SET_GLOBAL_VAR);
        for side in 0..6 {
            beside(p, |p| p.fetch_local(at), side);
            p.store_local(hex);
            shut(p, hex, at, elevation);
        }
        for door in &doors {
            let here = door.map as i32 * MAP_HEXES
                + i32::from(door.elevation) * HEXES
                + door.hex as i32
                + 1;
            let next = p.label();
            p.branch_false(&next, |p| {
                p.fetch_local(place);
                p.push_i(here);
                p.binary("eq");
            });
            for turn in [5, 0, 1] {
                let side = i32::from(door.side);
                beside(
                    p,
                    |p| beside(p, |p| p.fetch_local(at), side),
                    (side + turn) % 6,
                );
                p.store_local(hex);
                shut(p, hex, at, elevation);
            }
            p.place(&next);
        }
        p.place(&end);
        self.asm.add(turn);

        let mut hit = Proc::new(HIT);
        let p = &mut hit;
        let end = p.label();
        let (who, pid) = (p.temp(), p.temp());
        p.push_i(0);
        p.host(hw::MOD_GET_HOOK_ARG);
        p.store_local(who);
        p.branch_false(&end, |p| p.fetch_local(who));
        p.fetch_local(who);
        p.host(hw::OBJ_PID);
        p.store_local(pid);
        Self::unless_one_of(p, &pids, pid, &end);
        // Return 4: the push of the one hit.
        p.push_i(4);
        p.push_i(0);
        p.host_stmt(hw::MOD_SET_HOOK_RETURN);
        p.place(&end);
        self.asm.add(hit);

        let mut lift = Proc::new(OPEN);
        let p = &mut lift;
        let end = p.label();
        let at = p.temp();
        p.push_i(g as i32);
        p.host(hw::GLOBAL_VAR);
        p.store_local(at);
        p.branch_false(&end, |p| p.fetch_local(at));
        p.fetch_local(at);
        p.push_i(1);
        p.binary("sub");
        p.store_local(at);
        p.branch_false(&end, |p| {
            p.fetch_local(at);
            p.push_i(MAP_HEXES);
            p.binary("div");
            p.host(hw::CUR_MAP_INDEX);
            p.binary("eq");
        });
        let (elevation, hex, found) = (p.temp(), p.temp(), p.temp());
        p.fetch_local(at);
        p.push_i(MAP_HEXES);
        p.binary("mod");
        p.push_i(HEXES);
        p.binary("div");
        p.store_local(elevation);
        p.fetch_local(at);
        p.push_i(HEXES);
        p.binary("mod");
        p.store_local(at);
        for side in 0..6 {
            beside(p, |p| p.fetch_local(at), side);
            p.store_local(hex);
            open(p, hex, elevation, found);
            if !doors.is_empty() {
                // The hexes behind that one, as a door beside shuts them.
                let behind = p.temp();
                for turn in [0, 1] {
                    beside(p, |p| p.fetch_local(hex), (side + turn) % 6);
                    p.store_local(behind);
                    open(p, behind, elevation, found);
                }
            }
        }
        p.push_i(g as i32);
        p.push_i(0);
        p.host(hw::SET_GLOBAL_VAR);
        p.place(&end);
        self.asm.add(lift);

        let mut enter = Proc::new("map_enter_p_proc");
        enter.call_stmt(OPEN);
        self.asm.add(enter);
        self.count(Outcome::Compiled, "");
    }
}

/// The runs of successive PIDs, first and last of each.
fn runs(pids: &[u32]) -> Vec<(u32, u32)> {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for pid in pids {
        match runs.last_mut() {
            Some((_, last)) if *pid == *last + 1 => *last = *pid,
            _ => runs.push((*pid, *pid)),
        }
    }
    runs
}
