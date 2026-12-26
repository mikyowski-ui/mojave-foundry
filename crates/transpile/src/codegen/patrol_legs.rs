//! Patrols over several maps in an actor's program (`crate::patrol_legs`,
//! contracts 14.69).
//!
//! `MF_ACTOR_<name>_LEG` says which leg the person is on
//! ([`crate::package_bus::leg`]), `_LEGDUE` when it is over without the
//! player, and the presence move `_AT` holds the person on the leg's map.
//! All three are globals, so they last across maps, saves and rests, and
//! whichever instance is on the player's map keeps them.
//!
//! - [`Gen::legs_step`], at map entry before anything is shown and each
//!   tick of every instance: begins the patrol, follows a script's `MoveTo`
//!   onto a map with another leg, and takes a leg nobody watched as walked
//!   once its time is over. A person who is dead or switched off goes
//!   nowhere.
//! - [`Gen::legs_behaviour`], the shown instance on the leg's map: walks it
//!   ([`Gen::stretch_behaviour`]), from the point nearest to where the
//!   person stands when he comes to it.

use super::asm::Proc;
use super::generator::{Gen, locals};
use super::packages::{Judged, Stretch, StretchEnd, point_proc};
use super::words::{self as hw};
use crate::ir::{FormKey, HexAt, RunSlot};
use crate::package_bus::{at, leg, leg_due_global, leg_global, presence_global};

/// `L_PHASE` counts each leg's points from this times its number.
const LEG_PHASES: i32 = 2 * crate::packages::MAX_PATROL as i32;

/// Whether `walker` walks the legs of `slot`.
fn walks(slot: &RunSlot, walker: &Walker) -> bool {
    !slot.legs.is_empty() && (walker.slot.is_none() || slot.leg_walkers.contains(&walker.reference))
}

/// The globals of one person's patrol.
#[derive(Clone)]
pub(super) struct Walker {
    /// Its slot, when the actor has several placed references.
    slot: Option<u32>,
    reference: FormKey,
    leg: u32,
    due: u32,
    at: u32,
}

/// A leg being walked: whose it is, and what comes after it.
pub(super) struct Step {
    walker: Walker,
    /// From each point to its end.
    rest: Vec<u32>,
    next: Next,
}

/// What follows a leg.
#[derive(Clone)]
struct Next {
    /// The value of the leg global.
    code: i32,
    /// The presence move that puts the person there; `None` when he is on
    /// that map and storey already.
    place: Option<i32>,
    /// How long that leg takes; 0 at the end of the patrol.
    ticks: u32,
    /// Its `L_PHASE` begins here.
    base: i32,
}

impl Gen<'_, '_> {
    /// The person or persons of the program's actor whose patrol has legs.
    fn walkers(&self) -> Vec<Walker> {
        let numbers = self.ctx.numbers;
        self.copied_runs()
            .into_iter()
            .filter_map(|run| {
                let reference = run.presence.reference;
                Some(Walker {
                    slot: run.slot,
                    leg: numbers.global(&leg_global(&reference))?,
                    due: numbers.global(&leg_due_global(&reference))?,
                    at: numbers.global(&presence_global(&reference))?,
                    reference,
                })
            })
            .collect()
    }

    fn map_of_leg(&self, slot: &RunSlot, n: usize) -> i32 {
        // An unnumbered map is none the player can be on.
        let number = self.ctx.numbers.map_number(&slot.legs[n].map);
        number.map_or(-1, |m| m as i32)
    }

    fn leg_place(&self, slot: &RunSlot, n: usize) -> i32 {
        let first = slot.legs[n].points[0];
        let map = self.ctx.numbers.map_number(&slot.legs[n].map).unwrap_or(0);
        at::pack(map, first.hex, first.elevation)
    }

    fn after_leg(&self, slot: &RunSlot, ordinal: i32, n: usize) -> Next {
        let next = if n + 1 < slot.legs.len() {
            Some(n + 1)
        } else {
            slot.legs_loop.map(|l| l as usize)
        };
        let Some(next) = next else {
            return Next {
                code: ordinal * leg::SLOT_UNIT + leg::DONE,
                place: None,
                ticks: 0,
                base: -1,
            };
        };
        let storey = |n: usize| (&slot.legs[n].map, slot.legs[n].points[0].elevation);
        Next {
            code: leg::code(ordinal, next),
            place: (storey(n) != storey(next)).then(|| self.leg_place(slot, next)),
            ticks: slot.legs[next].rest[0],
            base: next as i32 * LEG_PHASES,
        }
    }

    /// Jumps to `label` unless the running instance is the walker's.
    fn unless_walker(p: &mut Proc, walker: &Walker, label: &str) {
        if let Some(k) = walker.slot {
            p.branch_false(label, |p| {
                p.push_i(locals::SLOT as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(k as i32);
                p.binary("eq");
            });
        }
    }

    fn global_is(&mut self, p: &mut Proc, g: u32, value: i32) {
        self.get_global(p, g);
        p.push_i(value);
        p.binary("eq");
    }

    /// Pushes the map number of the presence move, 0 for none.
    fn move_map(&mut self, p: &mut Proc, g: u32) {
        self.get_global(p, g);
        p.push_i(at::MAP_UNIT);
        p.binary("div");
    }

    /// Where the person's patrol is (module notes). Nothing for an actor
    /// without one.
    pub(crate) fn legs_step(&mut self, p: &mut Proc, judged: Judged) {
        let walkers = self.walkers();
        if walkers.is_empty() {
            return;
        }
        let slots = self.run_slots();
        let entering = judged == Judged::Entering;
        let end = p.label();
        for walker in &walkers {
            let mark = p.mark();
            let all = p.mark_all();
            let other = p.label();
            Self::unless_walker(p, walker, &other);
            if let Some(dead) = self
                .ctx
                .numbers
                .global(&crate::numbering::derived::dead(&walker.reference))
            {
                p.branch_false(&end, |p| {
                    self.get_global(p, dead);
                    p.unary("not");
                });
            }
            // Switched off: the way begins anew when he is there again.
            let groups = self.memberships(&walker.reference);
            if self.push_hidden(p, &groups) {
                let hidden = p.temp();
                p.store_local(hidden);
                let there = p.label();
                p.branch_false(&there, |p| p.fetch_local(hidden));
                self.set_global(p, walker.due, 0);
                p.jump(&end);
                p.place(&there);
            }
            let selected = self.judged_slot(p, judged);
            for (i, slot) in slots.iter().enumerate() {
                if !walks(slot, walker) {
                    continue;
                }
                let next = p.label();
                p.branch_false(&next, |p| {
                    p.fetch_local(selected);
                    p.push_i(i as i32 + 1);
                    p.binary("eq");
                });
                self.slot_legs(p, walker, slot, i as i32 + 1, entering, &end);
                p.jump(&end);
                p.place(&next);
            }
            // Another package: a patrol that has ended may begin again.
            p.branch_false(&end, |p| {
                self.get_global(p, walker.leg);
                p.push_i(leg::SLOT_UNIT);
                p.binary("mod");
                p.push_i(leg::DONE);
                p.binary("eq");
            });
            self.set_global(p, walker.leg, 0);
            p.jump(&end);
            p.place(&other);
            p.release(mark);
            self.free_alternative(p, all);
        }
        p.place(&end);
    }

    fn slot_legs(
        &mut self,
        p: &mut Proc,
        walker: &Walker,
        slot: &RunSlot,
        ordinal: i32,
        entering: bool,
        end: &str,
    ) {
        // Not begun, or another slot's.
        let begun = p.label();
        p.branch_false(&begun, |p| {
            self.get_global(p, walker.leg);
            p.push_i(leg::SLOT_UNIT);
            p.binary("div");
            p.push_i(ordinal);
            p.binary("ne");
        });
        self.set_global(p, walker.leg, leg::code(ordinal, 0));
        self.set_global(p, walker.due, 0);
        self.end_earlier_move(p, walker, slot);
        p.place(&begun);
        let done = ordinal * leg::SLOT_UNIT + leg::DONE;
        let under_way = p.label();
        p.branch_false(&under_way, |p| self.global_is(p, walker.leg, done));
        if self.completes(slot) {
            // Its end has run, in whichever instance it was.
            self.flag_bit(p, locals::DONE, true);
        }
        p.jump(end);
        p.place(&under_way);
        self.follow_move(p, walker, slot, ordinal, end);
        self.stop_leaving(p, walker);
        if !entering {
            self.still_leaving(p, walker, slot, ordinal);
        }
        for n in 0..slot.legs.len() {
            self.unwatched_leg(p, walker, slot, ordinal, n, entering);
        }
    }

    /// The patrol begins with its first point. A move from before that ends
    /// where a way leads there, and the person goes by it (spec 7.6).
    fn end_earlier_move(&mut self, p: &mut Proc, walker: &Walker, slot: &RunSlot) {
        let mut maps = vec![self.map_of_leg(slot, 0)];
        let end = p.label();
        for n in 1..slot.legs.len() {
            let map = self.map_of_leg(slot, n);
            if maps.contains(&map) || !slot.legs[n].back {
                continue;
            }
            maps.push(map);
            let not = p.label();
            p.branch_false(&not, |p| {
                self.move_map(p, walker.at);
                p.push_i(map);
                p.binary("eq");
            });
            self.set_global(p, walker.at, 0);
            self.set_local(p, locals::EVP, 1);
            p.jump(&end);
            p.place(&not);
        }
        p.place(&end);
    }

    /// While the player sees the person on his way out to the leg's map, the
    /// leg has not begun.
    fn still_leaving(&mut self, p: &mut Proc, walker: &Walker, slot: &RunSlot, ordinal: i32) {
        let end = p.label();
        Self::unless_flag(p, locals::HERE, true, &end);
        for n in 0..slot.legs.len() {
            let map = self.map_of_leg(slot, n);
            let next = p.label();
            p.branch_false(&next, |p| {
                self.global_is(p, walker.leg, leg::code(ordinal, n));
                p.host(hw::CUR_MAP_INDEX);
                p.push_i(map);
                p.binary("ne");
                p.binary("band");
            });
            self.set_global(p, walker.due, 0);
            p.place(&next);
        }
        p.place(&end);
    }

    /// A script moved the person onto a map with another leg: that one is
    /// his now, the next of them in the patrol's order. Onto any other map:
    /// he stays there. A move that has ended (another package took him
    /// home) is made again for a leg that is not on the first map.
    fn follow_move(
        &mut self,
        p: &mut Proc,
        walker: &Walker,
        slot: &RunSlot,
        ordinal: i32,
        end: &str,
    ) {
        let count = slot.legs.len();
        let known = p.label();
        for n in 0..count {
            let next = p.label();
            p.branch_false(&next, |p| {
                self.global_is(p, walker.leg, leg::code(ordinal, n));
            });
            let moved = p.label();
            p.branch_false(&moved, |p| {
                self.get_global(p, walker.at);
                p.unary("not");
            });
            if slot.legs[n].map != slot.legs[0].map {
                let place = self.leg_place(slot, n);
                self.set_global(p, walker.at, place);
            }
            p.jump(&known);
            p.place(&moved);
            p.branch_false(&known, |p| {
                self.move_map(p, walker.at);
                p.push_i(self.map_of_leg(slot, n));
                p.binary("ne");
            });
            let mut maps = vec![self.map_of_leg(slot, n)];
            for to in (n + 1..count).chain(0..n) {
                let map = self.map_of_leg(slot, to);
                if maps.contains(&map) {
                    continue;
                }
                maps.push(map);
                let not = p.label();
                p.branch_false(&not, |p| {
                    self.move_map(p, walker.at);
                    p.push_i(map);
                    p.binary("eq");
                });
                self.set_global(p, walker.leg, leg::code(ordinal, to));
                self.set_global(p, walker.due, 0);
                p.jump(&known);
                p.place(&not);
            }
            p.jump(end);
            p.place(&next);
        }
        p.place(&known);
    }

    /// Moved while he was walking out: he is here, and does not go on to
    /// the door.
    fn stop_leaving(&mut self, p: &mut Proc, walker: &Walker) {
        let stays = p.label();
        p.branch_false(&stays, |p| {
            self.move_map(p, walker.at);
            p.host(hw::CUR_MAP_INDEX);
            p.binary("eq");
        });
        Self::unless_flag(p, locals::LEAVING, true, &stays);
        self.flag_bit(p, locals::LEAVING, false);
        p.place(&stays);
    }

    /// Leg `n`, when the player is not there: over once its time is, its
    /// scripts run then. On its own map only what passed before the player
    /// came (`entering`). The legs are tried in order, so one entry takes
    /// all that have passed; a round that starts over waits for the next
    /// tick.
    fn unwatched_leg(
        &mut self,
        p: &mut Proc,
        walker: &Walker,
        slot: &RunSlot,
        ordinal: i32,
        n: usize,
        entering: bool,
    ) {
        let this = &slot.legs[n];
        let skip = p.label();
        p.branch_false(&skip, |p| {
            self.global_is(p, walker.leg, leg::code(ordinal, n));
        });
        let reckoned = p.label();
        p.branch_false(&reckoned, |p| {
            self.get_global(p, walker.due);
            p.unary("not");
        });
        self.set_global_with(p, walker.due, |_, p| {
            p.host(hw::GAME_TIME);
            p.push_i(this.rest[0] as i32);
            p.binary("add");
        });
        p.place(&reckoned);
        if this.waits {
            p.place(&skip);
            return;
        }
        if !entering {
            let map = self.map_of_leg(slot, n);
            p.branch_false(&skip, |p| {
                p.host(hw::CUR_MAP_INDEX);
                p.push_i(map);
                p.binary("ne");
            });
        }
        p.branch_false(&skip, |p| {
            p.host(hw::GAME_TIME);
            self.get_global(p, walker.due);
            p.binary("ge");
        });
        // The state first: a script may move him or end the package.
        let next = self.after_leg(slot, ordinal, n);
        self.set_global(p, walker.leg, next.code);
        let onward = n + 1 < slot.legs.len();
        self.set_global_with(p, walker.due, |g, p| {
            if onward {
                g.get_global(p, walker.due);
                p.push_i(next.ticks as i32);
                p.binary("add");
            } else {
                p.push_i(0);
            }
        });
        if let Some(place) = next.place {
            self.set_global(p, walker.at, place);
        }
        let scripts = self.point_scripts();
        for script in this.data.iter().filter_map(|d| d.script.as_ref()) {
            if let Some(i) = scripts.iter().position(|x| x == script) {
                p.call_stmt(&point_proc(i));
            }
        }
        if !onward && slot.legs_loop.is_none() {
            self.patrol_over(p, slot);
        }
        p.place(&skip);
    }

    fn patrol_over(&mut self, p: &mut Proc, slot: &RunSlot) {
        if self.completes(slot) {
            let not = p.label();
            self.unless_it_ends(p, &slot.package, &not);
            self.flag_bit(p, locals::DONE, true);
            self.package_completed(p, &slot.package);
            self.set_local(p, locals::EVP, 1);
            p.place(&not);
        }
    }

    /// The shown instance walks the leg the person is on, when that is on
    /// this map; jumps to `done` after it. True when every instance of the
    /// actor is such a person's: its slot then has no other behaviour.
    pub(super) fn legs_behaviour(&mut self, p: &mut Proc, slot: &RunSlot, done: &str) -> bool {
        let slots = self.run_slots();
        let Some(i) = slots.iter().position(|s| s.package == slot.package) else {
            return false;
        };
        let ordinal = i as i32 + 1;
        let walkers = self.walkers();
        let alone = matches!(walkers.as_slice(), [only] if only.slot.is_none());
        for walker in walkers.iter().filter(|w| walks(slot, w)) {
            let mark = p.mark();
            let all = p.mark_all();
            let other = p.label();
            Self::unless_walker(p, walker, &other);
            for n in 0..slot.legs.len() {
                let Some(map) = self.ctx.numbers.map_number(&slot.legs[n].map) else {
                    continue;
                };
                let inner = p.mark();
                let leg_all = p.mark_all();
                let next = p.label();
                Self::unless_on_map(p, map, &next);
                p.branch_false(&next, |p| {
                    self.global_is(p, walker.leg, leg::code(ordinal, n));
                });
                self.walk_leg(p, walker, slot, ordinal, n, done);
                p.jump(done);
                p.place(&next);
                p.release(inner);
                self.free_alternative(p, leg_all);
            }
            p.jump(done);
            p.place(&other);
            p.release(mark);
            self.free_alternative(p, all);
        }
        alone
    }

    fn walk_leg(
        &mut self,
        p: &mut Proc,
        walker: &Walker,
        slot: &RunSlot,
        ordinal: i32,
        n: usize,
        done: &str,
    ) {
        let this = slot.legs[n].clone();
        let base = n as i32 * LEG_PHASES;
        let phase = |p: &mut Proc| {
            p.push_i(locals::PHASE as i32);
            p.host(hw::LOCAL_VAR);
        };
        // New to this leg: from the nearest point on.
        let known = p.label();
        p.branch_false(&known, |p| {
            phase(p);
            p.push_i(base);
            p.binary("lt");
            phase(p);
            p.push_i(base + 2 * this.points.len() as i32);
            p.binary("ge");
            p.binary("bor");
        });
        self.nearest_point(p, &this.points, base);
        self.set_local(p, locals::STUCK, 0);
        p.place(&known);
        // On another storey (a script's move): onto the leg's.
        let elevation = i32::from(this.points[0].elevation);
        let storey = p.label();
        p.branch_false(&storey, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::ELEVATION);
            p.push_i(elevation);
            p.binary("ne");
        });
        Self::move_self(p, this.points[0]);
        self.set_local(p, locals::PHASE, base);
        p.jump(done);
        p.place(&storey);
        let step = Step {
            walker: walker.clone(),
            rest: this.rest.clone(),
            next: self.after_leg(slot, ordinal, n),
        };
        let stretch = Stretch {
            points: &this.points,
            data: &this.data,
            base,
            end: StretchEnd::Leg(&step),
        };
        self.stretch_behaviour(p, slot, &stretch);
    }

    /// `L_PHASE` names the point nearest to the actor, the first of equals.
    fn nearest_point(&mut self, p: &mut Proc, points: &[HexAt], base: i32) {
        self.set_local(p, locals::PHASE, base);
        let distance = |p: &mut Proc, at: HexAt| {
            p.host(hw::SELF_OBJ);
            p.host(hw::TILE_NUM);
            p.push_i(at.hex as i32);
            p.host(hw::TILE_DISTANCE);
        };
        let (best, this) = (p.temp(), p.temp());
        distance(p, points[0]);
        p.store_local(best);
        for (i, at) in points.iter().enumerate().skip(1) {
            let farther = p.label();
            distance(p, *at);
            p.store_local(this);
            p.branch_false(&farther, |p| {
                p.fetch_local(this);
                p.fetch_local(best);
                p.binary("lt");
            });
            p.fetch_local(this);
            p.store_local(best);
            self.set_local(p, locals::PHASE, base + i as i32);
            p.place(&farther);
        }
    }

    /// Arrived at point `i` of a leg: from here on it takes this long, if
    /// the player goes away now.
    pub(super) fn leg_reached(&mut self, p: &mut Proc, step: &Step, i: usize) {
        let rest = step.rest[i] as i32;
        self.set_global_with(p, step.walker.due, |_, p| {
            p.host(hw::GAME_TIME);
            p.push_i(rest);
            p.binary("add");
        });
    }

    /// The watched leg is over: on to the next, or the patrol ends here.
    pub(super) fn leg_over(&mut self, p: &mut Proc, slot: &RunSlot, step: &Step) {
        let next = &step.next;
        self.set_global(p, step.walker.leg, next.code);
        self.set_global(p, step.walker.due, 0);
        self.set_local(p, locals::STUCK, 0);
        if let Some(place) = next.place {
            // The presence move takes him there, on this map too; he is new
            // to that leg then.
            self.set_local(p, locals::PHASE, -1);
            self.set_global(p, step.walker.at, place);
        } else {
            self.set_local(p, locals::PHASE, next.base);
        }
        if next.code % leg::SLOT_UNIT == leg::DONE {
            self.patrol_over(p, slot);
        }
    }
}
