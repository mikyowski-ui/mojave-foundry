//! Who locks and unlocks a door by the hour, in the program of the map one
//! of its sides is on ([`crate::door_hours`], contracts 14.141).
//!
//! The person need not be there. Of each the map's program keeps the hour
//! it last looked at and the package that held then; the next look goes on
//! from there hour by hour, a day at most, and does what the last event in
//! between says. A script or a hand at the lock later than that event wins:
//! it forgets what held ([`Gen::hours_forgotten`]).

use super::asm::Proc;
use super::generator::Gen;
use super::words as hw;
use crate::door_hours::away_global;
use crate::ir::{DoorHours, FormKey, RefExpr, Schedule, Shift, ShiftPlace};

/// The procedure of the map's program.
pub const HOURS_PROC: &str = "hours_p";

/// Game ticks in an hour.
const HOUR: i32 = 36_000;

/// The state is the hour, times this; what is to come, times
/// [`COMING`]; and the shift, counted from 1 (0: none).
const LOOK: i32 = 512;

/// See [`LOOK`].
const COMING: i32 = 128;

/// The shift nobody has looked at yet.
const UNSEEN: i32 = 127;

/// What to do with the lock, now or at the package's place.
const LOCK: i32 = 1;
const UNLOCK: i32 = 2;

/// The lock that waits for the player to leave the map.
const LOCK_LATER: i32 = 3;

/// As near as this one counts as there, whatever the package says.
const NEAR: u32 = 3;

/// The temporaries of a look at one person's day.
#[derive(Clone, Copy)]
struct Day {
    /// The hour looked at.
    hour: u32,
    /// The shift before.
    was: u32,
    /// The shift then.
    is: u32,
    /// What is still to come.
    coming: u32,
    /// What the last event says, and its hour.
    what: u32,
    when: u32,
}

fn lock_word(locks: bool) -> i32 {
    if locks { LOCK } else { UNLOCK }
}

fn set(p: &mut Proc, temp: u32, value: i32) {
    p.push_i(value);
    p.store_local(temp);
}

/// Jumps to `label` unless the temporary has the value.
fn unless_is(p: &mut Proc, temp: u32, value: i32, label: &str) {
    p.branch_false(label, |p| {
        p.fetch_local(temp);
        p.push_i(value);
        p.binary("eq");
    });
}

impl Gen<'_, '_> {
    /// Forgets which package held for the doors of `door`'s pair: whoever
    /// locks or unlocks it now is the last to do so.
    pub(super) fn hours_forgotten(&mut self, p: &mut Proc, door: &FormKey) {
        let module = self.ctx.module;
        let side = module.lock_pairs.get(door).unwrap_or(door);
        for hours in module.door_hours.iter().filter(|h| h.door == *side) {
            let Some(state) = self.ctx.numbers.global(&hours.state) else {
                continue;
            };
            self.set_global_with(p, state, |_, p| {
                p.host(hw::GAME_TIME);
                p.push_i(HOUR);
                p.binary("div");
                p.push_i(LOOK);
                p.binary("mul");
                p.push_i(UNSEEN);
                p.binary("add");
            });
        }
    }

    /// The sides of a door on one map.
    fn sides_on(&self, door: &FormKey, map: u32) -> Vec<FormKey> {
        let pairs = &self.ctx.module.lock_pairs;
        let mut sides: Vec<FormKey> = pairs
            .iter()
            .filter(|(_, side)| *side == door)
            .map(|(r, _)| r.clone())
            .collect();
        if sides.is_empty() {
            sides.push(door.clone());
        }
        sides.retain(|r| self.spot_of(r).is_some_and(|at| at.map_number == map));
        sides
    }

    /// Whether a side of a door people lock by the hour is on the map.
    pub(super) fn has_door_hours(&self, map: u32) -> bool {
        let hours = &self.ctx.module.door_hours;
        hours
            .iter()
            .any(|h| !self.sides_on(&h.door, map).is_empty())
    }

    /// [`HOURS_PROC`] of the map's program.
    pub(super) fn door_hours_procedure(&mut self, map: &str, number: u32) {
        let module = self.ctx.module;
        let mut doors: Vec<(&FormKey, Vec<&DoorHours>)> = Vec::new();
        for hours in &module.door_hours {
            match doors.last_mut() {
                Some((door, people)) if *door == &hours.door => people.push(hours),
                _ => doors.push((&hours.door, vec![hours])),
            }
        }
        let mut p = Proc::new(HOURS_PROC);
        self.scope.temps.clear();
        let now = p.temp();
        p.keep(now);
        p.host(hw::GAME_TIME);
        p.push_i(HOUR);
        p.binary("div");
        p.store_local(now);
        for (door, people) in doors {
            let sides = self.sides_on(door, number);
            if sides.is_empty() {
                continue;
            }
            let mark = p.mark();
            let what = p.temp();
            let when = p.temp();
            set(&mut p, what, 0);
            set(&mut p, when, 0);
            for hours in &people {
                let mark = p.mark();
                let next = p.label();
                let day = self.look_at_the_day(&mut p, hours, now, map, &next);
                // Of several people the last event counts.
                p.branch_false(&next, |p| {
                    p.fetch_local(day.what);
                    p.push_i(0);
                    p.binary("ne");
                    p.fetch_local(day.when);
                    p.fetch_local(when);
                    p.binary("ge");
                    p.binary("band");
                });
                p.fetch_local(day.what);
                p.store_local(what);
                p.fetch_local(day.when);
                p.store_local(when);
                p.place(&next);
                p.release(mark);
            }
            self.turn_the_key(&mut p, door, &people, &sides, what);
            p.release(mark);
        }
        if self.has_inner_door_hours(number)
            && let Some(away) = self.ctx.numbers.global(&away_global())
        {
            self.set_global(&mut p, away, 0);
        }
        self.asm.add(p);
    }

    /// Goes through one person's day from the last look to now, and keeps
    /// where it got to. Who is dead or not there does nothing (`label`).
    fn look_at_the_day(
        &mut self,
        p: &mut Proc,
        hours: &DoorHours,
        now: u32,
        map: &str,
        label: &str,
    ) -> Day {
        let day = Day {
            hour: p.temp(),
            was: p.temp(),
            is: p.temp(),
            coming: p.temp(),
            what: p.temp(),
            when: p.temp(),
        };
        let Some(state) = self.ctx.numbers.global(&hours.state) else {
            p.jump(label);
            return day;
        };
        self.cond_false(p, &hours.awake, label);
        for temp in [day.what, day.when] {
            set(p, temp, 0);
        }
        self.get_global(p, state);
        p.push_i(LOOK);
        p.binary("div");
        p.store_local(day.hour);
        self.get_global(p, state);
        p.push_i(COMING);
        p.binary("mod");
        p.store_local(day.was);
        self.get_global(p, state);
        p.push_i(COMING);
        p.binary("div");
        p.push_i(LOOK / COMING);
        p.binary("mod");
        p.store_local(day.coming);
        // A day at most; the first look (0) begins there too.
        let late = p.label();
        let day_ago = |p: &mut Proc| {
            p.fetch_local(now);
            p.push_i(24);
            p.binary("sub");
        };
        p.branch_false(&late, |p| {
            p.fetch_local(day.hour);
            day_ago(p);
            p.binary("lt");
        });
        day_ago(p);
        p.store_local(day.hour);
        p.place(&late);

        let again = p.label();
        let done = p.label();
        p.place(&again);
        p.branch_false(&done, |p| {
            p.fetch_local(day.hour);
            p.fetch_local(now);
            p.binary("le");
        });
        self.shift_at(p, &hours.shifts, day);
        let same = p.label();
        p.branch_false(&same, |p| {
            p.fetch_local(day.is);
            p.fetch_local(day.was);
            p.binary("ne");
            p.fetch_local(day.was);
            p.push_i(UNSEEN);
            p.binary("ne");
            p.binary("band");
        });
        Self::change_shift(p, &hours.shifts, day);
        p.place(&same);
        p.fetch_local(day.is);
        p.store_local(day.was);
        p.fetch_local(day.hour);
        p.push_i(1);
        p.binary("add");
        p.store_local(day.hour);
        p.jump(&again);
        p.place(&done);

        self.unless_on_the_way(p, hours, now, map, day);
        self.set_global_with(p, state, |_, p| {
            p.fetch_local(now);
            p.push_i(LOOK);
            p.binary("mul");
            p.fetch_local(day.coming);
            p.push_i(COMING);
            p.binary("mul");
            p.binary("add");
            p.fetch_local(day.was);
            p.binary("add");
        });
        day
    }

    /// The first shift that holds in the hour looked at.
    fn shift_at(&mut self, p: &mut Proc, shifts: &[Shift], day: Day) {
        let found = p.label();
        for (i, shift) in shifts.iter().enumerate() {
            let mark = p.mark();
            let next = p.label();
            Self::schedule_false_at(p, &shift.schedule, day.hour, &next);
            self.cond_false(p, &shift.condition, &next);
            set(p, day.is, i as i32 + 1);
            p.jump(&found);
            p.place(&next);
            p.release(mark);
        }
        set(p, day.is, 0);
        p.place(&found);
    }

    /// Jumps to `label` unless the schedule holds in the hour `hour`,
    /// counted from the beginning of time. Months and dates are today's.
    fn schedule_false_at(p: &mut Proc, schedule: &Schedule, hour: u32, label: &str) {
        if schedule.hour >= 0 {
            let begins = i32::from(schedule.hour);
            let lasts = match schedule.duration_hours {
                ..=0 => 24,
                hours => hours.min(24),
            };
            p.branch_false(label, |p| {
                p.fetch_local(hour);
                p.push_i(24 - begins);
                p.binary("add");
                p.push_i(24);
                p.binary("mod");
                p.push_i(lasts);
                p.binary("lt");
            });
        }
        if schedule.day_of_week >= 0 {
            p.branch_false(label, |p| {
                p.fetch_local(hour);
                p.push_i(24);
                p.binary("div");
                p.push_i(7);
                p.binary("mod");
                p.push_i(i32::from(schedule.day_of_week));
                p.binary("eq");
            });
        }
        if schedule.month >= 0 {
            p.branch_false(label, |p| {
                p.host(hw::GET_MONTH);
                p.push_i(i32::from(schedule.month) + 1);
                p.binary("eq");
            });
        }
        if schedule.date > 0 {
            p.branch_false(label, |p| {
                p.host(hw::GET_DAY);
                p.push_i(i32::from(schedule.date));
                p.binary("eq");
            });
        }
    }

    /// One shift ends and the next begins. By then the person was where the
    /// old one led.
    fn change_shift(p: &mut Proc, shifts: &[Shift], day: Day) {
        let event = |p: &mut Proc, word: i32| {
            set(p, day.what, word);
            p.fetch_local(day.hour);
            p.store_local(day.when);
        };
        let nothing = p.label();
        p.branch_false(&nothing, |p| p.fetch_local(day.coming));
        event(p, LOCK);
        let locks = p.label();
        unless_is(p, day.coming, UNLOCK, &locks);
        set(p, day.what, UNLOCK);
        p.place(&locks);
        set(p, day.coming, 0);
        p.place(&nothing);
        for (i, shift) in shifts.iter().enumerate() {
            if let Some(locks) = shift.events.ends {
                let next = p.label();
                unless_is(p, day.was, i as i32 + 1, &next);
                event(p, lock_word(locks));
                p.place(&next);
            }
        }
        for (i, shift) in shifts.iter().enumerate() {
            let (begins, there) = (shift.events.begins, shift.events.there);
            if begins.is_none() && there.is_none() {
                continue;
            }
            let next = p.label();
            unless_is(p, day.is, i as i32 + 1, &next);
            if let Some(locks) = begins {
                event(p, lock_word(locks));
            }
            if let Some(locks) = there {
                set(p, day.coming, lock_word(locks));
            }
            p.place(&next);
        }
    }

    /// What is still to come happens now, unless the player sees the person
    /// walking there.
    fn unless_on_the_way(
        &mut self,
        p: &mut Proc,
        hours: &DoorHours,
        now: u32,
        map: &str,
        day: Day,
    ) {
        let end = p.label();
        let happens = p.label();
        p.branch_false(&end, |p| p.fetch_local(day.coming));
        let walks: Vec<(usize, &Shift)> = hours
            .shifts
            .iter()
            .enumerate()
            .filter(|(_, s)| s.events.there.is_some() && !s.places.is_empty())
            .collect();
        for (i, shift) in walks {
            let next = p.label();
            unless_is(p, day.was, i as i32 + 1, &next);
            // Nobody has seen anything yet at the entry to the map.
            Self::unless_action(p, "ne", &next);
            let person = p.temp();
            self.object_there(p, &RefExpr::Placed(hours.who.clone()));
            p.store_local(person);
            p.branch_false(&next, |p| p.fetch_local(person));
            for place in shift.places.iter().filter(|place| place.map == map) {
                let away = p.label();
                p.branch_false(&away, |p| {
                    Self::push_near(p, person, place, place.radius.max(NEAR) as i32 + 1);
                });
                p.jump(&next);
                p.place(&away);
            }
            p.jump(&end);
            p.place(&next);
        }
        p.place(&happens);
        set(p, day.what, LOCK);
        let locks = p.label();
        unless_is(p, day.coming, UNLOCK, &locks);
        set(p, day.what, UNLOCK);
        p.place(&locks);
        p.fetch_local(now);
        p.store_local(day.when);
        set(p, day.coming, 0);
        p.place(&end);
    }

    /// Jumps to `label` unless the map is being entered (`eq`) or is not
    /// (`ne`).
    fn unless_action(p: &mut Proc, is: &str, label: &str) {
        p.branch_false(label, |p| {
            p.host(hw::SCRIPT_ACTION);
            p.push_i(hw::MAP_ENTER_ACTION);
            p.binary(is);
        });
    }

    /// Whether the object in `temp` is less than `hexes` from a place.
    fn push_near(p: &mut Proc, temp: u32, place: &ShiftPlace, hexes: i32) {
        p.fetch_local(temp);
        p.host(hw::ELEVATION);
        p.push_i(i32::from(place.at.elevation));
        p.binary("eq");
        p.fetch_local(temp);
        p.host(hw::TILE_NUM);
        p.push_i(place.at.hex as i32);
        p.host(hw::TILE_DISTANCE);
        p.push_i(hexes);
        p.binary("lt");
        p.binary("band");
    }

    /// Locks or unlocks the door as `what` says. A door inside the map is not
    /// locked while the player is on it.
    fn turn_the_key(
        &mut self,
        p: &mut Proc,
        door: &FormKey,
        people: &[&DoorHours],
        sides: &[FormKey],
        what: u32,
    ) {
        let Some(lock) = self.lock_state(door) else {
            return;
        };
        let end = p.label();
        let locks = p.label();
        p.branch_false(&end, |p| p.fetch_local(what));
        unless_is(p, what, UNLOCK, &locks);
        p.branch_false(&end, |p| {
            self.get_global(p, lock);
            p.push_i(0);
            p.binary("ne");
        });
        self.set_global(p, lock, 0);
        for side in sides {
            self.lock_side(p, side, false);
        }
        p.jump(&end);
        p.place(&locks);
        p.branch_false(&end, |p| {
            self.get_global(p, lock);
            p.push_i(1);
            p.binary("ne");
        });
        if !self.ctx.module.lock_pairs.contains_key(door) {
            self.unless_shut_in(p, people, &end);
        }
        self.set_global(p, lock, 1);
        for side in sides {
            self.lock_side(p, side, true);
        }
        p.place(&end);
    }

    /// Jumps to `label` when the player may be behind the door. Which side is
    /// inside is not known, so it is locked only when they come from another
    /// map, by a way they can leave by. The entry is run too when a game saved
    /// on this map is loaded: then, and while they are here, the lock waits.
    fn unless_shut_in(&mut self, p: &mut Proc, people: &[&DoorHours], label: &str) {
        let numbers = self.ctx.numbers;
        let state = people.first().and_then(|h| numbers.global(&h.state));
        let (Some(state), Some(away)) = (state, numbers.global(&away_global())) else {
            return;
        };
        let out = p.label();
        let stays = p.label();
        Self::unless_action(p, "eq", &stays);
        p.branch_false(&stays, |p| self.get_global(p, away));
        p.jump(&out);
        p.place(&stays);
        self.set_global_with(p, state, |g, p| {
            g.get_global(p, state);
            p.push_i(LOOK);
            p.binary("div");
            p.push_i(LOOK);
            p.binary("mul");
            g.get_global(p, state);
            p.push_i(COMING);
            p.binary("mod");
            p.binary("add");
            p.push_i(LOCK_LATER * COMING);
            p.binary("add");
        });
        p.jump(label);
        p.place(&out);
    }

    /// The doors inside this map that people lock: whether there is one.
    pub(super) fn has_inner_door_hours(&self, map: u32) -> bool {
        let module = self.ctx.module;
        module.door_hours.iter().any(|h| {
            !module.lock_pairs.contains_key(&h.door) && !self.sides_on(&h.door, map).is_empty()
        })
    }

    /// The player leaves a map with such a door ([`Gen::unless_shut_in`]).
    pub(super) fn leaves_the_doors(&mut self) {
        let Some(away) = self.ctx.numbers.global(&away_global()) else {
            return;
        };
        let mut p = Proc::new("map_exit_p_proc");
        self.set_global(&mut p, away, 1);
        self.asm.add(p);
    }
}
