//! The program `mzzzzzzzshot` and what the clouds' own spatial scripts ask of
//! it (contracts 14.229, [`crate::shots_near`]).

use super::asm::Proc;
use super::generator::{Gen, Section};
use super::programs::TriggerVolume;
use super::words as hw;
use crate::ir::{Block, FormKey};
use crate::lowered::Outcome;
use crate::shots_near::{NEWS, Note, SHOT, named, weapons};

/// No shot goes further, in hexes, and no cloud further off is asked: the
/// products below stay whole numbers of the engine.
const FAR: i32 = 60;

/// How far a cloud reaches from its middle, in hexes, as a circle as large as
/// what it covers.
fn across(volume: &TriggerVolume) -> i32 {
    let Some(sides) = &volume.sides else {
        return volume.radius;
    };
    let covered = (0..40_000).filter(|h| sides.covers(*h)).count() as i32;
    (0..volume.radius)
        .rev()
        .find(|r| 3 * r * (r + 1) < covered)
        .unwrap_or(0)
}

/// Pushes the hex in a temporary along one of two axes of the grid: its
/// column, or its row less half the columns.
fn push_axis(p: &mut Proc, hex: u32, axis: usize) {
    p.fetch_local(hex);
    p.push_i(200);
    if axis == 0 {
        p.binary("mod");
        return;
    }
    p.binary("div");
    p.fetch_local(hex);
    p.push_i(200);
    p.binary("mod");
    p.push_i(1);
    p.binary("add");
    p.push_i(2);
    p.binary("div");
    p.binary("sub");
}

/// Pushes a sum of products of temporaries.
fn push_sum(p: &mut Proc, parts: &[(i32, u32, u32)]) {
    for (i, (times, a, b)) in parts.iter().enumerate() {
        p.push_i(*times);
        p.fetch_local(*a);
        p.binary("mul");
        p.fetch_local(*b);
        p.binary("mul");
        if i > 0 {
            p.binary("add");
        }
    }
}

impl Gen<'_, '_> {
    fn note(&self, note: Note) -> Option<u32> {
        self.ctx.numbers.global(&note.global())
    }

    /// Pushes a thing's place: its hex times 4 and its elevation.
    fn push_spot(p: &mut Proc, object: u32) {
        p.fetch_local(object);
        p.host(hw::TILE_NUM);
        p.push_i(4);
        p.binary("mul");
        p.fetch_local(object);
        p.host(hw::ELEVATION);
        p.binary("add");
    }

    /// The program's procedures.
    pub(super) fn shot_program(&mut self) {
        self.scope.has_self = false;
        self.scope.owner = "shots through gas".to_owned();
        self.scope.section = Some(Section::Scripts);
        self.local_count = 0;
        self.asm.add(Proc::new("start"));
        let all = weapons(self.ctx.module);
        let mut pids: Vec<u32> = all.iter().flat_map(|w| self.weapon_pids(w)).collect();
        pids.sort_unstable();
        pids.dedup();
        let notes = Note::ALL.map(|n| self.note(n));
        let [Some(from), Some(to), Some(when), Some(weapon)] = notes else {
            return;
        };
        let mut proc = Proc::new(SHOT);
        let p = &mut proc;
        self.scope.temps.clear();
        let end = p.label();
        let (who, at) = (Self::argument(p, 1), Self::argument(p, 2));
        for person in [who, at] {
            p.branch_false(&end, |p| p.fetch_local(person));
        }
        let (item, pid) = (p.temp(), p.temp());
        p.push_i(0);
        p.store_local(item);
        super::drawn::held(p, who, item);
        p.branch_false(&end, |p| p.fetch_local(item));
        p.fetch_local(item);
        p.host(hw::OBJ_PID);
        p.store_local(pid);
        Self::unless_one_of(p, &pids, pid, &end);
        self.set_global_with(p, from, |_, p| Self::push_spot(p, who));
        self.set_global_with(p, to, |_, p| Self::push_spot(p, at));
        self.set_global_with(p, when, |_, p| p.host(hw::GAME_TIME));
        self.set_global_with(p, weapon, |_, p| p.fetch_local(pid));
        p.host(hw::MOD_REQUEST_MAP_UPDATE);
        p.pop();
        p.place(&end);
        self.asm.add(proc);
        self.count(Outcome::Compiled, "");
    }

    /// Around a cloud: a map update in which a shot may be news. When it went
    /// over a hex of the cloud, the cloud hears by a timed event which of its
    /// `OnHitWith` blocks names the weapon ([`super::treads`]).
    pub(super) fn shot_through(&mut self, volume: &TriggerVolume, blocks: &[Block]) {
        let notes = Note::ALL.map(|n| self.note(n));
        let [Some(from), Some(to), Some(when), Some(weapon)] = notes else {
            return;
        };
        let hits: Vec<FormKey> = named(blocks).map(|(_, w)| w.clone()).collect();
        if hits.is_empty() {
            return;
        }
        let mut proc = Proc::new("map_update_p_proc");
        let p = &mut proc;
        self.scope.temps.clear();
        let end = p.label();
        let mut ends = [0, 0];
        let ago = p.temp();
        p.host(hw::GAME_TIME);
        self.get_global(p, when);
        p.binary("sub");
        p.store_local(ago);
        for (bound, word) in [(0, "ge"), (NEWS, "le")] {
            p.branch_false(&end, |p| {
                p.fetch_local(ago);
                p.push_i(bound);
                p.binary(word);
            });
        }
        // One at the very start of a game is none.
        p.branch_false(&end, |p| self.get_global(p, weapon));
        p.branch_false(&end, |p| {
            self.get_global(p, from);
            p.push_i(4);
            p.binary("mod");
            p.push_i(volume.elevation);
            p.binary("eq");
        });
        self.unless_switched_off(p, &volume.reference, &end);
        let reach = across(volume);
        let through = p.label();
        // Who shoots, or whom he shoots at, stands in it.
        for (of, note) in ends.iter_mut().zip([from, to]) {
            let hex = p.temp();
            p.keep(hex);
            self.get_global(p, note);
            p.push_i(4);
            p.binary("div");
            p.store_local(hex);
            let out = p.label();
            p.branch_false(&out, |p| {
                p.push_i(volume.hex);
                p.fetch_local(hex);
                p.host(hw::TILE_DISTANCE);
                p.push_i(reach);
                p.binary("le");
            });
            p.jump(&through);
            p.place(&out);
            *of = hex;
        }
        let [gun, goal] = ends;
        p.branch_false(&end, |p| {
            p.push_i(volume.hex);
            p.fetch_local(gun);
            p.host(hw::TILE_DISTANCE);
            p.push_i(FAR);
            p.binary("le");
        });
        // Or it is beside the straight line between them: `u` the way from
        // gun to goal and `v` the one to the cloud, both along two of the
        // grid's axes. With N(w) = x * x + x * y + y * y (the length squared,
        // in hexes) and `d` twice the product of `u` and `v`, the foot of the
        // cloud on the line is between them when 0 <= d <= 2 N(u), and it
        // lies as near as `reach` and a half when
        // 4 N(u) N(v) - d * d <= (2 * reach + 1)^2 N(u).
        let [u, v] = [[p.temp(), p.temp()], [p.temp(), p.temp()]];
        for slot in u.into_iter().chain(v) {
            p.keep(slot);
        }
        let own = [
            volume.hex % 200,
            volume.hex / 200 - (volume.hex % 200 + 1) / 2,
        ];
        for axis in 0..2 {
            push_axis(p, goal, axis);
            push_axis(p, gun, axis);
            p.binary("sub");
            p.store_local(u[axis]);
            p.push_i(own[axis]);
            push_axis(p, gun, axis);
            p.binary("sub");
            p.store_local(v[axis]);
        }
        let (long, far, along) = (p.temp(), p.temp(), p.temp());
        for slot in [long, far, along] {
            p.keep(slot);
        }
        for (slot, w) in [(long, u), (far, v)] {
            push_sum(p, &[(1, w[0], w[0]), (1, w[0], w[1]), (1, w[1], w[1])]);
            p.store_local(slot);
        }
        let mixed = [(1, u[0], v[1]), (1, u[1], v[0])];
        push_sum(p, &[[(2, u[0], v[0]), (2, u[1], v[1])], mixed].concat());
        p.store_local(along);
        p.branch_false(&end, |p| {
            p.fetch_local(along);
            p.push_i(0);
            p.binary("ge");
        });
        p.branch_false(&end, |p| {
            p.fetch_local(along);
            p.push_i(2);
            p.fetch_local(long);
            p.binary("mul");
            p.binary("le");
        });
        p.branch_false(&end, |p| {
            push_sum(p, &[(4, long, far), (-1, along, along)]);
            p.push_i((2 * reach + 1) * (2 * reach + 1));
            p.fetch_local(long);
            p.binary("mul");
            p.binary("le");
        });
        p.place(&through);
        let thing = p.temp();
        p.keep(thing);
        p.push_i(volume.hex);
        p.push_i(volume.elevation);
        p.push_i(volume.object.pid.unwrap_or(0) as i32);
        p.host(hw::TILE_CONTAINS_PID_OBJ);
        p.store_local(thing);
        p.branch_false(&end, |p| p.fetch_local(thing));
        p.branch_false(&end, |p| {
            p.push_i(hw::OBJECT_TRAIT);
            p.fetch_local(thing);
            p.push_i(hw::VISIBLE);
            p.host(hw::HAS_TRAIT);
        });
        let pid = p.temp();
        p.keep(pid);
        self.get_global(p, weapon);
        p.store_local(pid);
        for (n, w) in hits.iter().enumerate() {
            let mut pids = self.weapon_pids(w);
            pids.sort_unstable();
            let other = p.label();
            Self::unless_one_of(p, &pids, pid, &other);
            p.fetch_local(thing);
            p.push_i(1);
            p.push_i(super::treads::hit_event(n));
            p.host(hw::ADD_TIMER_EVENT);
            p.place(&other);
        }
        p.place(&end);
        self.asm.add(proc);
        self.count(Outcome::Compiled, "");
    }
}
