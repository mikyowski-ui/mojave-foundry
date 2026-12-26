//! Who steps on a placed thing (contracts 14.187): a trip wire, a pressure
//! plate, a bear trap. In the source such a thing has a trigger block and a
//! model, no volume of its own.
//!
//! Two programs. The thing's own ([`ProgramKey::Object`],
//! [`ProgramKey::Terminal`]) keeps the script's variables and runs the
//! blocks, as it does for a hand on it: what was disarmed or has gone off is
//! so for both, and a save keeps it. A spatial script around it
//! ([`ProgramKey::Tread`]) only sees who comes, as a trigger volume's does,
//! and tells the thing by a timed event which of its blocks, for whom.
//!
//! [`ProgramKey::Object`]: crate::numbering::ProgramKey::Object
//! [`ProgramKey::Terminal`]: crate::numbering::ProgramKey::Terminal
//! [`ProgramKey::Tread`]: crate::numbering::ProgramKey::Tread

use super::asm::Proc;
use super::generator::Gen;
use super::programs::{AnyMover, TriggerVolume};
use super::words::{self as hw};
use crate::ir::{Block, Event, FormKey};
use crate::lowered::Outcome;
use crate::numbering::is_trigger_event;

/// The thing's procedure for a step on it.
const TREAD_PROC: &str = "tread";
/// What a timed event's number holds: the PID of who stepped (a critter's is
/// this and its number), and above it which trigger block, from 0.
const CRITTER: i32 = 1 << 24;
const BLOCK: i32 = 1 << 25;
/// The most trigger blocks a number can tell apart.
const BLOCKS: usize = 48;
/// The most `OnHitWith` blocks beside them (contracts 14.229).
const HITS: usize = 15;
/// How far beyond the spatial script's reach who stepped is looked for: the
/// step he can take before the thing hears of it.
const ON: i32 = 1;
/// `critter_state`'s bit of the dead.
const DEAD: i32 = 1;

fn trigger_blocks(blocks: &[Block]) -> Vec<Block> {
    let mut all = blocks.iter().filter(|b| is_trigger_event(&b.event));
    all.by_ref().take(BLOCKS).cloned().collect()
}

/// The timed event's number for a shot through the thing with a weapon its
/// `n`th `OnHitWith` block names. Nobody has stepped.
pub(super) fn hit_event(n: usize) -> i32 {
    (BLOCKS + n.min(HITS - 1)) as i32 * BLOCK + CRITTER
}

/// Runs `look` on every hex in the rings around the one in the temporary
/// `hex`, the nearest ring first, each from its corner in direction 4 on, and
/// goes to `end`. `hex` is where it looks, `far` how far off that is.
pub(super) fn rings(
    p: &mut Proc,
    hex: u32,
    far: u32,
    reach: i32,
    end: &str,
    look: &dyn Fn(&mut Proc),
) {
    let (side, step) = (p.temp(), p.temp());
    let walk = |p: &mut Proc, side: &dyn Fn(&mut Proc)| {
        p.fetch_local(hex);
        side(p);
        p.push_i(1);
        p.host(hw::TILE_NUM_IN_DIRECTION);
        p.store_local(hex);
    };
    let up = |p: &mut Proc, slot: u32| {
        p.fetch_local(slot);
        p.push_i(1);
        p.binary("add");
        p.store_local(slot);
    };
    p.push_i(1);
    p.store_local(far);
    let ring = p.label();
    p.place(&ring);
    p.branch_false(end, |p| {
        p.fetch_local(far);
        p.push_i(reach);
        p.binary("le");
    });
    walk(p, &|p| p.push_i(4));
    p.push_i(0);
    p.store_local(side);
    let (sides, out) = (p.label(), p.label());
    p.place(&sides);
    p.branch_false(&out, |p| {
        p.fetch_local(side);
        p.push_i(6);
        p.binary("lt");
    });
    p.push_i(0);
    p.store_local(step);
    let (steps, turn) = (p.label(), p.label());
    p.place(&steps);
    p.branch_false(&turn, |p| {
        p.fetch_local(step);
        p.fetch_local(far);
        p.binary("lt");
    });
    look(p);
    walk(p, &|p| p.fetch_local(side));
    up(p, step);
    p.jump(&steps);
    p.place(&turn);
    up(p, side);
    p.jump(&sides);
    p.place(&out);
    up(p, far);
    p.jump(&ring);
}

impl Gen<'_, '_> {
    /// How far from one of its things this program is told of a step; `None`
    /// when nothing stands around any of them.
    pub(super) fn trodden(&self) -> Option<i32> {
        let own = self.own_references();
        let treads = &self.ctx.facts.treads;
        let reach = own.iter().filter_map(|r| treads.get(r));
        reach.map(|t| super::trigger_reach(t.radius)).max()
    }

    /// In `timed_event_p_proc`: a step on the thing, which is no tick.
    pub(super) fn when_trodden(&mut self, p: &mut Proc, end: &str) {
        let other = p.label();
        p.branch_false(&other, |p| {
            p.host(hw::FIXED_PARAM);
            p.push_i(CRITTER);
            p.binary("ge");
        });
        p.call_stmt(TREAD_PROC);
        p.jump(end);
        p.place(&other);
    }

    /// The thing's procedure: who stepped, by his PID, the nearest first,
    /// and the block he set off.
    pub(super) fn tread_procedure(&mut self, blocks: &[Block], reach: i32) {
        let mut proc = Proc::new(TREAD_PROC);
        self.scope.temps.clear();
        let p = &mut proc;
        let (end, found) = (p.label(), p.label());
        let (which, pid, who) = (p.temp(), p.temp(), p.temp());
        for slot in [which, pid, who] {
            p.keep(slot);
        }
        for (slot, what) in [(which, "div"), (pid, "mod")] {
            p.host(hw::FIXED_PARAM);
            p.push_i(BLOCK);
            p.binary(what);
            p.store_local(slot);
        }
        self.scope.seconds = None;
        self.scope.seconds_const = 1.0;
        for (n, (block, _)) in crate::shots_near::named(blocks).take(HITS).enumerate() {
            let next = p.label();
            p.branch_false(&next, |p| {
                p.fetch_local(which);
                p.push_i((BLOCKS + n) as i32);
                p.binary("eq");
            });
            self.run_blocks(p, std::slice::from_ref(&block.body));
            p.jump(&end);
            p.place(&next);
        }
        let other = p.label();
        p.branch_false(&other, |p| {
            p.fetch_local(pid);
            p.push_i(CRITTER);
            p.binary("eq");
        });
        p.host(hw::DUDE_OBJ);
        p.store_local(who);
        p.jump(&found);
        p.place(&other);
        // Rings around the thing, each from its corner in direction 4 on.
        let (hex, elevation, far) = (p.temp(), p.temp(), p.temp());
        self.self_obj(p);
        p.host(hw::TILE_NUM);
        p.store_local(hex);
        self.self_obj(p);
        p.host(hw::ELEVATION);
        p.store_local(elevation);
        let look = |p: &mut Proc| {
            let next = p.label();
            p.fetch_local(hex);
            p.fetch_local(elevation);
            p.fetch_local(pid);
            p.host(hw::TILE_CONTAINS_PID_OBJ);
            p.store_local(who);
            p.branch_false(&next, |p| p.fetch_local(who));
            // Not a body, and not the hidden copy of somebody elsewhere.
            p.branch_false(&next, |p| {
                p.push_i(hw::OBJECT_TRAIT);
                p.fetch_local(who);
                p.push_i(hw::VISIBLE);
                p.host(hw::HAS_TRAIT);
            });
            p.branch_false(&next, |p| {
                p.fetch_local(who);
                p.host(hw::CRITTER_STATE);
                p.push_i(DEAD);
                p.binary("band");
                p.unary("not");
            });
            p.jump(&found);
            p.place(&next);
        };
        look(p);
        rings(p, hex, far, reach + ON, &end, &look);
        p.place(&found);
        self.scope.seconds = None;
        self.scope.seconds_const = 1.0;
        self.scope.action_mover = Some(who);
        for (n, block) in trigger_blocks(blocks).iter().enumerate() {
            let next = p.label();
            p.branch_false(&next, |p| {
                p.fetch_local(which);
                p.push_i(n as i32);
                p.binary("eq");
            });
            self.run_blocks(p, std::slice::from_ref(&block.body));
            p.place(&next);
        }
        self.scope.action_mover = None;
        p.place(&end);
        self.asm.add(proc);
    }

    /// The program of the spatial script around one thing.
    pub(super) fn tread_program(&mut self, reference: &FormKey) {
        self.scope.has_self = true;
        self.scope.owner = reference.to_string();
        self.local_count = 0;
        self.asm.add(Proc::new("start"));
        let facts = &self.ctx.facts;
        let mut stands = facts.placement.of_reference(reference);
        let object = stands.find(|o| !o.presence && !o.marker).cloned();
        let script = object
            .as_ref()
            .and_then(|o| facts.base_scripts.get(o.base.as_ref()?))
            .cloned();
        let tread = facts.treads.get(reference).cloned();
        let (Some(object), Some(tread)) = (object, tread) else {
            return;
        };
        let all = self.script_blocks(script.as_ref());
        let blocks = trigger_blocks(&all);
        let (filters, named) = self.movers(&blocks);
        let flags = filters.len() + named.len() + 1;
        self.local_count = flags as u32;
        let volume = TriggerVolume {
            reference: reference.clone(),
            map: object.map.clone(),
            hex: object.hex as i32,
            elevation: i32::from(object.elevation),
            storeys: Vec::new(),
            radius: tread.radius as i32,
            sides: tread.sides,
            object: object.clone(),
            first_flag: 0,
            any: AnyMover {
                named,
                first_flag: filters.len() as u32,
            },
            last_pass: None,
            late: None,
        };

        // Nobody is on it when the map loads: he left without a step.
        let mut p = Proc::new("map_enter_p_proc");
        self.scope.temps.clear();
        for flag in 0..flags as u32 {
            self.set_local(&mut p, flag, 0);
        }
        self.asm.add(p);
        self.shot_through(&volume, &all);

        let mut p = Proc::new("spatial_p_proc");
        self.scope.temps.clear();
        let end = p.label();
        self.unless_switched_off(&mut p, reference, &end);
        let seen: Vec<_> = filters
            .iter()
            .enumerate()
            .map(|(i, filter)| self.watch(&mut p, &volume, filter, i as u32, false, None))
            .collect();
        let thing = p.temp();
        p.keep(thing);
        p.push_i(volume.hex);
        p.push_i(volume.elevation);
        p.push_i(object.pid.unwrap_or(0) as i32);
        p.host(hw::TILE_CONTAINS_PID_OBJ);
        p.store_local(thing);
        p.branch_false(&end, |p| p.fetch_local(thing));
        // One its script took away, or has not put there.
        p.branch_false(&end, |p| {
            p.push_i(hw::OBJECT_TRAIT);
            p.fetch_local(thing);
            p.push_i(hw::VISIBLE);
            p.host(hw::HAS_TRAIT);
        });
        for (n, block) in blocks.iter().enumerate() {
            let (by, stands) = match &block.event {
                Event::OnTrigger { by } => (by, 0),
                Event::OnTriggerEnter { by } => (by, 1),
                Event::OnTriggerLeave { by } => (by, 2),
                _ => continue,
            };
            let seen = &seen[filters.iter().position(|f| f == by).unwrap_or(0)];
            let gate = [seen.inside, seen.entered, seen.left][stands];
            let next = p.label();
            p.branch_false(&next, |p| p.fetch_local(gate));
            p.fetch_local(thing);
            p.push_i(1);
            p.fetch_local(seen.mover);
            p.host(hw::OBJ_PID);
            p.push_i(n as i32 * BLOCK);
            p.binary("add");
            p.host(hw::ADD_TIMER_EVENT);
            p.place(&next);
        }
        p.place(&end);
        self.asm.add(p);
        self.count(Outcome::Compiled, "");
    }
}
