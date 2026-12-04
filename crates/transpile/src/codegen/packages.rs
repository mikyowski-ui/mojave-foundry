//! The package runner of a critter program (spec 7.2 to 7.5), from the
//! actor's [`crate::ir::ActorRun`] (task T6): `pk_tick`, called from
//! `critter_p_proc`, selects a slot every 300 ticks or when `L_EVP` is set,
//! runs the old slot's end and change events and the new one's begin
//! event on a change, then the selected slot's behaviour on the current
//! map; a hostile actor attacks the player on sight (`hostile_tick`). A
//! patrol walks its place's chain of points (`L_PHASE` the point, the
//! next within one hex of it); a travel near the player walks toward the
//! player while farther than the place's radius.

use super::asm::Proc;
use super::generator::{Gen, Section, locals};
use super::words::{self as hw};
use crate::ir::{
    Anchor, Event, HexAt, PackageEvent, Place, RunSlot, RunTarget, Runner, Schedule, SimId, Stmt,
};
use crate::lowered::Outcome;

impl Gen<'_, '_> {
    fn run_slots(&self) -> Vec<RunSlot> {
        self.actor
            .as_ref()
            .and_then(|b| self.ctx.module.runs.get(b))
            .map(|r| r.slots.clone())
            .unwrap_or_default()
    }

    /// Whether the actor attacks the player on sight (spec 7.5).
    pub fn hostile(&self) -> bool {
        self.actor
            .as_ref()
            .and_then(|b| self.ctx.module.runs.get(b))
            .is_some_and(|r| r.combat.hostile)
    }

    /// `critter_add_trait(self_obj, 1, 6, team)` (object trait, team
    /// number; the engine skips it when the team is unchanged): the actor's
    /// faction team (spec 7.5), when it has one. The word's result is
    /// popped.
    pub fn set_team(&mut self, p: &mut Proc) {
        let Some(team) = self
            .actor
            .as_ref()
            .and_then(|b| crate::packages::team_number(self.ctx.module, b))
        else {
            return;
        };
        p.host(hw::SELF_OBJ);
        p.push_i(1);
        p.push_i(6);
        p.push_i(team);
        p.host_stmt(hw::CRITTER_ADD_TRAIT);
        self.count_in(Section::Packages, Outcome::Compiled, "");
    }

    /// `obj_can_see_obj(self, player)` (its own perception test) starts
    /// combat with `attack_setup` (E23).
    pub fn hostile_tick(&mut self, p: &mut Proc) {
        let skip = p.label();
        p.branch_false(&skip, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::DUDE_OBJ);
            p.host(hw::OBJ_CAN_SEE_OBJ);
        });
        p.host(hw::SELF_OBJ);
        p.host(hw::DUDE_OBJ);
        p.host(hw::ATTACK_SETUP);
        p.place(&skip);
        self.count_in(Section::Packages, Outcome::Compiled, "");
    }

    /// Jumps to `label` unless the schedule holds now (spec 7.2).
    fn schedule_false(&mut self, p: &mut Proc, schedule: &Schedule, label: &str) {
        if schedule.hour >= 0 {
            let duration = if schedule.duration_hours <= 0 {
                24
            } else {
                schedule.duration_hours.min(24)
            };
            let hour = i32::from(schedule.hour);
            p.branch_false(label, |p| {
                p.host(hw::GAME_TIME_HOUR);
                p.push_i(100);
                p.binary("div");
                p.push_i(24 - hour);
                p.binary("add");
                p.push_i(24);
                p.binary("mod");
                p.push_i(duration);
                p.binary("lt");
            });
        }
        if schedule.month >= 0 {
            let month = i32::from(schedule.month) + 1;
            p.branch_false(label, |p| {
                p.host(hw::GET_MONTH);
                p.push_i(month);
                p.binary("eq");
            });
        }
        if schedule.day_of_week >= 0 {
            let day = i32::from(schedule.day_of_week);
            p.branch_false(label, |p| {
                p.host(hw::GAME_TIME);
                p.push_i(864_000);
                p.binary("div");
                p.push_i(7);
                p.binary("mod");
                p.push_i(day);
                p.binary("eq");
            });
        }
        if schedule.date > 0 {
            let date = i32::from(schedule.date);
            p.branch_false(label, |p| {
                p.host(hw::GET_DAY);
                p.push_i(date);
                p.binary("eq");
            });
        }
    }

    /// The event scripts and blocks of one package event.
    fn package_event(&mut self, p: &mut Proc, package: &SimId, event: PackageEvent) {
        let events = self
            .ctx
            .module
            .packages
            .get(package)
            .map(|pk| pk.events.clone())
            .unwrap_or_default();
        for (e, script) in events {
            if e != event {
                continue;
            }
            let body = script
                .as_ref()
                .and_then(|s| self.ctx.module.scripts.get(s))
                .and_then(|s| s.blocks.first())
                .map(|b| b.body.clone());
            if let Some(body) = body {
                self.block(p, &body);
            }
        }
        let script = self
            .actor
            .as_ref()
            .and_then(|b| self.ctx.module.actors.get(b))
            .and_then(|a| a.script.clone());
        let blocks: Vec<Vec<Stmt>> = script
            .as_ref()
            .and_then(|s| self.ctx.module.scripts.get(s))
            .map(|s| {
                s.blocks
                    .iter()
                    .filter(|b| match (&b.event, event) {
                        (Event::OnPackageStart(f), PackageEvent::Begin)
                        | (Event::OnPackageEnd(f), PackageEvent::End)
                        | (Event::OnPackageChange(f), PackageEvent::Change) => {
                            f.as_ref().is_none_or(|f| *f == package.form)
                        }
                        _ => false,
                    })
                    .map(|b| b.body.clone())
                    .collect()
            })
            .unwrap_or_default();
        for body in blocks {
            self.block(p, &body);
        }
    }

    /// A switch on the value `value` pushes, over the slots (1-based).
    fn slot_switch(
        &mut self,
        p: &mut Proc,
        value: impl Fn(&mut Proc),
        slots: &[RunSlot],
        mut body: impl FnMut(&mut Self, &mut Proc, &RunSlot),
    ) {
        let end = p.label();
        for (i, slot) in slots.iter().enumerate() {
            let mark = p.mark();
            let next = p.label();
            p.branch_false(&next, |p| {
                value(p);
                p.push_i(i as i32 + 1);
                p.binary("eq");
            });
            body(self, p, slot);
            p.jump(&end);
            p.place(&next);
            p.release(mark);
        }
        p.place(&end);
    }

    /// Walks toward the hex in the temporary `goal` when not there and not
    /// busy.
    fn walk_to(p: &mut Proc, goal: u32, run: i32) {
        let skip = p.label();
        p.branch_false(&skip, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::TILE_NUM);
            p.fetch_local(goal);
            p.binary("ne");
        });
        p.branch_false(&skip, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::ANIM_BUSY);
            p.unary("not");
        });
        p.host(hw::SELF_OBJ);
        p.fetch_local(goal);
        p.push_i(run);
        p.host(hw::ANIMATE_MOVE_OBJ_TO_TILE);
        p.place(&skip);
    }

    /// Pushes the anchor's hex, or -1 when it has none (stand).
    fn anchor_hex(&mut self, p: &mut Proc, anchor: &Anchor) {
        match anchor {
            Anchor::Hex(at) => p.push_i(at.hex as i32),
            Anchor::Editor => {
                p.push_i(locals::ANCHOR as i32);
                p.host(hw::LOCAL_VAR);
            }
            Anchor::Current => p.push_i(-1),
            Anchor::Player => {
                p.host(hw::DUDE_OBJ);
                p.host(hw::TILE_NUM);
            }
            Anchor::Ref(r) => {
                let static_hex = self
                    .ctx
                    .numbers
                    .slots
                    .get(r)
                    .filter(|s| !s.mobile)
                    .and_then(|s| s.placed.as_ref())
                    .map(|o| o.hex);
                match static_hex {
                    Some(hex) => p.push_i(hex as i32),
                    None => {
                        let t = p.temp();
                        self.slot_object(p, r);
                        p.store_local(t);
                        let none = p.label();
                        let end = p.label();
                        p.branch_false(&none, |p| p.fetch_local(t));
                        p.fetch_local(t);
                        p.host(hw::TILE_NUM);
                        p.jump(&end);
                        p.place(&none);
                        p.push_i(-1);
                        p.place(&end);
                    }
                }
            }
        }
    }

    /// A patrol (spec 7.3): walks to point `L_PHASE` of the place's chain;
    /// within one hex of it, goes on to the next, after the last to the
    /// point the chain loops back to.
    fn patrol_behaviour(p: &mut Proc, place: &Place, run: i32) {
        let points: Vec<i32> = place.patrol.iter().map(|at| at.hex as i32).collect();
        let count = points.len();
        let next_of = |i: usize| {
            if i + 1 < count {
                i + 1
            } else {
                (place.patrol_loop as usize).min(count - 1)
            }
        };
        let goal = p.temp();
        p.push_i(points[0]);
        p.store_local(goal);
        // goal = points[L_PHASE]; out of range: the first point.
        let picked = p.label();
        for (i, &hex) in points.iter().enumerate().skip(1) {
            let next = p.label();
            p.branch_false(&next, |p| {
                p.push_i(locals::PHASE as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(i as i32);
                p.binary("eq");
            });
            p.push_i(hex);
            p.store_local(goal);
            p.jump(&picked);
            p.place(&next);
        }
        p.push_i(locals::PHASE as i32);
        p.push_i(0);
        p.host(hw::SET_LOCAL_VAR);
        p.place(&picked);
        // Arrived: the next point.
        let walk = p.label();
        p.branch_false(&walk, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::TILE_NUM);
            p.fetch_local(goal);
            p.host(hw::TILE_DISTANCE);
            p.push_i(1);
            p.binary("le");
        });
        let advanced = p.label();
        for (i, _) in points.iter().enumerate() {
            let next = p.label();
            p.branch_false(&next, |p| {
                p.push_i(locals::PHASE as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(i as i32);
                p.binary("eq");
            });
            let to = next_of(i);
            p.push_i(locals::PHASE as i32);
            p.push_i(to as i32);
            p.host(hw::SET_LOCAL_VAR);
            p.push_i(points[to]);
            p.store_local(goal);
            p.jump(&advanced);
            p.place(&next);
        }
        p.place(&advanced);
        p.place(&walk);
        Self::walk_to(p, goal, run);
    }

    /// Travel to the player: walks toward the player's tile while farther
    /// than the place's radius (at least one hex).
    fn to_player(p: &mut Proc, place: &Place, run: i32) {
        let goal = p.temp();
        let skip = p.label();
        p.branch_false(&skip, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::DUDE_OBJ);
            p.host(hw::TILE_DISTANCE_OBJS);
            p.push_i(place.radius.max(1) as i32);
            p.binary("gt");
        });
        p.host(hw::DUDE_OBJ);
        p.host(hw::TILE_NUM);
        p.store_local(goal);
        Self::walk_to(p, goal, run);
        p.place(&skip);
    }

    fn place_behaviour(&mut self, p: &mut Proc, slot: &RunSlot, place: &Place) {
        let run = i32::from(slot.run);
        match slot.runner {
            Runner::Travel | Runner::Guard if place.patrol.len() >= 2 => {
                Self::patrol_behaviour(p, place, run);
            }
            Runner::Travel | Runner::Guard if place.anchor == Anchor::Player => {
                Self::to_player(p, place, run);
            }
            Runner::Travel | Runner::Guard => {
                let goal = p.temp();
                self.anchor_hex(p, &place.anchor);
                p.store_local(goal);
                let skip = p.label();
                p.branch_false(&skip, |p| {
                    p.fetch_local(goal);
                    p.push_i(0);
                    p.binary("ge");
                });
                Self::walk_to(p, goal, run);
                p.place(&skip);
            }
            Runner::Sandbox => {
                // Every 100 to 300 ticks (L_PHASE), one of the candidates.
                let skip = p.label();
                p.branch_false(&skip, |p| {
                    p.host(hw::GAME_TIME);
                    p.push_i(locals::PHASE as i32);
                    p.host(hw::LOCAL_VAR);
                    p.binary("ge");
                });
                p.branch_false(&skip, |p| {
                    p.host(hw::SELF_OBJ);
                    p.host(hw::ANIM_BUSY);
                    p.unary("not");
                });
                p.push_i(locals::PHASE as i32);
                p.host(hw::GAME_TIME);
                p.push_i(100);
                p.push_i(300);
                p.host(hw::RANDOM);
                p.binary("add");
                p.host(hw::SET_LOCAL_VAR);
                let goal = p.temp();
                if place.candidates.is_empty() {
                    self.anchor_hex(p, &place.anchor);
                    p.store_local(goal);
                    self.count_in(
                        Section::Packages,
                        Outcome::Fallback,
                        "sandbox with no walkable candidates: stays at its anchor",
                    );
                } else {
                    let draw = p.temp();
                    p.push_i(1);
                    p.push_i(place.candidates.len() as i32);
                    p.host(hw::RANDOM);
                    p.store_local(draw);
                    for (i, at) in place.candidates.iter().enumerate() {
                        let next = p.label();
                        p.branch_false(&next, |p| {
                            p.fetch_local(draw);
                            p.push_i(i as i32 + 1);
                            p.binary("eq");
                        });
                        p.push_i(at.hex as i32);
                        p.store_local(goal);
                        p.place(&next);
                    }
                }
                p.branch_false(&skip, |p| {
                    p.fetch_local(goal);
                    p.push_i(0);
                    p.binary("ge");
                });
                p.host(hw::SELF_OBJ);
                p.fetch_local(goal);
                p.push_i(run);
                p.host(hw::ANIMATE_MOVE_OBJ_TO_TILE);
                p.place(&skip);
            }
            Runner::Follow | Runner::Wait | Runner::None => {}
        }
    }

    /// `L_FLAGS` with `mask` set (`on`) or cleared.
    fn flag_bit(&mut self, p: &mut Proc, mask: i32, on: bool) {
        self.set_local_with(p, locals::FLAGS, |_, p| {
            p.push_i(locals::FLAGS as i32);
            p.host(hw::LOCAL_VAR);
            if on {
                p.push_i(mask);
                p.binary("bor");
            } else {
                p.push_i(!mask);
                p.binary("band");
            }
        });
    }

    /// Jumps to `label` unless `L_FLAGS` has `mask` (`set`) or lacks it.
    fn unless_flag(p: &mut Proc, mask: i32, set: bool, label: &str) {
        p.branch_false(label, |p| {
            p.push_i(locals::FLAGS as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(mask);
            p.binary("band");
            if !set {
                p.unary("not");
            }
        });
    }

    /// `set_obj_visibility(self, hidden)`.
    fn visibility(p: &mut Proc, hidden: bool) {
        p.host(hw::SELF_OBJ);
        p.push_i(i32::from(hidden));
        p.host(hw::SET_OBJ_VISIBILITY);
    }

    /// `move_to(self, hex, elevation)`.
    fn move_self(p: &mut Proc, at: HexAt) {
        p.host(hw::SELF_OBJ);
        p.push_i(at.hex as i32);
        p.push_i(i32::from(at.elevation));
        p.host_stmt(hw::MOVE_TO);
    }

    /// A hub exit place on the home map (`packages` notes, "Hubs"): unless
    /// already away, walks to the exit; within the place's radius of it,
    /// hides and is away.
    fn exit_behaviour(&mut self, p: &mut Proc, slot: &RunSlot, place: &Place) {
        let Anchor::Hex(at) = place.anchor else {
            return;
        };
        let done = p.label();
        Self::unless_flag(p, locals::AWAY, false, &done);
        let goal = p.temp();
        p.push_i(at.hex as i32);
        p.store_local(goal);
        let walk = p.label();
        p.branch_false(&walk, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::TILE_NUM);
            p.fetch_local(goal);
            p.host(hw::TILE_DISTANCE);
            p.push_i(place.radius as i32);
            p.binary("le");
        });
        Self::visibility(p, true);
        self.flag_bit(p, locals::AWAY, true);
        p.jump(&done);
        p.place(&walk);
        Self::walk_to(p, goal, i32::from(slot.run));
        p.place(&done);
    }

    /// A presence copy's arrival from a hub exit: unless shown already,
    /// moves to the arrival hex and shows itself.
    fn arrive(&mut self, p: &mut Proc, at: HexAt) {
        let done = p.label();
        Self::unless_flag(p, locals::HERE, false, &done);
        Self::move_self(p, at);
        Self::visibility(p, false);
        self.flag_bit(p, locals::HERE, true);
        p.place(&done);
    }

    /// When `slot` stops being selected: back from a hub exit (shown on
    /// it again), or a copy gone again (hidden), on the current map.
    fn leave(&mut self, p: &mut Proc, slot: &RunSlot) {
        for place in &slot.places {
            if place.exit_to.is_none() && place.arrive.is_none() {
                continue;
            }
            let Some(map) = self.ctx.numbers.map_number(&place.map) else {
                continue;
            };
            let skip = p.label();
            p.branch_false(&skip, |p| {
                p.host(hw::CUR_MAP_INDEX);
                p.push_i(map as i32);
                p.binary("eq");
            });
            if let (Some(_), Anchor::Hex(at)) = (&place.exit_to, &place.anchor) {
                let at = *at;
                Self::unless_flag(p, locals::AWAY, true, &skip);
                Self::move_self(p, at);
                Self::visibility(p, false);
                self.flag_bit(p, locals::AWAY, false);
            } else if place.arrive.is_some() {
                Self::unless_flag(p, locals::HERE, true, &skip);
                Self::visibility(p, true);
                self.flag_bit(p, locals::HERE, false);
            }
            p.place(&skip);
        }
    }

    fn follow(&mut self, p: &mut Proc, target: &Option<RunTarget>) {
        let t = p.temp();
        match target {
            Some(RunTarget::Ref(r)) => self.slot_object(p, r),
            _ => p.host(hw::DUDE_OBJ),
        }
        p.store_local(t);
        let skip = p.label();
        p.branch_false(&skip, |p| p.fetch_local(t));
        p.branch_false(&skip, |p| {
            p.host(hw::SELF_OBJ);
            p.fetch_local(t);
            p.host(hw::TILE_DISTANCE_OBJS);
            p.push_i(2);
            p.binary("gt");
        });
        p.branch_false(&skip, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::ANIM_BUSY);
            p.unary("not");
        });
        p.host(hw::SELF_OBJ);
        p.fetch_local(t);
        p.host(hw::TILE_NUM);
        p.host(hw::SELF_OBJ);
        p.fetch_local(t);
        p.host(hw::TILE_DISTANCE_OBJS);
        p.push_i(7);
        p.binary("gt");
        p.host(hw::ANIMATE_MOVE_OBJ_TO_TILE);
        p.place(&skip);
    }

    fn behave(&mut self, p: &mut Proc, slot: &RunSlot) {
        self.scope.owner = slot.package.form.to_string();
        if let Some(reason) = &slot.fallback {
            self.count_in(Section::Packages, Outcome::Fallback, reason);
        } else {
            self.count_in(Section::Packages, Outcome::Compiled, "");
        }
        if slot.runner == Runner::Follow {
            self.follow(p, &slot.target);
            return;
        }
        for place in &slot.places {
            let Some(map) = self.ctx.numbers.map_number(&place.map) else {
                continue;
            };
            let skip = p.label();
            p.branch_false(&skip, |p| {
                p.host(hw::CUR_MAP_INDEX);
                p.push_i(map as i32);
                p.binary("eq");
            });
            if place.exit_to.is_some() {
                self.exit_behaviour(p, slot, place);
            } else {
                if let Some(at) = place.arrive {
                    self.arrive(p, at);
                }
                self.place_behaviour(p, slot, place);
            }
            p.place(&skip);
        }
    }

    /// The runner's tick procedure `pk_tick`, when the actor has slots.
    pub fn runner(&mut self) -> bool {
        let slots = self.run_slots();
        if slots.is_empty() {
            return false;
        }
        self.scope.section = Some(Section::Packages);
        let mut p = Proc::new("pk_tick");
        self.scope.temps.clear();
        let evaluate = p.label();
        let behave = p.label();
        let by_time = p.label();
        p.branch_false(&by_time, |p| {
            p.push_i(locals::EVP as i32);
            p.host(hw::LOCAL_VAR);
        });
        p.jump(&evaluate);
        p.place(&by_time);
        p.branch_false(&behave, |p| {
            p.host(hw::GAME_TIME);
            p.push_i(locals::NEXT as i32);
            p.host(hw::LOCAL_VAR);
            p.binary("ge");
        });
        p.place(&evaluate);
        self.set_local(&mut p, locals::EVP, 0);
        self.set_local_with(&mut p, locals::NEXT, |_, p| {
            p.host(hw::GAME_TIME);
            p.push_i(300);
            p.binary("add");
        });
        let selected = p.temp();
        let chosen = p.label();
        let none_scripted = p.label();
        p.branch_false(&none_scripted, |p| {
            p.push_i(locals::SCRIPTPKG as i32);
            p.host(hw::LOCAL_VAR);
        });
        p.push_i(locals::SCRIPTPKG as i32);
        p.host(hw::LOCAL_VAR);
        p.store_local(selected);
        p.jump(&chosen);
        p.place(&none_scripted);
        for (i, slot) in slots.iter().enumerate() {
            if slot.script_only {
                // Selected only while a script holds it.
                continue;
            }
            self.scope.owner = slot.package.form.to_string();
            let mark = p.mark();
            let next = p.label();
            self.schedule_false(&mut p, &slot.schedule, &next);
            self.cond_false(&mut p, &slot.condition, &next);
            p.push_i(i as i32 + 1);
            p.store_local(selected);
            p.jump(&chosen);
            p.place(&next);
            p.release(mark);
        }
        p.place(&chosen);
        let same = p.label();
        p.branch_false(&same, |p| {
            p.fetch_local(selected);
            p.push_i(locals::PKG as i32);
            p.host(hw::LOCAL_VAR);
            p.binary("ne");
        });
        self.slot_switch(
            &mut p,
            |p| {
                p.push_i(locals::PKG as i32);
                p.host(hw::LOCAL_VAR);
            },
            &slots,
            |g, p, slot| {
                g.package_event(p, &slot.package, PackageEvent::End);
                g.package_event(p, &slot.package, PackageEvent::Change);
                g.leave(p, slot);
            },
        );
        self.set_local_with(&mut p, locals::PKG, |_, p| p.fetch_local(selected));
        self.publish_package(&mut p, selected);
        self.set_local(&mut p, locals::PHASE, 0);
        self.set_local(&mut p, locals::STUCK, 0);
        self.slot_switch(
            &mut p,
            |p| p.fetch_local(selected),
            &slots,
            |g, p, slot| g.package_event(p, &slot.package, PackageEvent::Begin),
        );
        p.place(&same);
        p.place(&behave);
        self.slot_switch(
            &mut p,
            |p| {
                p.push_i(locals::PKG as i32);
                p.host(hw::LOCAL_VAR);
            },
            &slots,
            |g, p, slot| g.behave(p, slot),
        );
        self.asm.add(p);
        true
    }
}
