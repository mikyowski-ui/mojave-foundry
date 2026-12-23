//! The package runner of a critter program (spec 7.2 to 7.5), from the
//! actor's [`crate::ir::ActorRun`] (task T6): `pk_tick`, called from
//! `critter_p_proc`, selects a slot every 300 ticks or when `L_EVP` is set,
//! runs the old slot's end and change events and the new one's begin
//! event on a change, then the selected slot's behaviour on the current
//! map; a hostile actor attacks the player on sight (`hostile_tick`). A
//! patrol walks its place's chain of points (`L_PHASE` the point, the
//! next within one hex of it); a travel near the player walks toward the
//! player while farther than the place's radius.
//!
//! An actor with presence copies (spec 7.6, `crate::packages` notes,
//! "Presence") also runs the presence rule ([`Gen::presence_rule`]): in
//! `map_enter_p_proc`, judged by `pk_pick` (the selection walk as a
//! procedure, before the first tick selects), and after every evaluation
//! in `pk_tick`. It shows or hides the instance by its slot's row on the
//! current map (`L_FLAGS` bit `HERE` while shown); a shown instance whose
//! slot puts it elsewhere walks to its row's door while watched (bit
//! `LEAVING`, the door in `L_GOAL`) and hides there; one that is hidden or
//! leaving runs no package behaviour.
//!
//! **Disabled instances.** An instance its groups hide (by the base's one
//! reference, or with several by the instance's own: its slot, or the
//! reference it is a presence copy of, [`Gen::push_instance_disabled`])
//! runs no package aimed at the player (a target or a place anchored on
//! the player): it neither walks up to, follows nor greets the player.
//!
//! **Completion.** The source runs a package's `End` event when the package
//! completes, not only when another package replaces it: a travel (also
//! use-item-at and find) when the actor reaches its location. Scenes chain
//! on it (a guard's travel ends and counts itself in position; a colonel's
//! walk out ends and starts the next quest). So a travel slot (not a
//! patrol) whose package has an `End` event (its own script or an
//! `OnPackageEnd` block of the actor's) runs it once in its behaviour, when
//! the actor stands within the place's radius (at least one hex) of its
//! goal, or at once for a place anchored on where it stands. It then sets
//! `L_FLAGS` bit [`locals::DONE`] and asks for a new evaluation; a later
//! switch away from the slot runs no `End` again, and the bit is cleared
//! when another slot is selected. A force-greet completes the same way
//! when its dialogue opens, or when the player starts a talk with the
//! actor while it waits, and a conversation with another actor when its
//! last line is said or no line passes (`super::conversation`). Other
//! kinds keep their
//! `End` for the switch, as before. A slot whose package has no `End` event
//! gets no code. The actor's `OnPackageDone` blocks for the package run
//! right after the `End` event at completion and never at a switch (the
//! source runs them only when the package is done); a package with such a
//! block and no `End` event completes the same way.
//!
//! **Stuck walks.** A converted room is narrower than the source's floor: a
//! counter and a row of stools leave a one-hex aisle, and a critter
//! standing in it (most often the player) leaves the walk no route, so the
//! engine starts none and the actor never arrives. A completing travel to
//! a fixed place (a hex, or a reference that never moves) therefore
//! watches its progress ([`Gen::stuck_step`]): after [`STUCK_TICKS`] on
//! one hex outside the place's radius, the actor is moved to the place
//! (`move_to`) and completes there, as the source's actor would have
//! walked round. A walk that has a route enters a new hex several times a
//! second and never trips it; travels that do not complete, patrols that
//! run no script and places that move (the player, an actor) keep their plain walk.
//!
//! **Patrol points.** A place whose patrol has `patrol_points` data runs
//! [`Gen::patrol_points_behaviour`] instead of the plain walk. `L_PHASE` is
//! `i` while the actor walks to point `i` and `count + i` once it has
//! arrived there. On arrival, once, the point's script runs (`pp_<n>`; its
//! second block says the point's topic) and `L_STUCK` takes the time its
//! idle time ends; the actor then stands until that time and goes on. A
//! point with no data is passed as in a plain patrol. While the actor is
//! restrained (`SetRestrained`, `crate::actor_state::RESTRAINED_AV`) the
//! whole behaviour waits, so a script that restrains it holds it at its
//! point until some code (its `SayToDone` block, say) clears that. A chain
//! that runs a script and does not start over ends at its last point: the
//! actor stands there, and a package with something to run at its
//! completion completes ("Completion" above). Such a chain is part of a
//! story, so its walks are watched as completing travels are ("Stuck
//! walks"), and a point on another elevation is reached the same way.
//!
//! **Once per day.** A slot whose package has the general flag "once per
//! day" (`crate::packages::ONCE_PER_DAY`) completes the same way, `End`
//! event or not, and its completion also stores the game day + 1 in the
//! slot's global (`crate::ir::actor_sub::ONCE_A_DAY`). The selection walk
//! skips the slot while that global holds today's day + 1, so the actor
//! moves on to its next package (a switch: the change event runs) and
//! takes the package up again the next day.
//!
//! **Force-greet places.** A force-greet package with a location (a fixed
//! hex or a reference) sends the actor there first: while its
//! conversation is idle and the actor stands on the place's map farther
//! than the place's radius from it, it walks there and the greeting waits
//! ([`Gen::greet_place_first`]); once there, it waits until the player
//! has stood within two hexes on its elevation for [`GREET_DWELL`], and
//! the greeting then starts as before. A conversation with another actor still approaches
//! that actor.
//!
//! **Elevations.** A walk stays on the actor's elevation. When an actor's
//! run anchors places on more than one elevation of one map (fixed hexes
//! or references that never move), a travel or guard to such a place
//! first checks the actor's elevation: on another one, the actor is moved
//! to the place (`move_to`, as a hub exit's arrival); on the same one it
//! walks as before. Its completion also needs the place's elevation. An
//! actor whose places on a map share one elevation gets no extra code.

use super::asm::Proc;
use super::generator::{Gen, Section, locals};
use super::words::{self as hw};
use crate::ir::{
    Anchor, Event, HexAt, PackageEvent, PackageKind, PatrolEnd, Place, RunSlot, RunTarget, Runner,
    Schedule, SimId, SlotPresence, Stmt,
};
use crate::lowered::Outcome;

impl Gen<'_, '_> {
    pub(crate) fn run_slots(&self) -> Vec<RunSlot> {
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
    pub(crate) fn package_event(&mut self, p: &mut Proc, package: &SimId, event: PackageEvent) {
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

    /// The actor's `OnPackageDone` blocks for the package (or for any
    /// package, when the block names none).
    fn package_done_blocks(&self, package: &SimId) -> Vec<Vec<Stmt>> {
        self.actor
            .as_ref()
            .and_then(|b| self.ctx.module.actors.get(b))
            .and_then(|a| a.script.as_ref())
            .and_then(|s| self.ctx.module.scripts.get(s))
            .map(|s| {
                s.blocks
                    .iter()
                    .filter(|b| match &b.event {
                        Event::OnPackageDone(f) => f.as_ref().is_none_or(|f| *f == package.form),
                        _ => false,
                    })
                    .map(|b| b.body.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A package's completion ("Completion" in the module notes): its `End`
    /// event, then the actor's `OnPackageDone` blocks for it, which the
    /// source runs only when the package completes, never when another
    /// package replaces it.
    pub(crate) fn package_completed(&mut self, p: &mut Proc, package: &SimId) {
        if let Some(g) = self.once_a_day(package) {
            // Done for today: the selection walk skips it until tomorrow.
            self.set_global_with(p, g, |g, p| {
                g.game_day(p);
                p.push_i(1);
                p.binary("add");
            });
        }
        self.package_event(p, package, PackageEvent::End);
        for body in self.package_done_blocks(package) {
            self.block(p, &body);
        }
    }

    /// Whether a package's completion has anything to do: an `End` event
    /// ([`Self::has_package_event`]), an `OnPackageDone` block, or the day
    /// of a once-per-day package to record.
    pub(crate) fn has_completion_event(&self, package: &SimId) -> bool {
        self.has_package_event(package, PackageEvent::End)
            || !self.package_done_blocks(package).is_empty()
            || self.once_a_day(package).is_some()
    }

    /// The global holding the day the actor's once-per-day slot of
    /// `package` last completed (`crate::packages::ONCE_PER_DAY`).
    fn once_a_day(&self, package: &SimId) -> Option<u32> {
        let base = self.actor.as_ref()?;
        let slot = self
            .run_slots()
            .iter()
            .position(|s| s.once_a_day && s.package == *package)?;
        self.ctx
            .numbers
            .global(&crate::packages::once_a_day_global(base, slot))
    }

    /// Whether a package event has anything to run: an event script of
    /// the package, or a block of the actor's script for it.
    pub(crate) fn has_package_event(&self, package: &SimId, event: PackageEvent) -> bool {
        let own = self.ctx.module.packages.get(package).is_some_and(|pk| {
            pk.events.iter().any(|(e, script)| {
                *e == event
                    && script
                        .as_ref()
                        .and_then(|s| self.ctx.module.scripts.get(s))
                        .is_some_and(|s| !s.blocks.is_empty())
            })
        });
        own || self
            .actor
            .as_ref()
            .and_then(|b| self.ctx.module.actors.get(b))
            .and_then(|a| a.script.as_ref())
            .and_then(|s| self.ctx.module.scripts.get(s))
            .is_some_and(|s| {
                s.blocks.iter().any(|b| match (&b.event, event) {
                    (Event::OnPackageStart(f), PackageEvent::Begin)
                    | (Event::OnPackageEnd(f), PackageEvent::End)
                    | (Event::OnPackageChange(f), PackageEvent::Change) => {
                        f.as_ref().is_none_or(|f| *f == package.form)
                    }
                    _ => false,
                })
            })
    }

    /// Whether the slot completes ("Completion" in the module notes): a
    /// travel that is not a patrol, a patrol that ends at its last point
    /// ([`PatrolEnd::Complete`]), a force-greet (its dialogue with the
    /// player opened, or a talk the player started while it waited), or a
    /// conversation with another actor (its last line said:
    /// `super::conversation`), whose package has an `End` event.
    pub(crate) fn completes(&self, slot: &RunSlot) -> bool {
        let travel = matches!(
            slot.kind,
            PackageKind::Travel | PackageKind::UseItemAt | PackageKind::Find
        ) && slot.runner == Runner::Travel;
        let patrol = slot.kind == PackageKind::Patrol
            && slot
                .places
                .iter()
                .any(|p| p.patrol_end == PatrolEnd::Complete);
        let talk = matches!(slot.runner, Runner::Greet | Runner::Converse);
        (travel || patrol || talk)
            && slot.fallback.is_none()
            && self.has_completion_event(&slot.package)
    }

    /// Whether any slot of the actor completes.
    fn any_completes(&self, slots: &[RunSlot]) -> bool {
        slots.iter().any(|s| self.completes(s))
    }

    /// The completion test of a completing slot on one of its places
    /// (module notes, "Completion"): once, when the goal is reached, the
    /// `DONE` bit, the `End` event and a new evaluation.
    fn completion(&mut self, p: &mut Proc, slot: &RunSlot, place: &Place) {
        if !place.patrol.is_empty() {
            return;
        }
        let skip = p.label();
        Self::unless_flag(p, locals::DONE, false, &skip);
        let goal = p.temp();
        self.anchor_hex(p, &place.anchor);
        p.store_local(goal);
        let reached = p.label();
        // A place anchored on where it stands (-1) is reached at once.
        p.branch_false(&reached, |p| {
            p.fetch_local(goal);
            p.push_i(0);
            p.binary("ge");
        });
        let radius = place.radius.max(1) as i32;
        let cross = self.cross_elevation(place);
        if let Some(elevation) = cross {
            p.branch_false(&skip, |p| {
                p.host(hw::SELF_OBJ);
                p.host(hw::ELEVATION);
                p.push_i(i32::from(elevation));
                p.binary("eq");
            });
        }
        let fixed = matches!(place.anchor, Anchor::Hex(_))
            || self.anchor_elevation(&place.anchor).is_some();
        let far = p.label();
        p.branch_false(if fixed { &far } else { &skip }, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::TILE_NUM);
            p.fetch_local(goal);
            p.host(hw::TILE_DISTANCE);
            p.push_i(radius);
            p.binary("le");
        });
        p.place(&reached);
        self.flag_bit(p, locals::DONE, true);
        self.package_completed(p, &slot.package);
        self.set_local(p, locals::EVP, 1);
        if fixed {
            p.jump(&skip);
            p.place(&far);
            self.stuck_step(p, goal, cross);
        }
        p.place(&skip);
    }

    /// A completing walk to a fixed place that makes no progress ("Stuck
    /// walks" in the module notes): `L_GOAL` holds the hex the actor stood
    /// on when last seen and `L_STUCK` the game time it was first seen
    /// there (a value up to [`LEAVE_TRIES`] is a leaving instance's walk
    /// count: no time). After [`STUCK_TICKS`] on one hex, still outside the
    /// place's radius, the actor is moved to the goal in the temporary
    /// `goal` (on `elevation`, else its own), and its completion test
    /// passes on the next tick.
    fn stuck_step(&mut self, p: &mut Proc, goal: u32, elevation: Option<u8>) {
        let moved_on = p.label();
        let end = p.label();
        p.branch_false(&moved_on, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::TILE_NUM);
            p.push_i(locals::GOAL as i32);
            p.host(hw::LOCAL_VAR);
            p.binary("eq");
        });
        p.branch_false(&moved_on, |p| {
            p.push_i(locals::STUCK as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(LEAVE_TRIES);
            p.binary("gt");
        });
        // On the same hex since `L_STUCK`: long enough?
        p.branch_false(&end, |p| {
            p.host(hw::GAME_TIME);
            p.push_i(locals::STUCK as i32);
            p.host(hw::LOCAL_VAR);
            p.binary("sub");
            p.push_i(STUCK_TICKS);
            p.binary("ge");
        });
        p.host(hw::SELF_OBJ);
        p.fetch_local(goal);
        match elevation {
            Some(e) => p.push_i(i32::from(e)),
            None => {
                p.host(hw::SELF_OBJ);
                p.host(hw::ELEVATION);
            }
        }
        p.host_stmt(hw::MOVE_TO);
        self.set_local(p, locals::STUCK, 0);
        p.jump(&end);
        // A new hex (or no time yet): remember it and when.
        p.place(&moved_on);
        self.set_local_with(p, locals::GOAL, |_, p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::TILE_NUM);
        });
        self.set_local_with(p, locals::STUCK, |_, p| p.host(hw::GAME_TIME));
        p.place(&end);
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

    /// The elevation of a fixed anchor: a hex, or a reference that never
    /// moves. `None` for anchors that move or have no place.
    fn anchor_elevation(&self, anchor: &Anchor) -> Option<u8> {
        match anchor {
            Anchor::Hex(at) => Some(at.elevation),
            Anchor::Ref(r) => self
                .ctx
                .numbers
                .slots
                .get(r)
                .filter(|s| !s.mobile)
                .and_then(|s| s.placed.as_ref())
                .map(|o| o.elevation),
            _ => None,
        }
    }

    /// The elevation a place's fixed anchor stands on, when the actor's
    /// run uses more than one elevation of that map (module notes,
    /// "Elevations"); `None` otherwise, and the place keeps its plain
    /// same-elevation walk and test.
    fn cross_elevation(&self, place: &Place) -> Option<u8> {
        let elevation = self.anchor_elevation(&place.anchor)?;
        let spans = self.run_slots().iter().any(|slot| {
            slot.places.iter().any(|other| {
                other.map == place.map
                    && self
                        .anchor_elevation(&other.anchor)
                        .is_some_and(|e| e != elevation)
            })
        });
        spans.then_some(elevation)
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
        let goal = Self::patrol_goal(p, &points);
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

    /// The hex of the point `L_PHASE` names, in a new temporary; out of
    /// range, the first point's, and `L_PHASE` is 0 again.
    fn patrol_goal(p: &mut Proc, points: &[i32]) -> u32 {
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
        goal
    }

    /// A patrol with data at its points (module notes, "Patrol points").
    fn patrol_points_behaviour(&mut self, p: &mut Proc, slot: &RunSlot, place: &Place) {
        let points: Vec<i32> = place.patrol.iter().map(|at| at.hex as i32).collect();
        let count = points.len() as i32;
        let last = points.len() - 1;
        let loop_to = (place.patrol_loop as usize).min(last);
        let elevation = place.patrol[0].elevation;
        let scripts = self.point_scripts();
        let skip = p.label();
        self.when_restrained(p, |g, p| {
            // Held on its way: the hold is no stuck walk.
            p.branch_false(&skip, |p| {
                p.push_i(locals::PHASE as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(count);
                p.binary("lt");
            });
            g.set_local(p, locals::STUCK, 0);
            p.jump(&skip);
        });
        let phase_is = |p: &mut Proc, value: i32| {
            p.push_i(locals::PHASE as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(value);
            p.binary("eq");
        };
        // Standing at point L_PHASE - count: on to the next when its time
        // is over.
        let walking = p.label();
        p.branch_false(&walking, |p| {
            p.push_i(locals::PHASE as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(count);
            p.binary("ge");
        });
        p.branch_false(&skip, |p| {
            p.host(hw::GAME_TIME);
            p.push_i(locals::STUCK as i32);
            p.host(hw::LOCAL_VAR);
            p.binary("ge");
        });
        let onward = p.label();
        let left = p.label();
        p.branch_false(&onward, |p| phase_is(p, count + last as i32));
        if place.patrol_end == PatrolEnd::Loop {
            self.set_local(p, locals::PHASE, loop_to as i32);
            p.jump(&left);
        } else {
            if place.patrol_end == PatrolEnd::Complete && self.completes(slot) {
                Self::unless_flag(p, locals::DONE, false, &skip);
                self.flag_bit(p, locals::DONE, true);
                self.package_completed(p, &slot.package);
                self.set_local(p, locals::EVP, 1);
            }
            p.jump(&skip);
        }
        p.place(&onward);
        self.set_local_with(p, locals::PHASE, |_, p| {
            p.push_i(locals::PHASE as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(count - 1);
            p.binary("sub");
        });
        p.place(&left);
        self.set_local(p, locals::STUCK, 0);
        p.place(&walking);
        let goal = Self::patrol_goal(p, &points);
        // Arrived?
        let walk = p.label();
        p.branch_false(&walk, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::ELEVATION);
            p.push_i(i32::from(elevation));
            p.binary("eq");
        });
        p.branch_false(&walk, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::TILE_NUM);
            p.fetch_local(goal);
            p.host(hw::TILE_DISTANCE);
            p.push_i(1);
            p.binary("le");
        });
        for (i, data) in place.patrol_points.iter().enumerate() {
            let next = p.label();
            p.branch_false(&next, |p| phase_is(p, i as i32));
            if data.is_empty() && (i < last || place.patrol_end == PatrolEnd::Loop) {
                // Nothing to do there: on to the next, as a plain patrol.
                let to = if i < last { i + 1 } else { loop_to };
                self.set_local(p, locals::PHASE, to as i32);
                p.push_i(points[to]);
                p.store_local(goal);
                p.jump(&walk);
            } else {
                // The state first: a script that ends the package or
                // restrains the actor finds it arrived.
                self.set_local(p, locals::PHASE, count + i as i32);
                self.set_local_with(p, locals::STUCK, |_, p| {
                    p.host(hw::GAME_TIME);
                    p.push_i(data.idle as i32);
                    p.binary("add");
                });
                if let Some(n) = data
                    .script
                    .as_ref()
                    .and_then(|s| scripts.iter().position(|x| x == s))
                {
                    p.call_stmt(&point_proc(n));
                }
                p.jump(&skip);
            }
            p.place(&next);
        }
        p.place(&walk);
        if place.patrol_points.iter().any(|d| d.script.is_some()) {
            self.stuck_step(p, goal, Some(elevation));
        }
        Self::walk_to(p, goal, i32::from(slot.run));
        p.place(&skip);
    }

    /// Runs `body`, which jumps away, while the running actor is
    /// restrained; nothing for an actor no code restrains.
    fn when_restrained(&mut self, p: &mut Proc, body: impl FnOnce(&mut Self, &mut Proc)) {
        let av = crate::actor_state::RESTRAINED_AV;
        if !self.state_known(&None, av) {
            return;
        }
        let held = p.temp();
        p.push_i(0);
        p.store_local(held);
        self.with_state(
            p,
            &None,
            av,
            |g, p, index| {
                g.get_global(p, index);
                p.store_local(held);
            },
            |_, _| {},
        );
        let free = p.label();
        p.branch_false(&free, |p| p.fetch_local(held));
        body(self, p);
        p.place(&free);
    }

    /// The scripts the actor runs at patrol points, in id order.
    fn point_scripts(&self) -> Vec<SimId> {
        self.actor
            .as_ref()
            .map(|b| crate::packages::patrol_scripts(self.ctx.module, b))
            .unwrap_or_default()
            .into_iter()
            .collect()
    }

    /// One procedure per patrol point script ([`point_proc`]), its blocks in
    /// order.
    fn point_procedures(&mut self) {
        let (owner, section) = (self.scope.owner.clone(), self.scope.section);
        self.scope.section = Some(Section::Scripts);
        for (n, id) in self.point_scripts().into_iter().enumerate() {
            let Some(script) = self.ctx.module.scripts.get(&id).cloned() else {
                continue;
            };
            self.scope.owner = script.editor_id.clone();
            let mut p = Proc::new(&point_proc(n));
            self.scope.temps.clear();
            for block in &script.blocks {
                self.block(&mut p, &block.body);
                self.count_in(Section::Scripts, Outcome::Compiled, "block");
            }
            self.asm.add(p);
        }
        self.scope.owner = owner;
        self.scope.section = section;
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

    fn place_behaviour(
        &mut self,
        p: &mut Proc,
        slot: &RunSlot,
        place: &Place,
        evaluated: Option<u32>,
    ) {
        let run = i32::from(slot.run);
        match slot.runner {
            Runner::Travel | Runner::Guard if !place.patrol_points.is_empty() => {
                self.patrol_points_behaviour(p, slot, place);
            }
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
                if let Some(elevation) = self.cross_elevation(place) {
                    // On another elevation of the map: no walk reaches it
                    // (module notes, "Elevations"), so the actor is moved.
                    // Never yank an actor across elevations on a cached slot
                    // before re-evaluating: a script `MoveTo` onto another
                    // elevation without `evp` would otherwise be undone on the
                    // very next tick.
                    let same = p.label();
                    p.branch_false(&same, |p| {
                        p.host(hw::SELF_OBJ);
                        p.host(hw::ELEVATION);
                        p.push_i(i32::from(elevation));
                        p.binary("ne");
                    });
                    if let Some(ev) = evaluated {
                        let fresh = p.label();
                        p.branch_false(&fresh, |p| {
                            p.fetch_local(ev);
                            p.push_i(0);
                            p.binary("eq");
                        });
                        self.set_local(p, locals::EVP, 1);
                        p.jump(&skip);
                        p.place(&fresh);
                    }
                    p.host(hw::SELF_OBJ);
                    p.fetch_local(goal);
                    p.push_i(i32::from(elevation));
                    p.host_stmt(hw::MOVE_TO);
                    p.jump(&skip);
                    p.place(&same);
                }
                Self::walk_to(p, goal, run);
                p.place(&skip);
            }
            Runner::Sandbox => {
                // Every 100 to 300 ticks (L_PHASE), one of the candidates;
                // when the slot starts (L_PHASE 0) it first stands that
                // long, and it starts no walk while the player is near
                // (`HOLD_HEXES`): the engine's talk walks to where a
                // person stands when clicked and does not follow it.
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
                let first = p.temp();
                p.push_i(locals::PHASE as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(0);
                p.binary("eq");
                p.store_local(first);
                p.push_i(locals::PHASE as i32);
                p.host(hw::GAME_TIME);
                p.push_i(100);
                p.push_i(300);
                p.host(hw::RANDOM);
                p.binary("add");
                p.host(hw::SET_LOCAL_VAR);
                p.branch_false(&skip, |p| {
                    p.fetch_local(first);
                    p.unary("not");
                });
                Self::unless_player_away(p, &skip);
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
            Runner::Follow | Runner::Wait | Runner::None | Runner::Converse | Runner::Greet => {}
        }
    }

    /// A force-greet whose package has a location (module notes,
    /// "Force-greet places"): while its conversation is idle and the actor
    /// stands on the place's map (and, for a fixed hex, its elevation)
    /// farther than the place's radius (at least one hex) from its anchor,
    /// the actor walks there and `label` skips the start of the greeting;
    /// there, `label` skips it too until the player has stood within
    /// [`super::conversation::NEAR_HEXES`] on its elevation for
    /// [`GREET_DWELL`] (the idle conversation's time local holds when). The source's actor goes to the
    /// location first and greets the player who comes to it there. A place anchored on the player or on where the actor
    /// stands, or a patrol, adds nothing.
    fn greet_place_first(&mut self, p: &mut Proc, slot: &RunSlot, label: &str) {
        let Some((state, time)) = self.cv_local else {
            return;
        };
        let run = i32::from(slot.run);
        let mut any = false;
        for place in &slot.places {
            if !place.patrol.is_empty()
                || place.exit_to.is_some()
                || matches!(place.anchor, Anchor::Player | Anchor::Current)
            {
                continue;
            }
            let Some(map) = self.ctx.numbers.map_number(&place.map) else {
                continue;
            };
            any = true;
            let next = p.label();
            p.branch_false(&next, |p| {
                p.push_i(state as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(0);
                p.binary("eq");
            });
            p.branch_false(&next, |p| {
                p.host(hw::CUR_MAP_INDEX);
                p.push_i(map as i32);
                p.binary("eq");
            });
            if let Anchor::Hex(at) = &place.anchor {
                let elevation = i32::from(at.elevation);
                p.branch_false(&next, |p| {
                    p.host(hw::SELF_OBJ);
                    p.host(hw::ELEVATION);
                    p.push_i(elevation);
                    p.binary("eq");
                });
            }
            let goal = p.temp();
            self.anchor_hex(p, &place.anchor);
            p.store_local(goal);
            p.branch_false(&next, |p| {
                p.fetch_local(goal);
                p.push_i(0);
                p.binary("ge");
            });
            let radius = place.radius.max(1) as i32;
            let there = p.label();
            p.branch_false(&there, |p| {
                p.host(hw::SELF_OBJ);
                p.host(hw::TILE_NUM);
                p.fetch_local(goal);
                p.host(hw::TILE_DISTANCE);
                p.push_i(radius);
                p.binary("gt");
            });
            Self::walk_to(p, goal, run);
            p.jump(label);
            // At its place, it greets the player who comes up to it
            // (within the two hexes its approach stops at); until then it
            // waits there. Not the wider talk range: a talk the player
            // starts from there must come first, or the greeting's
            // dialogue request would open a second dialogue after it.
            p.place(&there);
            let beside = p.label();
            Self::unless_player_beside(p, &beside);
            self.set_local(p, time, 0);
            p.jump(label);
            p.place(&beside);
            // Beside it: the greeting waits `GREET_DWELL` first, so that a
            // player who walked up to talk starts that dialogue first (it
            // is then the greeting); one who stays is greeted.
            let armed = p.label();
            p.branch_false(&armed, |p| {
                p.push_i(time as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(0);
                p.binary("eq");
            });
            self.set_local_with(p, time, |_, p| {
                p.host(hw::GAME_TIME);
                p.push_i(GREET_DWELL);
                p.binary("add");
            });
            p.jump(label);
            p.place(&armed);
            p.branch_false(&next, |p| {
                p.host(hw::GAME_TIME);
                p.push_i(time as i32);
                p.host(hw::LOCAL_VAR);
                p.binary("lt");
            });
            p.jump(label);
            p.place(&next);
        }
        if any {
            self.count_in(
                Section::Packages,
                Outcome::Compiled,
                "force-greet with a location: the actor walks there before greeting",
            );
        }
    }

    /// Jumps to `label` while the player stands within
    /// [`super::conversation::NEAR_HEXES`] of the actor on its elevation.
    fn unless_player_beside(p: &mut Proc, label: &str) {
        Self::unless_player_within(p, super::conversation::NEAR_HEXES, label);
    }

    /// Jumps to `label` while the player stands within [`HOLD_HEXES`] of
    /// the actor on its elevation.
    fn unless_player_away(p: &mut Proc, label: &str) {
        Self::unless_player_within(p, HOLD_HEXES, label);
    }

    fn unless_player_within(p: &mut Proc, hexes: i32, label: &str) {
        let away = p.label();
        p.branch_false(&away, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::ELEVATION);
            p.host(hw::DUDE_OBJ);
            p.host(hw::ELEVATION);
            p.binary("eq");
        });
        p.branch_false(&away, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::DUDE_OBJ);
            p.host(hw::TILE_DISTANCE_OBJS);
            p.push_i(hexes);
            p.binary("le");
        });
        p.jump(label);
        p.place(&away);
    }

    /// `L_FLAGS` with `mask` set (`on`) or cleared.
    pub(crate) fn flag_bit(&mut self, p: &mut Proc, mask: i32, on: bool) {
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

    fn behave(&mut self, p: &mut Proc, slot: &RunSlot, evaluated: Option<u32>) {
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
        if matches!(slot.runner, Runner::Converse | Runner::Greet) {
            let not_yet = p.label();
            if slot.runner == Runner::Greet {
                self.greet_place_first(p, slot, &not_yet);
            }
            self.start_slot_conversation(p, slot);
            p.place(&not_yet);
            return;
        }
        let completes = self.completes(slot);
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
                self.place_behaviour(p, slot, place, evaluated);
                if completes {
                    self.completion(p, slot, place);
                }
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
        let copied = self.copied();
        let has_cross_elev = slots.iter().any(|s| {
            matches!(s.runner, Runner::Travel | Runner::Guard)
                && s.places.iter().any(|pl| {
                    pl.patrol.is_empty()
                        && pl.anchor != Anchor::Player
                        && self.cross_elevation(pl).is_some()
                })
        });
        self.scope.section = Some(Section::Packages);
        let mut p = Proc::new("pk_tick");
        self.scope.temps.clear();
        let evaluated = has_cross_elev.then(|| {
            let ev = p.temp();
            p.keep(ev);
            p.push_i(0);
            p.store_local(ev);
            ev
        });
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
        if let Some(ev) = evaluated {
            p.push_i(1);
            p.store_local(ev);
        }
        self.set_local(&mut p, locals::EVP, 0);
        self.set_local_with(&mut p, locals::NEXT, |_, p| {
            p.host(hw::GAME_TIME);
            p.push_i(300);
            p.binary("add");
        });
        let selected = p.temp();
        if copied {
            p.call(PICK);
            p.store_local(selected);
        } else {
            self.select_walk(&mut p, &slots, selected);
        }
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
                if g.completes(slot) {
                    // A completed slot ran its End already; a conversation
                    // still talking runs it at its last line.
                    let ended = p.label();
                    Self::unless_flag(p, locals::DONE, false, &ended);
                    if slot.runner == Runner::Converse {
                        g.skip_while_talking(p, &ended);
                    }
                    g.package_event(p, &slot.package, PackageEvent::End);
                    p.place(&ended);
                } else {
                    g.package_event(p, &slot.package, PackageEvent::End);
                }
                g.package_event(p, &slot.package, PackageEvent::Change);
                g.leave(p, slot);
            },
        );
        self.reset_slot_conversation(&mut p);
        self.set_local_with(&mut p, locals::PKG, |_, p| p.fetch_local(selected));
        self.publish_package(&mut p, selected);
        self.set_local(&mut p, locals::PHASE, 0);
        self.set_local(&mut p, locals::STUCK, 0);
        if self.any_completes(&slots) {
            self.flag_bit(&mut p, locals::DONE, false);
        }
        self.slot_switch(
            &mut p,
            |p| p.fetch_local(selected),
            &slots,
            |g, p, slot| g.package_event(p, &slot.package, PackageEvent::Begin),
        );
        p.place(&same);
        if copied {
            // Where it belongs now (spec 7.6), at every evaluation.
            self.presence_rule(&mut p, false);
        }
        p.place(&behave);
        // An instance the presence rule hides, or one on its way out,
        // runs no package behaviour.
        let after = p.label();
        if copied {
            Self::unless_flag(&mut p, locals::HERE, true, &after);
            Self::unless_flag(&mut p, locals::LEAVING, false, &after);
        }
        self.slot_switch(
            &mut p,
            |p| {
                p.push_i(locals::PKG as i32);
                p.host(hw::LOCAL_VAR);
            },
            &slots,
            |g, p, slot| {
                // A disabled instance (its groups hide it) runs no package
                // aimed at the player: it neither walks up to nor follows
                // the player it is not there for.
                let skip = p.label();
                if Self::aimed_at_player(slot) && g.push_instance_disabled(p) {
                    let t = p.temp();
                    p.store_local(t);
                    p.branch_false(&skip, |p| {
                        p.fetch_local(t);
                        p.unary("not");
                    });
                }
                g.behave(p, slot, evaluated);
                p.place(&skip);
            },
        );
        if copied {
            p.place(&after);
            self.leave_step(&mut p);
        }
        self.asm.add(p);
        self.point_procedures();
        true
    }

    /// The selection walk (spec 7.2): the script package when one is set,
    /// else the first slot whose schedule holds and whose condition passes;
    /// its ordinal (0 none) into the temporary `selected`.
    fn select_walk(&mut self, p: &mut Proc, slots: &[RunSlot], selected: u32) {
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
            self.schedule_false(p, &slot.schedule, &next);
            if slot.once_a_day
                && let Some(g) = self.actor.as_ref().and_then(|b| {
                    self.ctx
                        .numbers
                        .global(&crate::packages::once_a_day_global(b, i))
                })
            {
                // Completed today (`crate::packages::ONCE_PER_DAY`).
                p.branch_false(&next, |p| {
                    p.push_i(g as i32);
                    p.host(hw::GLOBAL_VAR);
                    p.host(hw::GAME_TIME);
                    p.push_i(864_000);
                    p.binary("div");
                    p.push_i(1);
                    p.binary("add");
                    p.binary("ne");
                });
            }
            self.cond_false(p, &slot.condition, &next);
            p.push_i(i as i32 + 1);
            p.store_local(selected);
            p.jump(&chosen);
            p.place(&next);
            p.release(mark);
        }
        p.place(&chosen);
    }

    /// The actor's run when it has presence copies (spec 7.6): its maps,
    /// its idle rows and its slots' rows.
    pub(crate) fn copied_run(&self) -> Option<&crate::ir::ActorRun> {
        let run = self.ctx.module.runs.get(self.actor.as_ref()?)?;
        (!run.presence.is_empty() && run.idle.len() == run.presence.len()).then_some(run)
    }

    /// Whether this program's actor has presence copies with presence
    /// rows (spec 7.6).
    pub(crate) fn copied(&self) -> bool {
        self.copied_run().is_some()
    }

    /// `pk_pick`, the selection walk as a procedure returning the slot
    /// ordinal (0 none), for an actor with presence copies: its map entry
    /// judges by it before the first tick selects.
    pub fn pick_procedure(&mut self) -> bool {
        if !self.copied() {
            return false;
        }
        let slots = self.run_slots();
        if slots.is_empty() {
            return false;
        }
        // The program's own report scope is kept for what follows.
        let (owner, section) = (self.scope.owner.clone(), self.scope.section);
        self.scope.section = Some(Section::Packages);
        let mut p = Proc::with_result(PICK);
        self.scope.temps.clear();
        let result = p.result_slot().unwrap_or(0);
        self.select_walk(&mut p, &slots, result);
        self.asm.add(p);
        self.scope.owner = owner;
        self.scope.section = section;
        true
    }

    /// Shows the instance (spec 7.6): one not yet shown first moves, at map
    /// entry onto `row.enter`, while watched onto `row.arrive`.
    fn presence_here(&mut self, p: &mut Proc, row: &SlotPresence, entering: bool) {
        let shown = p.label();
        let arrive = p.label();
        if entering {
            // Saved while it was leaving (the player left the map before
            // it reached its door): it counts as away, so it arrives at
            // its row's entry like any other returning instance instead
            // of staying wherever its walk out stopped.
            let check = p.label();
            Self::unless_flag(p, locals::LEAVING, true, &check);
            p.jump(&arrive);
            p.place(&check);
        }
        Self::unless_flag(p, locals::HERE, false, &shown);
        p.place(&arrive);
        if let Some(at) = if entering { row.enter } else { row.arrive } {
            Self::move_self(p, at);
        }
        self.flag_bit(p, locals::HERE, true);
        p.place(&shown);
        self.flag_bit(p, locals::LEAVING, false);
        Self::visibility(p, false);
        if let Some(g) = self.seen_global() {
            self.set_global_with(p, g, |_, p| {
                p.host(hw::CUR_MAP_INDEX);
                p.push_i(1);
                p.binary("add");
            });
        }
    }

    /// The global of the map the player last saw this actor on
    /// ([`crate::actor_state::SEEN_AV`]), when it has one.
    fn seen_global(&self) -> Option<u32> {
        let base = self.actor.as_ref()?;
        let [only] = self.ctx.module.actors.get(base)?.placements.as_slice() else {
            return None;
        };
        self.ctx.numbers.global(&crate::actor_state::av_global(
            only,
            crate::actor_state::SEEN_AV,
        ))
    }

    /// Hides the instance (spec 7.6). While watched, a shown instance with
    /// a door to leave by walks there first ([`Gen::leave_step`]); at map
    /// entry it is moved onto that door, hidden, so that it reappears
    /// there.
    fn presence_gone(&mut self, p: &mut Proc, row: &SlotPresence, entering: bool) {
        match row.door {
            Some(door) if !entering => {
                let hidden = p.label();
                let end = p.label();
                Self::unless_flag(p, locals::HERE, true, &hidden);
                self.set_local(p, locals::GOAL, door.hex as i32);
                self.set_local(p, locals::STUCK, 0);
                self.flag_bit(p, locals::LEAVING, true);
                p.jump(&end);
                p.place(&hidden);
                Self::visibility(p, true);
                p.place(&end);
            }
            door => {
                if let Some(at) = door {
                    Self::move_self(p, at);
                }
                Self::visibility(p, true);
                self.flag_bit(p, locals::HERE | locals::LEAVING, false);
            }
        }
    }

    /// The presence rule of an actor with copies (spec 7.6), in
    /// `map_enter_p_proc` (`entering`, judged by a fresh selection) and at
    /// every package evaluation (by the selected slot): a dead instance is
    /// left as it lies; with the shared dead global set, or a group hiding
    /// the actor, the instance hides; a presence move then decides alone
    /// (shown on its map, where [`Gen::presence_check`] put it, hidden
    /// elsewhere); otherwise it shows when the slot (or, with none, the
    /// idle row) puts the actor on the current map, and hides, or leaves by
    /// its door, when the slot puts it elsewhere.
    pub(crate) fn presence_rule(&mut self, p: &mut Proc, entering: bool) {
        let Some(run) = self.copied_run().cloned() else {
            return;
        };
        let reference = self
            .actor
            .as_ref()
            .and_then(|b| self.ctx.module.actors.get(b))
            .and_then(|a| match a.placements.as_slice() {
                [only] => Some(only.clone()),
                _ => None,
            });
        let end = p.label();
        // A dead instance stays as it lies.
        let alive = p.label();
        p.branch_false(&alive, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::CRITTER_STATE);
            p.push_i(1);
            p.binary("band");
        });
        p.jump(&end);
        p.place(&alive);
        let hide = p.label();
        if let Some(d) = reference
            .as_ref()
            .and_then(|r| self.ctx.numbers.global(&crate::numbering::derived::dead(r)))
        {
            let t = p.temp();
            self.get_global(p, d);
            p.store_local(t);
            let living = p.label();
            p.branch_false(&living, |p| p.fetch_local(t));
            self.flag_bit(p, locals::HERE | locals::LEAVING, false);
            p.jump(&hide);
            p.place(&living);
        }
        // A group hiding the instance: by the base's one reference, or, with
        // several placements, by the instance's own reference (its slot or
        // the copy it is, `Gen::push_instance_disabled`).
        if self.push_instance_disabled(p) {
            let t = p.temp();
            p.store_local(t);
            let enabled = p.label();
            p.branch_false(&enabled, |p| p.fetch_local(t));
            p.jump(&hide);
            p.place(&enabled);
        }
        // A presence move decides alone: shown on its map, hidden elsewhere
        // (`Gen::presence_check` has moved the instance there).
        if let Some(g) = self.own_presence() {
            let t = p.temp();
            self.get_global(p, g);
            p.store_local(t);
            let packages = p.label();
            p.branch_false(&packages, |p| p.fetch_local(t));
            let elsewhere = p.label();
            p.branch_false(&elsewhere, |p| {
                p.fetch_local(t);
                p.push_i(crate::package_bus::at::MAP_UNIT);
                p.binary("div");
                p.host(hw::CUR_MAP_INDEX);
                p.binary("eq");
            });
            self.flag_bit(p, locals::HERE, true);
            Self::visibility(p, false);
            p.jump(&end);
            p.place(&elsewhere);
            self.flag_bit(p, locals::HERE | locals::LEAVING, false);
            p.jump(&hide);
            p.place(&packages);
        }
        let selected = p.temp();
        if entering {
            if self.run_slots().is_empty() {
                p.push_i(0);
            } else {
                p.call(PICK);
            }
        } else {
            p.push_i(locals::PKG as i32);
            p.host(hw::LOCAL_VAR);
        }
        p.store_local(selected);
        for (i, map) in run.presence.iter().enumerate() {
            let Some(number) = self.ctx.numbers.map_number(map) else {
                continue;
            };
            let next = p.label();
            p.branch_false(&next, |p| {
                p.host(hw::CUR_MAP_INDEX);
                p.push_i(number as i32);
                p.binary("eq");
            });
            let idle = run.idle[i].clone();
            // The slots whose row here differs from the idle one, by row.
            let mut groups: Vec<(SlotPresence, Vec<i32>)> = Vec::new();
            for (k, slot) in run.slots.iter().enumerate() {
                let Some(row) = slot.presence.iter().find(|r| r.map == *map) else {
                    continue;
                };
                if *row == idle {
                    continue;
                }
                match groups.iter_mut().find(|(r, _)| r == row) {
                    Some((_, list)) => list.push(k as i32 + 1),
                    None => groups.push((row.clone(), vec![k as i32 + 1])),
                }
            }
            for (row, ordinals) in groups {
                let skip = p.label();
                p.branch_false(&skip, |p| {
                    for (n, ordinal) in ordinals.iter().enumerate() {
                        p.fetch_local(selected);
                        p.push_i(*ordinal);
                        p.binary("eq");
                        if n > 0 {
                            p.binary("bor");
                        }
                    }
                });
                self.presence_row(p, &row, entering);
                p.jump(&end);
                p.place(&skip);
            }
            self.presence_row(p, &idle, entering);
            p.jump(&end);
            p.place(&next);
        }
        p.jump(&end);
        p.place(&hide);
        Self::visibility(p, true);
        p.place(&end);
    }

    /// Pushes 1 when the groups of the running instance hide it, with
    /// several placed references: the instance is a reference's when it is
    /// its presence copy (on a map other than the reference's own, placed
    /// on the copy's hex: `L_ANCHOR`, its hex at its first run) or its slot
    /// (`L_SLOT`) is the reference's; an instance of no reference in a group reads 0. A
    /// presence copy of a reference in no group reads 1: nothing shows it
    /// (the copies of an actor with several placements have no presence
    /// rule). False, with nothing pushed, when no own reference is in a
    /// group or has a copy.
    pub(crate) fn push_disabled_by_slot(&mut self, p: &mut Proc) -> bool {
        if self.actor.is_none() || !self.scope.has_self {
            return false;
        }
        let own: Vec<OwnInstance> = self
            .own_references()
            .iter()
            .filter_map(|r| {
                // A reference no code names has no slot; its copies are
                // still told apart by their hex.
                let k = self.ctx.numbers.slots.get(r).map(|s| s.k);
                let list = self.memberships(r);
                let home = self
                    .ctx
                    .facts
                    .placement
                    .of_reference(r)
                    .find(|o| !o.presence)
                    .map(|o| o.map_number);
                let copies: Vec<(u32, u32)> = self
                    .copy_places(r)
                    .into_iter()
                    .filter(|(m, _, _)| Some(*m) != home)
                    .map(|(m, hex, _)| (m, hex))
                    .collect();
                let any = (k.is_some() && !list.is_empty()) || !copies.is_empty();
                any.then_some((k, copies, list))
            })
            .collect();
        if own.is_empty() {
            return false;
        }
        let result = p.temp();
        p.push_i(0);
        p.store_local(result);
        let end = p.label();
        for (k, copies, list) in own {
            let next = p.label();
            let mine = p.label();
            for (m, hex) in copies {
                let other = p.label();
                p.branch_false(&other, |p| {
                    p.host(hw::CUR_MAP_INDEX);
                    p.push_i(m as i32);
                    p.binary("eq");
                });
                p.branch_false(&other, |p| {
                    p.push_i(locals::ANCHOR as i32);
                    p.host(hw::LOCAL_VAR);
                    p.push_i(hex as i32);
                    p.binary("eq");
                });
                p.jump(&mine);
                p.place(&other);
            }
            match k {
                Some(k) if !list.is_empty() => {
                    p.branch_false(&next, |p| {
                        p.push_i(locals::SLOT as i32);
                        p.host(hw::LOCAL_VAR);
                        p.push_i(k as i32);
                        p.binary("eq");
                    });
                    if self.push_hidden(p, &list) {
                        p.store_local(result);
                    }
                    p.jump(&end);
                }
                _ => p.jump(&next),
            }
            p.place(&mine);
            // A copy: by its reference's groups; with none, nothing ever
            // shows it (it is written hidden and no state of its own
            // switches it), so it counts as hidden.
            if !self.push_hidden(p, &list) {
                p.push_i(1);
            }
            p.store_local(result);
            p.jump(&end);
            p.place(&next);
        }
        p.place(&end);
        p.fetch_local(result);
        true
    }

    /// Whether a slot's package is aimed at the player: it follows, faces
    /// or greets the player, or one of its places is anchored on the
    /// player.
    fn aimed_at_player(slot: &RunSlot) -> bool {
        slot.target == Some(RunTarget::Player)
            || slot.places.iter().any(|pl| pl.anchor == Anchor::Player)
    }

    /// Pushes 1 when the running instance's groups hide it: by the base's
    /// one placed reference, or by its slot with several. False, with
    /// nothing pushed, when no group decides.
    pub(crate) fn push_instance_disabled(&mut self, p: &mut Proc) -> bool {
        let only = self
            .actor
            .as_ref()
            .and_then(|b| self.ctx.module.actors.get(b))
            .and_then(|a| match a.placements.as_slice() {
                [only] => Some(only.clone()),
                _ => None,
            });
        match only {
            Some(reference) => {
                let list = self.memberships(&reference);
                self.push_hidden(p, &list)
            }
            None => self.push_disabled_by_slot(p),
        }
    }

    /// One row: shown or hidden. A row that leaves the actor where it is
    /// ([`SlotPresence::stays`]) shows it on the map it was last seen on,
    /// where it stands, and hides it at once on any other; before it was
    /// seen anywhere the row's own rule holds.
    fn presence_row(&mut self, p: &mut Proc, row: &SlotPresence, entering: bool) {
        let end = p.label();
        if row.stays
            && let Some(g) = self.seen_global()
        {
            let unseen = p.label();
            let elsewhere = p.label();
            let there = SlotPresence {
                enter: None,
                arrive: None,
                door: None,
                ..row.clone()
            };
            p.branch_false(&unseen, |p| self.get_global(p, g));
            p.branch_false(&elsewhere, |p| {
                self.get_global(p, g);
                p.host(hw::CUR_MAP_INDEX);
                p.push_i(1);
                p.binary("add");
                p.binary("eq");
            });
            self.presence_here(p, &there, entering);
            p.jump(&end);
            p.place(&elsewhere);
            self.presence_gone(p, &there, entering);
            p.jump(&end);
            p.place(&unseen);
        }
        if row.here {
            self.presence_here(p, row, entering);
        } else {
            self.presence_gone(p, row, entering);
        }
        p.place(&end);
    }

    /// Each tick of an instance on its way out (spec 7.6, `L_FLAGS` bit
    /// [`locals::LEAVING`]): within [`crate::packages::DOOR_RADIUS`] of the
    /// door in `L_GOAL`, or after [`LEAVE_TRIES`] walks that did not get it
    /// there, it hides; otherwise, when not busy, it walks there.
    fn leave_step(&mut self, p: &mut Proc) {
        let skip = p.label();
        let gone = p.label();
        Self::unless_flag(p, locals::LEAVING, true, &skip);
        let far = p.label();
        p.branch_false(&far, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::TILE_NUM);
            p.push_i(locals::GOAL as i32);
            p.host(hw::LOCAL_VAR);
            p.host(hw::TILE_DISTANCE);
            p.push_i(crate::packages::DOOR_RADIUS as i32);
            p.binary("le");
        });
        p.jump(&gone);
        p.place(&far);
        let trying = p.label();
        p.branch_false(&trying, |p| {
            p.push_i(locals::STUCK as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(LEAVE_TRIES);
            p.binary("ge");
        });
        p.jump(&gone);
        p.place(&trying);
        p.branch_false(&skip, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::ANIM_BUSY);
            p.unary("not");
        });
        self.set_local_with(p, locals::STUCK, |_, p| {
            p.push_i(locals::STUCK as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(1);
            p.binary("add");
        });
        p.host(hw::SELF_OBJ);
        p.push_i(locals::GOAL as i32);
        p.host(hw::LOCAL_VAR);
        p.push_i(0);
        p.host(hw::ANIMATE_MOVE_OBJ_TO_TILE);
        p.jump(&skip);
        p.place(&gone);
        Self::visibility(p, true);
        self.flag_bit(p, locals::HERE | locals::LEAVING, false);
        p.place(&skip);
    }
}

/// The procedure of the actor's `n`-th patrol point script.
fn point_proc(n: usize) -> String {
    format!("pp_{}", n + 1)
}

/// The selection procedure of an actor with presence copies.
const PICK: &str = "pk_pick";

/// A sandboxing actor starts no walk while the player stands this many
/// hexes from it or nearer, on its elevation (spec 7.3): one beyond the
/// engine's talk distance (a talk from 9 hexes or more first walks to
/// where the person stood when clicked, and fails when it has moved on).
pub const HOLD_HEXES: i32 = 10;

/// One placed reference of a critter program with several, for telling
/// which its instance is: its slot ordinal (none when no code names it),
/// its presence copies elsewhere (map number, hex) and its groups' rules.
type OwnInstance = (Option<u32>, Vec<(u32, u32)>, Vec<(SimId, bool)>);

/// Game ticks (a tenth of a second each) a force-greet waiting at its
/// location lets the player stand beside it before it greets (three
/// seconds): a player who walked up to talk starts that dialogue first.
pub const GREET_DWELL: i32 = 30;

/// The walks toward its door after which a leaving instance hides where it
/// stands (a door it cannot reach).
const LEAVE_TRIES: i32 = 4;

/// Game ticks (a tenth of a second each) a completing walk to a fixed place
/// may stand on one hex, outside the place's radius, before the actor is
/// moved there ("Stuck walks" in the module notes): five seconds. A walk
/// that has a route enters a new hex several times a second.
pub const STUCK_TICKS: i32 = 50;
