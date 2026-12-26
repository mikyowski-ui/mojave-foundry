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
//! leaving runs no package behaviour. With several placed references of
//! the base, each reference with copies has rows, a dead global, a presence
//! move and a last seen map of its own (contracts 14.30): its instances,
//! the original and its copies, know themselves by its slot (`L_SLOT`,
//! found from the hex each was placed on). An instance of a reference with
//! no copy runs no presence rule.
//! An instance that is not shown runs no `GameMode` block
//! ([`Gen::unless_running`], contracts 14.51).
//!
//! **Several references** (contracts 14.50). Where the references of a base
//! have places of their own ([`RunSlot::own`]), a slot's behaviour on a map
//! is one per place, chosen by the hex the instance was placed on
//! (`L_ANCHOR`; no slot number, which only some programs know). A sandbox
//! near the editor location, the crowds' package, is one behaviour for all:
//! who stays put goes by `L_ANCHOR` alone, and who wanders draws from hexes
//! of its own ([`Gen::shared_sandbox`]), fewer each in a large crowd.
//!
//! **Disabled instances.** An instance its groups hide (by the base's one
//! reference, or with several by the instance's own, its slot:
//! [`Gen::push_instance_disabled`])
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
//! second and never trips it. A way longer than the engine finds a route for
//! is walked by points first ([`Gen::or_by_points`]), and on ground where
//! there are such ways the jump waits [`IN_VIEW_TICKS`] longer while the
//! player is near. Travels that do not complete, patrols that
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
//! **Elevations.** A walk stays on the actor's elevation. Where an actor
//! can stand on more than one elevation of a map ([`Gen::storeys`]: its
//! places there, where it and its copies are placed, where a script moves
//! it), a slot with a place on a known elevation ([`Gen::storey`]) first
//! checks the actor's: on another one, the actor is moved to the place
//! (`move_to`, as a hub exit's arrival); on the same one it walks as
//! before. A travel's completion also needs the place's elevation. A move
//! back to where the actor itself is placed waits while the player is
//! near, as a sandbox's walks do. An actor with one elevation on a map
//! gets no extra code there.
//!
//! **Followers.** A walk does not take the stairs either, so a slot that
//! follows somebody puts the actor beside that one
//! (`critter_attempt_placement`) when that one is on another elevation
//! ([`Gen::follow`]): the player, or another person who lives and is shown
//! (contracts 14.211). A map the player enters shows the follower's copy
//! beside him too, not where the copy was placed ([`Gen::presence_row`]).
//! Such a follower is no member of the party: he takes no orders and no
//! companion's place, and stays behind when the slot ends. Who guards the
//! player instead ([`RunSlot::guards`]) takes the stairs with him and no
//! door, and is on his side in a fight (`guards`, contracts 14.116).

use std::collections::BTreeSet;

use super::asm::Proc;
use super::generator::{Gen, Section, locals};
use super::words::{self as hw};
use crate::ir::{
    Anchor, Company, Event, FormKey, HexAt, OwnPlaces, PackageEvent, PackageKind, PatrolEnd,
    PatrolPoint, Place, ReferencePresence, RunSlot, RunTarget, Runner, Schedule, SimId,
    SlotPresence, Stmt, WayIn,
};
use crate::lowered::Outcome;
use crate::numbering::ProgramKey;

/// The points an actor walks on one storey ([`Gen::stretch_behaviour`]).
pub(super) struct Stretch<'a> {
    pub points: &'a [HexAt],
    /// What it does at each.
    pub data: &'a [PatrolPoint],
    /// What `L_PHASE` counts from here.
    pub base: i32,
    pub end: StretchEnd<'a>,
}

/// What follows the last point of a [`Stretch`].
pub(super) enum StretchEnd<'a> {
    /// The whole patrol: its end, and the point it loops to.
    Here(PatrolEnd, usize),
    /// One leg of several.
    Leg(&'a super::patrol_legs::Step),
}

impl StretchEnd<'_> {
    fn loops_to(&self, last: usize) -> Option<usize> {
        match self {
            Self::Here(PatrolEnd::Loop, to) => Some((*to).min(last)),
            _ => None,
        }
    }

    fn completes(&self) -> bool {
        matches!(self, Self::Here(PatrolEnd::Complete, _))
    }
}

/// The globals that say where somebody with copies was last.
#[derive(Debug, Clone, Copy)]
struct Trace {
    /// The map the player last saw them on ([`crate::actor_state::SEEN_AV`]).
    seen: Option<u32>,
    /// When whom a script sent off is through the door, and from which map
    /// ([`crate::actor_state::DUE_IN_AV`],
    /// [`crate::actor_state::CAME_FROM_AV`]).
    sent: Option<(u32, u32)>,
}

/// Where an instance of one of several references was placed on its map.
#[derive(Debug, Clone, Copy)]
pub(super) struct OwnSpot {
    hex: u32,
    /// Its elevation, when another of them has that hex on another one.
    storey: Option<u8>,
}

/// The hexes a sandbox draws from for the instances placed on `spots`.
#[derive(Debug)]
pub(super) struct Drawn {
    spots: Vec<OwnSpot>,
    hexes: Vec<HexAt>,
}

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
    /// One who is hidden is not here, whatever the
    /// presence rule's own notes say, and attacks no one.
    pub fn hostile_tick(&mut self, p: &mut Proc) {
        let skip = p.label();
        let me = p.temp();
        p.host(hw::SELF_OBJ);
        p.store_local(me);
        Self::unless_hidden(p, me, &skip);
        p.branch_false(&skip, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::DUDE_OBJ);
            p.host(hw::OBJ_CAN_SEE_OBJ);
        });
        self.began_it(p, me);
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
        self.let_go(p, package);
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
    /// `super::conversation`), whose package has an `End` event or is let
    /// go then (`super::let_go`).
    pub(crate) fn completes(&self, slot: &RunSlot) -> bool {
        let travel = matches!(
            slot.kind,
            PackageKind::Travel | PackageKind::UseItemAt | PackageKind::Find
        ) && slot.runner == Runner::Travel;
        let patrol = slot.kind == PackageKind::Patrol
            && if slot.legs.is_empty() {
                slot.all_places()
                    .any(|p| p.patrol_end == PatrolEnd::Complete)
            } else {
                slot.legs_loop.is_none()
            };
        let talk = matches!(slot.runner, Runner::Greet | Runner::Converse);
        let shots = slot.aim.as_ref().is_some_and(|a| a.bursts.is_some());
        (travel || patrol || talk || shots)
            && slot.fallback.is_none()
            && (slot.let_go || self.has_completion_event(&slot.package))
    }

    /// Whether any slot of the actor completes.
    fn any_completes(&self, slots: &[RunSlot]) -> bool {
        slots.iter().any(|s| self.completes(s))
    }

    /// The completion test of a completing slot on one of its places
    /// (module notes, "Completion"): once, when the goal is reached, the
    /// `DONE` bit, the `End` event and a new evaluation.
    fn completion(&mut self, p: &mut Proc, slot: &RunSlot, place: &Place) {
        // A shooter's end is its last burst (`super::shooting`).
        if !place.patrol.is_empty() || slot.runner == Runner::Shoot {
            return;
        }
        let skip = p.label();
        self.unless_it_ends(p, &slot.package, &skip);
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
            if self.goes_far() {
                // Before the player's eyes he waits longer for a way.
                p.host(hw::SELF_OBJ);
                p.host(hw::DUDE_OBJ);
                p.host(hw::TILE_DISTANCE_OBJS);
                p.push_i(IN_VIEW_HEXES);
                p.binary("le");
                p.push_i(IN_VIEW_TICKS);
                p.binary("mul");
                p.binary("sub");
            }
            p.push_i(STUCK_TICKS);
            p.binary("ge");
        });
        let asks = self.self_is_waited_for();
        self.moving(
            p,
            asks,
            |p| p.host(hw::SELF_OBJ),
            |_, p| {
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
            },
        );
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
    pub(super) fn walk_to(&mut self, p: &mut Proc, goal: u32, run: i32) {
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
        self.or_by_points(p, |p| p.fetch_local(goal), |p| p.push_i(run));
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

    /// The elevation a place lies on, when it is known: its patrol's, its
    /// fixed anchor's, its sandbox hexes', or, for where the actor itself
    /// is placed, that of its placements on the map when they share one.
    fn storey(&self, place: &Place) -> Option<u8> {
        // Where he is, on whatever elevation that is.
        if place.anchor == Anchor::Current {
            return None;
        }
        if let Some(first) = place.patrol.first() {
            return Some(first.elevation);
        }
        if place.anchor == Anchor::Editor {
            let mut own = self.own_storeys(&place.map);
            return own.pop_first().filter(|_| own.is_empty());
        }
        self.anchor_elevation(&place.anchor)
            .or_else(|| place.candidates.first().map(|at| at.elevation))
    }

    /// The elevations of a map the actor's placements stand on, its
    /// presence copies' included, or a script makes it on.
    fn own_storeys(&self, map: &str) -> BTreeSet<u8> {
        let Some(base) = self.actor.as_ref() else {
            return BTreeSet::new();
        };
        let run = self.ctx.module.runs.get(base);
        let made = run.into_iter().flat_map(|r| &r.made_on);
        let made = made.filter(|(on, _)| on == map).map(|(_, e)| *e);
        self.ctx
            .objects_by_program
            .get(&ProgramKey::Critter(base.clone()))
            .into_iter()
            .flatten()
            .map(|&i| &self.ctx.facts.placement.objects[i])
            .filter(|o| o.map == map)
            .map(|o| o.elevation)
            .chain(made)
            .collect()
    }

    /// The elevations of a map the actor can stand on: where it and its
    /// copies are placed, where its slots' places lie, and where a script
    /// moves it (`Module::moved`).
    fn storeys(&self, map: &str) -> BTreeSet<u8> {
        let mut out = self.own_storeys(map);
        for slot in &self.run_slots() {
            for place in slot.all_places().filter(|p| p.map == map) {
                out.extend(self.anchor_elevation(&place.anchor));
                out.extend(place.patrol.iter().map(|at| at.elevation));
                out.extend(place.candidates.iter().map(|at| at.elevation));
                out.extend(place.arrive.map(|at| at.elevation));
            }
            for leg in slot.legs.iter().filter(|l| l.map == map) {
                out.extend(leg.points.first().map(|at| at.elevation));
            }
        }
        for reference in self.own_references() {
            for (to, elevation) in self.ctx.module.moved.get(&reference).into_iter().flatten() {
                if to == map {
                    out.insert(*elevation);
                }
            }
        }
        out
    }

    /// The elevation of a place, when the actor can also stand on another
    /// one of that map (module notes, "Elevations"); `None` otherwise, and
    /// the place keeps its plain same-elevation walk and test.
    fn cross_elevation(&self, place: &Place) -> Option<u8> {
        let elevation = self.storey(place)?;
        self.storeys(&place.map)
            .iter()
            .any(|e| *e != elevation)
            .then_some(elevation)
    }

    /// Before a slot's behaviour at a place: an actor on another elevation
    /// than the place's is moved to the hex `goal` pushes, and `skip` ends
    /// the tick (module notes, "Elevations"). Nothing for a place with no
    /// such elevation.
    pub(super) fn change_storey(
        &mut self,
        p: &mut Proc,
        place: &Place,
        evaluated: Option<u32>,
        skip: &str,
        goal: impl FnOnce(&mut Self, &mut Proc),
    ) {
        let Some(elevation) = self.cross_elevation(place) else {
            return;
        };
        let same = p.label();
        p.branch_false(&same, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::ELEVATION);
            p.push_i(i32::from(elevation));
            p.binary("ne");
        });
        if place.anchor == Anchor::Editor {
            Self::unless_player_away(p, skip);
        }
        // Never yank an actor across elevations on a cached slot before
        // re-evaluating: a script `MoveTo` onto another elevation without
        // `evp` would otherwise be undone on the very next tick.
        if let Some(ev) = evaluated {
            let fresh = p.label();
            p.branch_false(&fresh, |p| {
                p.fetch_local(ev);
                p.push_i(0);
                p.binary("eq");
            });
            self.set_local(p, locals::EVP, 1);
            p.jump(skip);
            p.place(&fresh);
        }
        // Made ones come several at once (contracts 14.163): nobody onto
        // somebody's hex, where neither would see past the other.
        let run = self
            .actor
            .as_ref()
            .and_then(|b| self.ctx.module.runs.get(b));
        let several = run.is_some_and(|r| !r.made_on.is_empty());
        let asks = self.self_is_waited_for();
        self.moving(
            p,
            asks,
            |p| p.host(hw::SELF_OBJ),
            |g, p| {
                p.host(hw::SELF_OBJ);
                goal(g, p);
                p.push_i(i32::from(elevation));
                if several {
                    p.host(hw::CRITTER_ATTEMPT_PLACEMENT);
                    p.pop();
                } else {
                    p.host_stmt(hw::MOVE_TO);
                }
            },
        );
        p.jump(skip);
        p.place(&same);
    }

    /// Pushes the anchor's hex, or -1 when it has none (stand).
    pub(super) fn anchor_hex(&mut self, p: &mut Proc, anchor: &Anchor) {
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

    /// The storey of a patrol: moved onto its first point.
    fn patrol_storey(&mut self, p: &mut Proc, place: &Place, evaluated: Option<u32>, skip: &str) {
        let first = place.patrol[0].hex as i32;
        self.change_storey(p, place, evaluated, skip, |_, p| p.push_i(first));
    }

    /// A patrol (spec 7.3): walks to point `L_PHASE` of the place's chain;
    /// within one hex of it, goes on to the next, after the last to the
    /// point the chain loops back to.
    fn patrol_behaviour(&mut self, p: &mut Proc, place: &Place, run: i32) {
        let points: Vec<i32> = place.patrol.iter().map(|at| at.hex as i32).collect();
        let count = points.len();
        let next_of = |i: usize| {
            if i + 1 < count {
                i + 1
            } else {
                (place.patrol_loop as usize).min(count - 1)
            }
        };
        let goal = Self::patrol_goal(p, &points, 0);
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
        self.walk_to(p, goal, run);
    }

    /// The hex of the point `L_PHASE` names, in a new temporary; out of
    /// range, the first point's, and `L_PHASE` is at it (`base`) again.
    fn patrol_goal(p: &mut Proc, points: &[i32], base: i32) -> u32 {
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
                p.push_i(base + i as i32);
                p.binary("eq");
            });
            p.push_i(hex);
            p.store_local(goal);
            p.jump(&picked);
            p.place(&next);
        }
        p.push_i(locals::PHASE as i32);
        p.push_i(base);
        p.host(hw::SET_LOCAL_VAR);
        p.place(&picked);
        goal
    }

    /// A patrol with data at its points (module notes, "Patrol points").
    fn patrol_points_behaviour(&mut self, p: &mut Proc, slot: &RunSlot, place: &Place) {
        let stretch = Stretch {
            points: &place.patrol,
            data: &place.patrol_points,
            base: 0,
            end: StretchEnd::Here(place.patrol_end, place.patrol_loop as usize),
        };
        self.stretch_behaviour(p, slot, &stretch);
    }

    /// Walks a [`Stretch`]: a patrol on one map, or one leg of a patrol over
    /// several (`super::patrol_legs`).
    pub(super) fn stretch_behaviour(
        &mut self,
        p: &mut Proc,
        slot: &RunSlot,
        stretch: &Stretch<'_>,
    ) {
        let base = stretch.base;
        let points: Vec<i32> = stretch.points.iter().map(|at| at.hex as i32).collect();
        // `L_PHASE`: `base + i` on the way to point `i`, `count + i` there.
        let count = base + points.len() as i32;
        let last = points.len() - 1;
        let elevation = stretch.points[0].elevation;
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
        if let StretchEnd::Leg(step) = &stretch.end {
            self.leg_over(p, slot, step);
            p.jump(&skip);
        } else if let Some(to) = stretch.end.loops_to(last) {
            self.set_local(p, locals::PHASE, to as i32);
            p.jump(&left);
        } else {
            if stretch.end.completes() && self.completes(slot) {
                self.unless_it_ends(p, &slot.package, &skip);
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
            p.push_i(count - base - 1);
            p.binary("sub");
        });
        p.place(&left);
        self.set_local(p, locals::STUCK, 0);
        p.place(&walking);
        let goal = Self::patrol_goal(p, &points, base);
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
        for (i, data) in stretch.data.iter().enumerate() {
            let next = p.label();
            p.branch_false(&next, |p| phase_is(p, base + i as i32));
            if let StretchEnd::Leg(step) = &stretch.end {
                self.leg_reached(p, step, i);
            }
            let onward = if i < last {
                Some(i + 1)
            } else {
                stretch.end.loops_to(last)
            };
            if data.is_empty()
                && let Some(to) = onward
            {
                // Nothing to do there: on to the next, as a plain patrol.
                self.set_local(p, locals::PHASE, base + to as i32);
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
        if stretch.data.iter().any(|d| d.script.is_some()) {
            self.stuck_step(p, goal, Some(elevation));
        }
        self.walk_to(p, goal, i32::from(slot.run));
        p.place(&skip);
    }

    /// Runs `body`, which jumps away, while the running actor is
    /// restrained; nothing for an actor no code restrains.
    pub(super) fn when_restrained(
        &mut self,
        p: &mut Proc,
        body: impl FnOnce(&mut Self, &mut Proc),
    ) {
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
    pub(super) fn point_scripts(&self) -> Vec<SimId> {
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
    fn walk_to_player(&mut self, p: &mut Proc, place: &Place, run: i32) {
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
        self.walk_to(p, goal, run);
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
                let skip = p.label();
                self.patrol_storey(p, place, evaluated, &skip);
                self.patrol_points_behaviour(p, slot, place);
                p.place(&skip);
            }
            Runner::Travel | Runner::Guard if place.patrol.len() >= 2 => {
                let skip = p.label();
                self.patrol_storey(p, place, evaluated, &skip);
                self.patrol_behaviour(p, place, run);
                p.place(&skip);
            }
            Runner::Travel | Runner::Guard if place.anchor == Anchor::Player => {
                self.walk_to_player(p, place, run);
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
                self.change_storey(p, place, evaluated, &skip, |_, p| p.fetch_local(goal));
                self.walk_to(p, goal, run);
                p.place(&skip);
            }
            Runner::Shoot => self.shoot_behaviour(p, slot, place, evaluated),
            Runner::Sandbox => {
                // Every 100 to 300 ticks (L_PHASE), one of the candidates;
                // when the slot starts (L_PHASE 0) it first stands that
                // long, and in its place it starts no walk while the player is near
                // (`HOLD_HEXES`): the engine's talk walks to where a
                // person stands when clicked and does not follow it.
                let skip = p.label();
                let drawn = self.drawn.take();
                let shared = drawn.is_some();
                self.change_storey(p, place, evaluated, &skip, |g, p| {
                    match (g.anchor_elevation(&place.anchor), place.candidates.first()) {
                        (None, Some(at)) if !shared => p.push_i(at.hex as i32),
                        _ => g.anchor_hex(p, &place.anchor),
                    }
                });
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
                // Without hexes he stands, as the source's flags say.
                let current =
                    place.anchor == Anchor::Current && (shared || !place.candidates.is_empty());
                if current {
                    self.keep_the_begin(p, first);
                }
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
                // Someone away from its place (a fight, a script or a greeting
                // took it there) goes back though the player is near: it
                // would else stand in a passage for as long as the player
                // waits there for it to leave.
                let hold = p.label();
                let free = p.label();
                let home = p.temp();
                let picked = p.label();
                let mut goal = None;
                // Round his own hex he has the hexes of the map stage's
                // ground; whom something moved goes short ways round where
                // the package began, and is not held: he may have stopped
                // in a door.
                if current {
                    let own = p.label();
                    self.unless_moved_away(p, place, &own);
                    let short = p.temp();
                    Self::short_way(p, place.radius, short);
                    goal = Some(short);
                    p.jump(&picked);
                    p.place(&own);
                }
                match (
                    self.anchor_elevation(&place.anchor),
                    place.candidates.first(),
                ) {
                    (None, Some(at)) if !shared => p.push_i(at.hex as i32),
                    _ if current => {
                        self.anchor_hex(p, &Anchor::Editor);
                    }
                    // Several people: each its own (`L_ANCHOR`).
                    _ => self.anchor_hex(p, &place.anchor),
                }
                p.store_local(home);
                p.branch_false(&hold, |p| {
                    p.fetch_local(home);
                    p.push_i(0);
                    p.binary("ge");
                });
                p.branch_false(&hold, |p| {
                    p.host(hw::SELF_OBJ);
                    p.host(hw::TILE_NUM);
                    p.fetch_local(home);
                    p.host(hw::TILE_DISTANCE);
                    p.push_i(place.radius.max(AWAY_HEXES) as i32);
                    p.binary("gt");
                });
                p.jump(&free);
                p.place(&hold);
                Self::unless_player_away(p, &skip);
                p.place(&free);
                let goal = goal.unwrap_or_else(|| p.temp());
                for own in drawn.unwrap_or_default() {
                    let mark = p.mark();
                    let next = p.label();
                    Self::unless_placed(p, &own.spots, &next);
                    Self::draw(p, &own.hexes, goal);
                    p.jump(&picked);
                    p.place(&next);
                    p.release(mark);
                }
                if place.candidates.is_empty() {
                    self.anchor_hex(p, &place.anchor);
                    p.store_local(goal);
                    if !shared {
                        self.count_in(
                            Section::Packages,
                            Outcome::Fallback,
                            "sandbox with no walkable candidates: stays at its anchor",
                        );
                    }
                } else {
                    Self::draw(p, &place.candidates, goal);
                }
                p.place(&picked);
                p.branch_false(&skip, |p| {
                    p.fetch_local(goal);
                    p.push_i(0);
                    p.binary("ge");
                });
                p.host(hw::SELF_OBJ);
                p.fetch_local(goal);
                p.push_i(run);
                p.host(hw::ANIMATE_MOVE_OBJ_TO_TILE);
                // On his way there he draws again at once, not after the
                // stay a place is worth.
                if self.or_by_points(p, |p| p.fetch_local(goal), |p| p.push_i(run)) {
                    let still = p.label();
                    p.branch_false(&still, |p| self.point_taken(p));
                    self.set_local_with(p, locals::PHASE, |_, p| p.host(hw::GAME_TIME));
                    p.place(&still);
                }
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
        let wanted = |place: &Place| {
            place.patrol.is_empty()
                && place.exit_to.is_none()
                && !matches!(place.anchor, Anchor::Player | Anchor::Current)
        };
        for (stem, map) in self.place_maps(slot, wanted) {
            any = true;
            let mark = p.mark_all();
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
            self.by_reference(p, slot, &stem, |g, p, place| {
                if wanted(place) {
                    g.greet_place(p, place, (time, run), &next, label);
                }
            });
            p.place(&next);
            self.free_alternative(p, mark);
        }
        if any {
            self.count_in(
                Section::Packages,
                Outcome::Compiled,
                "force-greet with a location: the actor walks there before greeting",
            );
        }
    }

    /// [`Gen::greet_place_first`] at one place, on its map: `next` starts
    /// the greeting, `label` waits. `(time, run)`: the conversation's time
    /// local, and whether the actor runs.
    fn greet_place(
        &mut self,
        p: &mut Proc,
        place: &Place,
        (time, run): (u32, i32),
        next: &str,
        label: &str,
    ) {
        if let Anchor::Hex(at) = &place.anchor {
            let elevation = i32::from(at.elevation);
            p.branch_false(next, |p| {
                p.host(hw::SELF_OBJ);
                p.host(hw::ELEVATION);
                p.push_i(elevation);
                p.binary("eq");
            });
        }
        let goal = p.temp();
        self.anchor_hex(p, &place.anchor);
        p.store_local(goal);
        p.branch_false(next, |p| {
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
        self.walk_to(p, goal, run);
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
        p.branch_false(next, |p| {
            p.host(hw::GAME_TIME);
            p.push_i(time as i32);
            p.host(hw::LOCAL_VAR);
            p.binary("lt");
        });
        p.jump(label);
    }

    /// The hex a package round the current place begins on, kept in
    /// `L_GOAL` (a sandbox has no other use for it) when `first` is set.
    fn keep_the_begin(&mut self, p: &mut Proc, first: u32) {
        let later = p.label();
        p.branch_false(&later, |p| p.fetch_local(first));
        self.set_local_with(p, locals::GOAL, |_, p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::TILE_NUM);
        });
        p.place(&later);
    }

    /// Jumps to `label` when the package began near the actor's own hex: on
    /// its elevation, and no farther off than the place's radius.
    fn unless_moved_away(&self, p: &mut Proc, place: &Place, label: &str) {
        let moved = p.label();
        let mut storeys = self.own_storeys(&place.map);
        if let Some(own) = storeys.pop_first().filter(|_| storeys.is_empty()) {
            p.branch_false(&moved, |p| {
                p.host(hw::SELF_OBJ);
                p.host(hw::ELEVATION);
                p.push_i(i32::from(own));
                p.binary("eq");
            });
        }
        p.branch_false(&moved, |p| {
            p.push_i(locals::GOAL as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(locals::ANCHOR as i32);
            p.host(hw::LOCAL_VAR);
            p.host(hw::TILE_DISTANCE);
            p.push_i(place.radius.max(AWAY_HEXES) as i32);
            p.binary("le");
        });
        p.jump(label);
        p.place(&moved);
    }

    /// A hex round the package's begin (`L_GOAL`) into `goal`, drawn while
    /// the game runs: a way in one of the six directions, at most
    /// [`SHORT_WAY`] hexes. On one nobody can reach the engine starts no
    /// walk, and the next draw is another.
    fn short_way(p: &mut Proc, radius: u32, goal: u32) {
        p.push_i(locals::GOAL as i32);
        p.host(hw::LOCAL_VAR);
        p.push_i(0);
        p.push_i(5);
        p.host(hw::RANDOM);
        p.push_i(1);
        p.push_i(radius.clamp(1, SHORT_WAY) as i32);
        p.host(hw::RANDOM);
        p.host(hw::TILE_NUM_IN_DIRECTION);
        p.store_local(goal);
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
    pub(super) fn unless_flag(p: &mut Proc, mask: i32, set: bool, label: &str) {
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
    pub(super) fn move_self(p: &mut Proc, at: HexAt) {
        p.host(hw::SELF_OBJ);
        p.push_i(at.hex as i32);
        p.push_i(i32::from(at.elevation));
        p.host_stmt(hw::MOVE_TO);
    }

    /// A hub exit place on the home map (`packages` notes, "Hubs"): unless
    /// already away, walks to the exit; within the place's radius of it,
    /// hides and is away.
    fn exit_behaviour(
        &mut self,
        p: &mut Proc,
        slot: &RunSlot,
        place: &Place,
        evaluated: Option<u32>,
    ) {
        let Anchor::Hex(at) = place.anchor else {
            return;
        };
        let done = p.label();
        Self::unless_flag(p, locals::AWAY, false, &done);
        let goal = p.temp();
        p.push_i(at.hex as i32);
        p.store_local(goal);
        self.change_storey(p, place, evaluated, &done, |_, p| p.fetch_local(goal));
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
        self.walk_to(p, goal, i32::from(slot.run));
        p.place(&done);
    }

    /// A presence copy's arrival from a hub exit: unless shown already,
    /// moves to the arrival hex and shows itself.
    fn arrive(&mut self, p: &mut Proc, at: HexAt) {
        let done = p.label();
        Self::unless_flag(p, locals::HERE, false, &done);
        Self::move_self(p, at);
        self.show_self(p);
        self.flag_bit(p, locals::HERE, true);
        p.place(&done);
    }

    /// When `slot` stops being selected: back from a hub exit (shown on
    /// it again), or a copy gone again (hidden), on the current map.
    fn leave(&mut self, p: &mut Proc, slot: &RunSlot) {
        self.leave_guarded(p, slot);
        let crosses = |p: &Place| p.exit_to.is_some() || p.arrive.is_some();
        for (stem, map) in self.place_maps(slot, crosses) {
            let skip = p.label();
            Self::unless_on_map(p, map, &skip);
            self.unless_staying(p, &skip);
            self.by_reference(p, slot, &stem, |g, p, place| {
                if let (Some(_), Anchor::Hex(at)) = (&place.exit_to, &place.anchor) {
                    Self::unless_flag(p, locals::AWAY, true, &skip);
                    Self::move_self(p, *at);
                    g.show_self(p);
                    g.flag_bit(p, locals::AWAY, false);
                } else if place.arrive.is_some() {
                    Self::unless_flag(p, locals::HERE, true, &skip);
                    Self::visibility(p, true);
                    g.flag_bit(p, locals::HERE, false);
                }
            });
            p.place(&skip);
        }
    }

    fn follow(&mut self, p: &mut Proc, slot: &RunSlot, target: &Option<RunTarget>) {
        let t = p.temp();
        match target {
            Some(RunTarget::Ref(r)) => self.slot_object(p, r),
            _ => p.host(hw::DUDE_OBJ),
        }
        p.store_local(t);
        let skip = p.label();
        p.branch_false(&skip, |p| p.fetch_local(t));
        // Whom he follows took the stairs.
        let same = p.label();
        p.branch_false(&same, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::ELEVATION);
            p.fetch_local(t);
            p.host(hw::ELEVATION);
            p.binary("ne");
        });
        if let Some(RunTarget::Ref(_)) = target {
            // To nobody who lies dead or stands unseen on another storey.
            Self::when_dead(p, t, &skip);
            Self::unless_hidden(p, t, &skip);
        }
        Self::beside(p, t);
        p.jump(&skip);
        p.place(&same);
        if slot.guards.is_some() {
            self.side_with(p, t, !matches!(target, Some(RunTarget::Ref(_))));
        }
        let units = slot.guards.filter(|units| *units > 0);
        p.branch_false(&skip, |p| {
            p.host(hw::SELF_OBJ);
            p.fetch_local(t);
            p.host(hw::TILE_DISTANCE_OBJS);
            p.push_i(2);
            p.binary("gt");
        });
        if let Some(units) = units {
            p.branch_false(&skip, |p| {
                p.host(hw::SELF_OBJ);
                p.fetch_local(t);
                p.host(hw::TILE_DISTANCE_OBJS);
                self.push_units(p);
                p.binary("mul");
                p.push_i(units);
                p.binary("gt");
            });
        }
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
        self.or_by_points(
            p,
            |p| {
                p.fetch_local(t);
                p.host(hw::TILE_NUM);
            },
            |p| p.push_i(1),
        );
        p.place(&skip);
    }

    /// Puts the actor on a free hex beside the player ([`Self::beside`]).
    fn beside_player(p: &mut Proc) {
        let mark = p.mark();
        let t = p.temp();
        p.host(hw::DUDE_OBJ);
        p.store_local(t);
        Self::beside(p, t);
        p.release(mark);
    }

    /// Puts the actor on a free hex beside the person in local `t`, on that
    /// one's elevation (module notes, "Followers"), but on no exit: nobody
    /// passes one that is taken. Beside that one first, then a hex farther in
    /// each direction; with none free it stays where it was. Its temporaries
    /// are given back: a presence rule has one such place a package.
    fn beside(p: &mut Proc, t: u32) {
        let mark = p.mark();
        let (hex, elevation) = (p.temp(), p.temp());
        p.host(hw::SELF_OBJ);
        p.host(hw::TILE_NUM);
        p.store_local(hex);
        p.host(hw::SELF_OBJ);
        p.host(hw::ELEVATION);
        p.store_local(elevation);
        let (at, direction) = (p.temp(), p.temp());
        p.fetch_local(t);
        p.host(hw::TILE_NUM);
        p.store_local(at);
        p.push_i(0);
        p.store_local(direction);
        let (attempt, next, none, placed) = (p.label(), p.label(), p.label(), p.label());
        p.place(&attempt);
        p.branch_false(&next, |p| {
            p.host(hw::SELF_OBJ);
            p.fetch_local(at);
            p.fetch_local(t);
            p.host(hw::ELEVATION);
            p.host(hw::CRITTER_ATTEMPT_PLACEMENT);
            p.push_i(0);
            p.binary("eq");
        });
        p.branch_false(&next, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::TILE_NUM);
            p.host(hw::SELF_OBJ);
            p.host(hw::ELEVATION);
            p.push_i(super::gates::EXIT_GRID_PID);
            p.host(hw::TILE_CONTAINS_PID_OBJ);
            p.unary("not");
        });
        p.jump(&placed);
        p.place(&next);
        p.branch_false(&none, |p| {
            p.fetch_local(direction);
            p.push_i(6);
            p.binary("lt");
        });
        p.fetch_local(t);
        p.host(hw::TILE_NUM);
        p.fetch_local(direction);
        p.push_i(1);
        p.host(hw::TILE_NUM_IN_DIRECTION);
        p.store_local(at);
        p.fetch_local(direction);
        p.push_i(1);
        p.binary("add");
        p.store_local(direction);
        p.jump(&attempt);
        p.place(&none);
        p.host(hw::SELF_OBJ);
        p.fetch_local(hex);
        p.fetch_local(elevation);
        p.host_stmt(hw::MOVE_TO);
        p.place(&placed);
        p.release(mark);
    }

    fn behave(&mut self, p: &mut Proc, slot: &RunSlot, evaluated: Option<u32>) {
        self.scope.owner = slot.package.form.to_string();
        if let Some(reason) = &slot.fallback {
            self.count_in(Section::Packages, Outcome::Fallback, reason);
        } else {
            self.count_in(Section::Packages, Outcome::Compiled, "");
        }
        if slot.runner == Runner::Follow {
            self.follow_own(p, slot, evaluated);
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
        let legs_done = (!slot.legs.is_empty() || slot.round.is_some()).then(|| p.label());
        if let Some(done) = &legs_done
            && self.keeps_post(p, slot, done)
        {
            p.place(done);
            return;
        }
        if let Some(done) = &legs_done
            && self.legs_behaviour(p, slot, done)
        {
            p.place(done);
            return;
        }
        for (stem, map) in self.place_maps(slot, |_| true) {
            let mark = p.mark_all();
            let skip = p.label();
            Self::unless_on_map(p, map, &skip);
            if let Some((place, drawn)) = self.shared_sandbox(slot, &stem) {
                self.drawn = Some(drawn);
                self.behave_at(p, slot, &place, evaluated, &skip);
            } else {
                self.by_reference(p, slot, &stem, |g, p, place| {
                    g.behave_at(p, slot, place, evaluated, &skip);
                });
            }
            p.place(&skip);
            // One map's code alone runs.
            self.free_alternative(p, mark);
        }
        if let Some(done) = &legs_done {
            p.place(done);
        }
    }

    /// A slot's behaviour at one of its places, on that place's map.
    fn behave_at(
        &mut self,
        p: &mut Proc,
        slot: &RunSlot,
        place: &Place,
        evaluated: Option<u32>,
        skip: &str,
    ) {
        if place.exit_to.is_some() {
            self.unless_staying(p, skip);
            self.exit_behaviour(p, slot, place, evaluated);
            return;
        }
        if let Some(at) = place.arrive {
            self.arrive(p, at);
        }
        self.place_behaviour(p, slot, place, evaluated);
        if self.completes(slot) {
            self.completion(p, slot, place);
        }
    }

    pub(super) fn unless_on_map(p: &mut Proc, map: u32, label: &str) {
        p.branch_false(label, |p| {
            p.host(hw::CUR_MAP_INDEX);
            p.push_i(map as i32);
            p.binary("eq");
        });
    }

    /// The maps (stem, number) where the slot has a `wanted` place, its
    /// single references' included.
    fn place_maps(&self, slot: &RunSlot, wanted: impl Fn(&Place) -> bool) -> Vec<(String, u32)> {
        let mut out: Vec<(String, u32)> = Vec::new();
        for place in slot.all_places().filter(|p| wanted(p)) {
            if out.iter().any(|(stem, _)| *stem == place.map) {
                continue;
            }
            if let Some(map) = self.ctx.numbers.map_number(&place.map) {
                out.push((place.map.clone(), map));
            }
        }
        out
    }

    /// Who of the actor's references on a map the slot sends to a place or
    /// target of its own ([`RunSlot::own`]), each with the spots its
    /// instances were placed on there, and whether any other is there.
    fn own_on<'s>(
        &self,
        slot: &'s RunSlot,
        map: &str,
    ) -> (Vec<(Vec<OwnSpot>, &'s OwnPlaces)>, bool) {
        if slot.own.is_empty() {
            return (Vec::new(), true);
        }
        let placed: Vec<(FormKey, HexAt)> = self
            .own_references()
            .into_iter()
            .flat_map(|r| {
                self.ctx
                    .facts
                    .placement
                    .of_reference(&r)
                    .filter(|o| o.map == map)
                    .map(|o| HexAt {
                        elevation: o.elevation,
                        hex: o.hex,
                    })
                    .map(|at| (r.clone(), at))
                    .collect::<Vec<_>>()
            })
            .collect();
        let spots = |own: &OwnPlaces| -> Vec<OwnSpot> {
            placed
                .iter()
                .filter(|(r, _)| own.references.contains(r))
                .map(|(_, at)| OwnSpot {
                    hex: at.hex,
                    storey: placed
                        .iter()
                        .any(|(_, o)| o.hex == at.hex && o.elevation != at.elevation)
                        .then_some(at.elevation),
                })
                .collect()
        };
        let own = slot
            .own
            .iter()
            .map(|o| (spots(o), o))
            .filter(|(spots, _)| !spots.is_empty())
            .collect();
        let others = placed
            .iter()
            .any(|(r, _)| !slot.own.iter().any(|o| o.references.contains(r)));
        (own, others)
    }

    /// Jumps to `label` unless the running instance was placed on one of
    /// `spots` of the current map: which of its base's references it is,
    /// read from the hex it keeps (`L_ANCHOR`).
    fn unless_placed(p: &mut Proc, spots: &[OwnSpot], label: &str) {
        p.branch_false(label, |p| {
            for (n, spot) in spots.iter().enumerate() {
                p.push_i(locals::ANCHOR as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(spot.hex as i32);
                p.binary("eq");
                if let Some(storey) = spot.storey {
                    p.host(hw::SELF_OBJ);
                    p.host(hw::ELEVATION);
                    p.push_i(i32::from(storey));
                    p.binary("eq");
                    p.binary("band");
                }
                if n > 0 {
                    p.binary("bor");
                }
            }
        });
    }

    /// Runs `visit` for the slot's place on the map `stem`, the current
    /// one: each reference with places of its own there for its own, the
    /// others for the slot's.
    fn by_reference(
        &mut self,
        p: &mut Proc,
        slot: &RunSlot,
        stem: &str,
        mut visit: impl FnMut(&mut Self, &mut Proc, &Place),
    ) {
        let (own, others) = self.own_on(slot, stem);
        let on = |list: &[Place]| list.iter().find(|p| p.map == stem).cloned();
        let end = p.label();
        for (spots, own) in &own {
            let mark = p.mark();
            let next = p.label();
            Self::unless_placed(p, spots, &next);
            if let Some(place) = on(&own.places) {
                visit(self, p, &place);
            }
            p.jump(&end);
            p.place(&next);
            p.release(mark);
        }
        if others && let Some(place) = on(&slot.places) {
            visit(self, p, &place);
        }
        p.place(&end);
    }

    /// A sandbox whose references on a map differ only in the hexes they
    /// draw (each stays near where it is placed) runs one behaviour: the
    /// place, and each one's spots and hexes for the draw. `None` for any
    /// other slot.
    fn shared_sandbox(&self, slot: &RunSlot, stem: &str) -> Option<(Place, Vec<Drawn>)> {
        if slot.runner != Runner::Sandbox || slot.own.is_empty() {
            return None;
        }
        let on = |list: &[Place]| list.iter().find(|p| p.map == stem).cloned();
        let (own, others) = self.own_on(slot, stem);
        let mut drawn = Vec::new();
        let mut shared: Option<Place> = others.then(|| on(&slot.places)).flatten();
        if others && shared.is_none() {
            return None;
        }
        for (spots, own) in own {
            let place = on(&own.places)?;
            let like = shared.get_or_insert_with(|| Place {
                candidates: Vec::new(),
                ..place.clone()
            });
            let same = Place {
                candidates: like.candidates.clone(),
                ..place.clone()
            } == *like;
            let near_himself = matches!(place.anchor, Anchor::Editor | Anchor::Current);
            if !same || !near_himself || place.candidates.is_empty() {
                return None;
            }
            drawn.push(Drawn {
                spots,
                hexes: place.candidates,
            });
        }
        let mut shared = shared?;
        // Who does not wander stands on its own hex, which it knows
        // (`L_ANCHOR`): no table. The others' tables share a budget.
        if shared.candidates.len() <= 1 {
            shared.candidates.clear();
            drawn.retain(|own: &Drawn| own.hexes.len() > 1);
        }
        let most = (CROWD_HEXES / drawn.len().max(1)).max(CROWD_LEAST);
        for hexes in drawn
            .iter_mut()
            .map(|own| &mut own.hexes)
            .chain([&mut shared.candidates])
        {
            let n = hexes.len();
            if n > most {
                *hexes = (0..most).map(|i| hexes[i * n / most]).collect();
            }
        }
        Some((shared, drawn))
    }

    /// A follow: each reference its own target, where they differ.
    fn follow_own(&mut self, p: &mut Proc, slot: &RunSlot, evaluated: Option<u32>) {
        if slot.own.is_empty() {
            self.follow(p, slot, &slot.target);
            return;
        }
        let maps: BTreeSet<(String, u32)> = self
            .own_references()
            .iter()
            .flat_map(|r| self.ctx.facts.placement.of_reference(r))
            .map(|o| (o.map.clone(), o.map_number))
            .collect();
        let end = p.label();
        for (stem, map) in maps {
            let (own, others) = self.own_on(slot, &stem);
            let elsewhere = p.label();
            Self::unless_on_map(p, map, &elsewhere);
            for (spots, own) in own {
                let mark = p.mark();
                let next = p.label();
                Self::unless_placed(p, &spots, &next);
                if own.target.is_some() {
                    self.follow(p, slot, &own.target);
                } else if let Some(place) = own.places.iter().find(|pl| pl.map == stem) {
                    // Who guards a thing, or himself, stands there.
                    let stands = RunSlot {
                        runner: Runner::Guard,
                        ..slot.clone()
                    };
                    self.behave_at(p, &stands, place, evaluated, &end);
                }
                p.jump(&end);
                p.place(&next);
                p.release(mark);
            }
            if others {
                self.follow(p, slot, &slot.target);
            }
            p.jump(&end);
            p.place(&elsewhere);
        }
        p.place(&end);
    }

    /// Draws one of `hexes` into the temporary `goal`.
    fn draw(p: &mut Proc, hexes: &[HexAt], goal: u32) {
        let draw = p.temp();
        p.push_i(1);
        p.push_i(hexes.len() as i32);
        p.host(hw::RANDOM);
        p.store_local(draw);
        for (i, at) in hexes.iter().enumerate() {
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

    /// The runner's tick procedure `pk_tick`, when the actor has slots.
    pub fn runner(&mut self) -> bool {
        let slots = self.run_slots();
        if slots.is_empty() {
            return false;
        }
        let copied = self.copied();
        let has_cross_elev = slots.iter().any(|s| {
            (matches!(s.runner, Runner::Travel | Runner::Guard | Runner::Sandbox)
                || s.guards.is_some())
                && s.all_places()
                    .any(|pl| pl.anchor != Anchor::Player && self.cross_elevation(pl).is_some())
        });
        self.scope.section = Some(Section::Packages);
        let ended = self.ended_procedure();
        let mut p = Proc::new("pk_tick");
        self.scope.temps.clear();
        if ended {
            p.call_stmt(super::let_go::ENDED);
        }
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
        let (held, chosen) = (p.label(), p.label());
        let can_be_held = self.held_by_talk(&mut p, &held);
        if copied {
            p.call(PICK);
            p.store_local(selected);
        } else {
            self.select_walk(&mut p, &slots, selected);
        }
        if can_be_held {
            // In a talk between two people: the package he has, and the
            // choice again at the next tick.
            p.jump(&chosen);
            p.place(&held);
            self.set_local(&mut p, locals::EVP, 1);
            p.push_i(locals::PKG as i32);
            p.host(hw::LOCAL_VAR);
            p.store_local(selected);
            p.place(&chosen);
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
        self.unless_held_again(&mut p, selected, &same);
        self.slot_switch(
            &mut p,
            |p| p.fetch_local(selected),
            &slots,
            |g, p, slot| g.package_event(p, &slot.package, PackageEvent::Begin),
        );
        p.place(&same);
        if copied {
            // Where it belongs now (spec 7.6), at every evaluation.
            self.presence_rule(&mut p, Judged::Selected);
        }
        p.place(&behave);
        self.legs_step(&mut p, Judged::Selected);
        // An instance the presence rule hides, or one on its way out,
        // runs no package behaviour.
        let after = p.label();
        if copied {
            self.unless_here(&mut p, &after);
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
    pub(super) fn select_walk(&mut self, p: &mut Proc, slots: &[RunSlot], selected: u32) {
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

    /// Who of the program's actor has presence copies (spec 7.6), with its
    /// maps and rows: its one placed reference, or, with several, each of
    /// them that has copies (contracts 14.30), told apart by its slot.
    pub(super) fn copied_runs(&self) -> Vec<CopiedRun> {
        let Some(base) = &self.actor else {
            return Vec::new();
        };
        let module = self.ctx.module;
        let (Some(run), Some(actor)) = (module.runs.get(base), module.actors.get(base)) else {
            return Vec::new();
        };
        if let [only] = actor.placements.as_slice() {
            if run.presence.is_empty() || run.idle.len() != run.presence.len() {
                return Vec::new();
            }
            return vec![CopiedRun {
                slot: None,
                presence: ReferencePresence {
                    reference: only.clone(),
                    presence: run.presence.clone(),
                    idle: run.idle.clone(),
                    slots: run.slots.iter().map(|s| s.presence.clone()).collect(),
                },
            }];
        }
        run.references
            .iter()
            .filter_map(|r| {
                Some(CopiedRun {
                    slot: Some(self.ctx.numbers.slots.get(&r.reference)?.k),
                    presence: r.clone(),
                })
            })
            .collect()
    }

    /// Whether this program's actor has presence copies with presence
    /// rows (spec 7.6): it, or one of its several references.
    pub(crate) fn copied(&self) -> bool {
        !self.copied_runs().is_empty()
    }

    /// Whether the program's actor has several placed references.
    pub(crate) fn several(&self) -> bool {
        self.actor
            .as_ref()
            .and_then(|b| self.ctx.module.actors.get(b))
            .is_some_and(|a| a.placements.len() > 1)
    }

    /// Pushes 1 when the running instance is one of a reference with
    /// copies, among several references of the actor.
    fn push_has_copies(p: &mut Proc, slots: &[u32]) {
        for (n, k) in slots.iter().enumerate() {
            p.push_i(locals::SLOT as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(*k as i32);
            p.binary("eq");
            if n > 0 {
                p.binary("bor");
            }
        }
    }

    /// The slots of the actor's references with copies, when it has
    /// several references.
    fn copied_slots(&self) -> Vec<u32> {
        self.copied_runs().iter().filter_map(|r| r.slot).collect()
    }

    /// Jumps to `label` when the presence rule does not show the running
    /// instance here. With several references, an instance of one without
    /// copies is always here. Nothing for an actor with no copies.
    pub(crate) fn unless_here(&mut self, p: &mut Proc, label: &str) {
        if !self.copied() {
            return;
        }
        let slots = self.copied_slots();
        if slots.is_empty() {
            Self::unless_flag(p, locals::HERE, true, label);
            return;
        }
        let here = p.label();
        p.branch_false(&here, |p| Self::push_has_copies(p, &slots));
        Self::unless_flag(p, locals::HERE, true, label);
        p.place(&here);
    }

    /// Jumps to `label` when the running instance is one of a reference
    /// without copies, among several references of the actor.
    pub(crate) fn unless_has_copies(&self, p: &mut Proc, label: &str) {
        let slots = self.copied_slots();
        if !slots.is_empty() {
            p.branch_false(label, |p| Self::push_has_copies(p, &slots));
        }
    }

    /// Jumps to `label` when the running instance's `GameMode` blocks do not
    /// run (contracts 14.51): the presence rule does not show it here, so
    /// its person is elsewhere, and the source runs an object's `GameMode`
    /// only while its reference is loaded. The person in the player's
    /// party is wherever the player is. While away the clock of the blocks
    /// goes on, so that `GetSecondsPassed` does not count the absence.
    /// Nothing for an actor with no copies.
    pub(crate) fn unless_running(&mut self, p: &mut Proc, label: &str) {
        if !self.copied() {
            return;
        }
        let runs = p.label();
        let away = p.label();
        self.unless_here(p, &away);
        p.jump(&runs);
        p.place(&away);
        if self.follows_player() {
            let absent = p.label();
            p.branch_false(&absent, |p| {
                p.host(hw::SELF_OBJ);
                p.host(hw::OBJ_PID);
                p.host(super::runtime::words::PARTY_MEMBER_OBJ);
                p.host(hw::SELF_OBJ);
                p.binary("eq");
            });
            p.jump(&runs);
            p.place(&absent);
        }
        self.set_local_with(p, locals::LAST_GM, |_, p| p.host(hw::GAME_TIME));
        p.jump(label);
        p.place(&runs);
    }

    /// True when a package keeps a reference with copies with the player,
    /// as those of everyone who can join the party do.
    fn follows_player(&self) -> bool {
        self.copied_runs()
            .iter()
            .flat_map(|run| {
                run.presence
                    .slots
                    .iter()
                    .flatten()
                    .chain(&run.presence.idle)
            })
            .any(|row| {
                matches!(
                    row.with,
                    Some(Company {
                        target: RunTarget::Player,
                        ..
                    })
                )
            })
    }

    /// Jumps to `label` when the running instance is of a reference with
    /// copies, among several references: its presence rows do what a hub
    /// exit's place does for the others. Nothing with one reference.
    fn unless_staying(&mut self, p: &mut Proc, label: &str) {
        let slots = self.copied_slots();
        if !slots.is_empty() {
            p.branch_false(label, |p| {
                Self::push_has_copies(p, &slots);
                p.unary("not");
            });
        }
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
        self.pick_as_one_who_comes(&mut p, &slots, result);
        self.asm.add(p);
        self.scope.owner = owner;
        self.scope.section = section;
        true
    }

    /// The selection walk of somebody with copies. A hidden copy asks first
    /// as one who is not here. When the slot found puts the actor on this
    /// map, or leads into a larger place the map is part of
    /// ([`Gen::leads_into`]), he comes in here: then it asks again as one who
    /// is here, and that answer counts (contracts 14.181).
    fn pick_as_one_who_comes(&mut self, p: &mut Proc, slots: &[RunSlot], selected: u32) {
        let runs = self.copied_runs();
        // Per reference and map, the slots that bring him.
        let mut ways: Vec<(Option<u32>, u32, Vec<i32>)> = Vec::new();
        for run in runs {
            for map in &run.presence.presence {
                let Some(number) = self.ctx.numbers.map_number(map) else {
                    continue;
                };
                let brings = |(k, slot): (usize, &RunSlot)| {
                    let here = run.presence.slots.get(k).is_some_and(|rows| {
                        rows.iter()
                            .any(|r| r.map == *map && r.here && !r.stays && r.with.is_none())
                    });
                    (here || self.leads_into(slot, map)).then_some(k as i32 + 1)
                };
                let ordinals: Vec<i32> = slots.iter().enumerate().filter_map(brings).collect();
                if !ordinals.is_empty() {
                    ways.push((run.slot, number, ordinals));
                }
            }
        }
        if ways.is_empty() || !slots.iter().any(|s| self.asks_where_he_is(&s.condition)) {
            self.select_walk(p, slots, selected);
            return;
        }
        let arrived = p.temp();
        p.keep(arrived);
        p.push_i(0);
        p.store_local(arrived);
        let again = p.label();
        let end = p.label();
        p.place(&again);
        self.arrived = Some(arrived);
        self.select_walk(p, slots, selected);
        self.arrived = None;
        // Once is enough; and who is here has been asked as such.
        p.branch_false(&end, |p| {
            p.fetch_local(arrived);
            p.unary("not");
        });
        let there = p.temp();
        self.object_there(p, &crate::ir::RefExpr::SelfRef);
        p.store_local(there);
        p.branch_false(&end, |p| {
            p.fetch_local(there);
            p.unary("not");
        });
        for (slot, map, ordinals) in ways {
            let next = p.label();
            p.branch_false(&next, |p| {
                p.host(hw::CUR_MAP_INDEX);
                p.push_i(map as i32);
                p.binary("eq");
            });
            if let Some(k) = slot {
                p.branch_false(&next, |p| {
                    p.push_i(locals::SLOT as i32);
                    p.host(hw::LOCAL_VAR);
                    p.push_i(k as i32);
                    p.binary("eq");
                });
            }
            Self::unless_selected(p, selected, &ordinals, &next);
            p.push_i(1);
            p.store_local(arrived);
            p.push_i(0);
            p.store_local(selected);
            p.jump(&again);
            p.place(&next);
        }
        p.place(&end);
    }

    /// Shows the instance (spec 7.6): one not yet shown first moves, at map
    /// entry onto `row.enter`, while watched onto `row.arrive`.
    fn presence_here(&mut self, p: &mut Proc, row: &SlotPresence, trace: Trace, entering: bool) {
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
        let placed = p.label();
        if entering && let Some(sent) = trace.sent {
            self.by_the_door(p, &row.ways_in, sent, &placed);
        }
        if let Some(at) = if entering { row.enter } else { row.arrive } {
            Self::move_self(p, at);
        }
        p.place(&placed);
        self.flag_bit(p, locals::HERE, true);
        p.place(&shown);
        self.flag_bit(p, locals::LEAVING, false);
        self.show_self(p);
        if let Some(g) = trace.seen {
            self.set_global_with(p, g, |_, p| {
                p.host(hw::CUR_MAP_INDEX);
                p.push_i(1);
                p.binary("add");
            });
        }
    }

    /// At a map entry: whom a script sent here from a map next door, and who
    /// cannot be at his place yet, stands at the door he comes in by and
    /// goes on to `placed` (contracts 14.221).
    fn by_the_door(&mut self, p: &mut Proc, ways: &[WayIn], sent: (u32, u32), placed: &str) {
        let (due, from) = sent;
        for way in ways {
            let Some(number) = self.ctx.numbers.map_number(&way.from) else {
                continue;
            };
            let next = p.label();
            p.branch_false(&next, |p| {
                self.get_global(p, from);
                p.push_i(number as i32 + 1);
                p.binary("eq");
            });
            p.branch_false(&next, |p| {
                p.host(hw::GAME_TIME);
                self.get_global(p, due);
                p.push_i(way.ticks as i32);
                p.binary("add");
                p.binary("lt");
            });
            Self::move_self(p, way.at);
            p.jump(placed);
            p.place(&next);
        }
    }

    /// The globals of where this reference was last, those it has.
    fn trace(&self, reference: &FormKey) -> Trace {
        use crate::actor_state::{CAME_FROM_AV, DUE_IN_AV, SEEN_AV, av_global};
        let global = |av| self.ctx.numbers.global(&av_global(reference, av));
        Trace {
            seen: global(SEEN_AV),
            sent: global(DUE_IN_AV).zip(global(CAME_FROM_AV)),
        }
    }

    /// Hides the instance (spec 7.6). While watched, a shown instance with
    /// a door to leave by walks there first ([`Gen::leave_step`]); at map
    /// entry it is moved onto that door, hidden, so that it reappears
    /// there.
    fn presence_gone(&mut self, p: &mut Proc, row: &SlotPresence, trace: Trace, entering: bool) {
        match row.door {
            Some(door) if !entering => {
                let hidden = p.label();
                let end = p.label();
                Self::unless_flag(p, locals::HERE, true, &hidden);
                if let (true, Some((due, from))) = (row.sent, trace.sent) {
                    let noted = p.label();
                    Self::unless_flag(p, locals::LEAVING, false, &noted);
                    self.set_global_with(p, due, |_, p| {
                        p.host(hw::GAME_TIME);
                        p.host(hw::SELF_OBJ);
                        p.host(hw::TILE_NUM);
                        p.push_i(door.hex as i32);
                        p.host(hw::TILE_DISTANCE);
                        p.push_i(crate::patrol_legs::HEX_TICKS as i32);
                        p.binary("mul");
                        p.binary("add");
                    });
                    self.set_global_with(p, from, |_, p| {
                        p.host(hw::CUR_MAP_INDEX);
                        p.push_i(1);
                        p.binary("add");
                    });
                    p.place(&noted);
                }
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
    /// `map_enter_p_proc` (judged by a fresh selection) and at every
    /// package evaluation (by the selected slot): a dead instance is left
    /// as it lies; with the shared dead global set, or a group hiding the
    /// actor, the instance hides; a presence move then decides alone
    /// (shown on its map, where [`Gen::presence_check`] put it, hidden
    /// elsewhere) unless the slot ends it ([`Gen::end_move`]); otherwise it
    /// shows when the slot (or, with none, the
    /// idle row) puts the actor on the current map, and hides, or leaves by
    /// its door, when the slot puts it elsewhere.
    ///
    /// With several references each with copies has its own rule, run by its
    /// instances alone; those of a reference without copies stay as they
    /// are.
    pub(crate) fn presence_rule(&mut self, p: &mut Proc, judged: Judged) {
        let runs = self.copied_runs();
        let end = p.label();
        for run in &runs {
            let Some(k) = run.slot else {
                self.presence_rule_of(p, &run.presence, judged);
                continue;
            };
            let mark = p.mark();
            let next = p.label();
            p.branch_false(&next, |p| {
                p.push_i(locals::SLOT as i32);
                p.host(hw::LOCAL_VAR);
                p.push_i(k as i32);
                p.binary("eq");
            });
            self.presence_rule_of(p, &run.presence, judged);
            p.jump(&end);
            p.place(&next);
            p.release(mark);
        }
        if runs.iter().any(|r| r.slot.is_some()) {
            p.place(&end);
        }
    }

    /// The presence rule of one reference ([`Gen::presence_rule`]).
    fn presence_rule_of(&mut self, p: &mut Proc, run: &ReferencePresence, judged: Judged) {
        let reference = &run.reference;
        let trace = self.trace(reference);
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
        if let Some(d) = self
            .ctx
            .numbers
            .global(&crate::numbering::derived::dead(reference))
        {
            let t = p.temp();
            self.get_global(p, d);
            p.store_local(t);
            let living = p.label();
            p.branch_false(&living, |p| p.fetch_local(t));
            // Killed by script while the player was elsewhere: he stands
            // where his day has him until his program ends him there
            // (`super::deaths`).
            if let Some(g) = self.ctx.numbers.global(&crate::actor_state::av_global(
                reference,
                crate::deaths::KILLED_AV,
            )) {
                let done = p.label();
                p.branch_false(&done, |p| self.get_global(p, g));
                p.branch_false(&done, |p| {
                    self.get_global(p, g);
                    p.push_i(crate::deaths::BODY);
                    p.binary("band");
                    p.unary("not");
                });
                p.jump(&living);
                p.place(&done);
            }
            self.flag_bit(p, locals::HERE | locals::LEAVING, false);
            p.jump(&hide);
            p.place(&living);
        }
        // A group hiding the reference.
        let groups = self.memberships(reference);
        if self.push_hidden(p, &groups) {
            let t = p.temp();
            p.store_local(t);
            let enabled = p.label();
            p.branch_false(&enabled, |p| p.fetch_local(t));
            p.jump(&hide);
            p.place(&enabled);
        }
        // A presence move decides alone: shown on its map, hidden elsewhere
        // (`Gen::presence_check` has moved the instance there).
        if let Some(g) = self
            .ctx
            .numbers
            .global(&crate::package_bus::presence_global(reference))
        {
            let t = p.temp();
            self.get_global(p, g);
            p.store_local(t);
            let packages = p.label();
            p.branch_false(&packages, |p| p.fetch_local(t));
            self.end_move(p, run, g, t, judged, &packages);
            let elsewhere = p.label();
            p.branch_false(&elsewhere, |p| {
                p.fetch_local(t);
                p.push_i(crate::package_bus::at::MAP_UNIT);
                p.binary("div");
                p.host(hw::CUR_MAP_INDEX);
                p.binary("eq");
            });
            self.flag_bit(p, locals::HERE, true);
            self.show_self(p);
            p.jump(&end);
            p.place(&elsewhere);
            self.flag_bit(p, locals::HERE | locals::LEAVING, false);
            p.jump(&hide);
            p.place(&packages);
        }
        // On a first visit nothing is selected yet when the first tick
        // decides about a merchant's company (contracts 14.182).
        let company = |r: &SlotPresence| match r.with.as_ref().map(|w| &w.target) {
            Some(RunTarget::Ref(whom)) => self.goes_round(whom),
            _ => false,
        };
        let afresh = self.first_tick && run.slots.iter().flatten().any(company);
        let selected = match afresh {
            true => self.judged_slot(p, Judged::Entering),
            false => self.judged_slot(p, judged),
        };
        // Each row ends the rule: what one needed, the next may use.
        let mark = p.mark();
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
                let Some(row) = slot.iter().find(|r| r.map == *map) else {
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
                self.presence_row(p, &row, trace, judged);
                p.jump(&end);
                p.place(&skip);
                p.release(mark);
            }
            self.presence_row(p, &idle, trace, judged);
            p.jump(&end);
            p.place(&next);
            p.release(mark);
        }
        p.jump(&end);
        p.place(&hide);
        Self::visibility(p, true);
        p.place(&end);
    }

    /// The slot an instance's presence is judged by, into a temporary.
    pub(super) fn judged_slot(&mut self, p: &mut Proc, judged: Judged) -> u32 {
        let selected = p.temp();
        // Who stays where the player last saw him must not be shown by the
        // slot of an earlier visit: that would be where he was seen last.
        // Nor who goes with another: before his first evaluation he has none.
        let afresh = judged == Judged::Again
            && self.copied_runs().iter().any(|run| {
                let mut rows = run.presence.slots.iter().flatten();
                rows.any(|r| r.stays || leader(r).is_some())
            });
        if matches!(judged, Judged::Entering | Judged::Joining) || afresh {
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
        selected
    }

    /// Jumps to `label` unless temporary `selected` holds one of `ordinals`.
    fn unless_selected(p: &mut Proc, selected: u32, ordinals: &[i32], label: &str) {
        p.branch_false(label, |p| {
            for (n, ordinal) in ordinals.iter().enumerate() {
                p.fetch_local(selected);
                p.push_i(*ordinal);
                p.binary("eq");
                if n > 0 {
                    p.binary("bor");
                }
            }
        });
    }

    /// Ends a presence move the selected slot takes the actor away from
    /// (`crate::package_bus`, "Presence move"), by a jump to `packages` with
    /// the global `g` (its value in temporary `t`) back at 0. In the source
    /// a move is made once and the packages go on. It ends when a freshly
    /// selected slot has a place elsewhere that a way leads to from the map
    /// it was moved to ([`SlotPresence::leaves`]):
    ///
    /// - on that map, only while the player watches (never at the entry
    ///   itself) and with a door to leave by;
    /// - on any other map, once the player has seen it there (settled);
    ///   before that only when the player enters the very map the slot puts
    ///   it on;
    /// - for a slot that follows someone, only on a map where that one is.
    fn end_move(
        &mut self,
        p: &mut Proc,
        run: &ReferencePresence,
        g: u32,
        t: u32,
        judged: Judged,
        packages: &str,
    ) {
        use crate::package_bus::at;
        if matches!(judged, Judged::Again | Judged::Joining) {
            return;
        }
        let numbers = self.ctx.numbers;
        // The rows of a map `keep` holds for, as ordinals.
        let slots_on = |map: &str, keep: &dyn Fn(&SlotPresence) -> bool| -> Vec<i32> {
            run.slots
                .iter()
                .enumerate()
                .filter(|(_, rows)| rows.iter().any(|r| r.map == map && keep(r)))
                .map(|(k, _)| k as i32 + 1)
                .collect()
        };
        // The maps it can have been moved to, by the slots that leave them.
        let mut from: Vec<(Vec<i32>, Vec<i32>)> = Vec::new();
        for map in &run.presence {
            let Some(number) = numbers.map_number(map) else {
                continue;
            };
            let slots = slots_on(map, &|r| r.leaves);
            if slots.is_empty() {
                continue;
            }
            match from.iter_mut().find(|(s, _)| *s == slots) {
                Some((_, maps)) => maps.push(number as i32),
                None => from.push((slots, vec![number as i32])),
            }
        }
        if from.is_empty() {
            return;
        }
        let selected = self.judged_slot(p, judged);
        let keep = p.label();
        let may = p.label();
        let ends = p.label();
        for (slots, maps) in &from {
            let next = p.label();
            Self::unless_selected(p, selected, slots, &next);
            p.branch_false(&next, |p| {
                for (n, map) in maps.iter().enumerate() {
                    p.fetch_local(t);
                    p.push_i(at::MAP_UNIT);
                    p.binary("div");
                    p.push_i(*map);
                    p.binary("eq");
                    if n > 0 {
                        p.binary("bor");
                    }
                }
            });
            p.jump(&may);
            p.place(&next);
        }
        p.jump(&keep);
        p.place(&may);
        // On the map it was moved to.
        let away = p.label();
        p.branch_false(&away, |p| {
            p.fetch_local(t);
            p.push_i(at::MAP_UNIT);
            p.binary("div");
            p.host(hw::CUR_MAP_INDEX);
            p.binary("eq");
        });
        if judged == Judged::Selected {
            for map in &run.presence {
                let slots = slots_on(map, &|r| r.leaves && r.with.is_none() && r.door.is_some());
                self.jump_when_on(p, map, selected, &slots, &ends);
            }
        }
        p.jump(&keep);
        p.place(&away);
        // A slot that follows someone: where that one is now.
        let mut leaders: Vec<FormKey> = Vec::new();
        for row in run.slots.iter().flatten() {
            if let Some(Company {
                target: RunTarget::Ref(r),
                ..
            }) = &row.with
                && !leaders.contains(r)
            {
                leaders.push(r.clone());
            }
        }
        let after = |r: &SlotPresence, leader: Option<&FormKey>| match &r.with {
            Some(Company {
                target: RunTarget::Ref(own),
                ..
            }) => leader == Some(own),
            _ => leader.is_none(),
        };
        let unsettled = p.label();
        p.branch_false(&unsettled, |p| {
            p.fetch_local(t);
            p.push_i(at::HEX_UNIT);
            p.binary("mod");
            p.push_i(at::SETTLED);
            p.binary("eq");
        });
        for leader in &leaders {
            let mut slots: Vec<i32> = run
                .presence
                .iter()
                .flat_map(|map| slots_on(map, &|r| after(r, Some(leader))))
                .collect();
            slots.sort_unstable();
            slots.dedup();
            let next = p.label();
            Self::unless_selected(p, selected, &slots, &next);
            if judged == Judged::Selected {
                let absent = p.label();
                self.unless_with(p, leader, &absent);
                p.jump(&ends);
                p.place(&absent);
            }
            p.jump(&keep);
            p.place(&next);
        }
        p.jump(&ends);
        p.place(&unsettled);
        if judged == Judged::Entering {
            for map in &run.presence {
                let slots = slots_on(map, &|r| r.here && after(r, None));
                self.jump_when_on(p, map, selected, &slots, &ends);
            }
        }
        p.jump(&keep);
        p.place(&ends);
        if let Some(seen) = self.trace(&run.reference).seen {
            // It was seen where it was moved, once the move was settled.
            let unseen = p.label();
            p.branch_false(&unseen, |p| {
                p.fetch_local(t);
                p.push_i(at::HEX_UNIT);
                p.binary("mod");
                p.push_i(at::SETTLED);
                p.binary("eq");
            });
            self.set_global_with(p, seen, |_, p| {
                p.fetch_local(t);
                p.push_i(at::MAP_UNIT);
                p.binary("div");
                p.push_i(1);
                p.binary("add");
            });
            p.place(&unseen);
        }
        self.set_global(p, g, 0);
        p.jump(packages);
        p.place(&keep);
    }

    /// Jumps to `label` on map `map` with one of `slots` selected.
    fn jump_when_on(&self, p: &mut Proc, map: &str, selected: u32, slots: &[i32], label: &str) {
        let Some(number) = self
            .ctx
            .numbers
            .map_number(map)
            .filter(|_| !slots.is_empty())
        else {
            return;
        };
        let next = p.label();
        p.branch_false(&next, |p| {
            p.host(hw::CUR_MAP_INDEX);
            p.push_i(number as i32);
            p.binary("eq");
        });
        Self::unless_selected(p, selected, slots, &next);
        p.jump(label);
        p.place(&next);
    }

    /// Jumps to `label` unless `target` is on the current map and shown.
    fn unless_with(&mut self, p: &mut Proc, target: &FormKey, label: &str) {
        let t = p.temp();
        self.slot_object(p, target);
        p.store_local(t);
        p.branch_false(label, |p| p.fetch_local(t));
        Self::unless_hidden(p, t, label);
    }

    /// Jumps to `label` when `target` is nowhere: switched off by a group,
    /// or dead.
    fn when_nowhere(&mut self, p: &mut Proc, target: &FormKey, label: &str) {
        let groups = self.memberships(target);
        if self.push_hidden(p, &groups) {
            let t = p.temp();
            p.store_local(t);
            let next = p.label();
            p.branch_false(&next, |p| p.fetch_local(t));
            p.jump(label);
            p.place(&next);
        }
        let dead = crate::numbering::derived::dead(target);
        if let Some(d) = self.ctx.numbers.global(&dead) {
            let next = p.label();
            p.branch_false(&next, |p| self.get_global(p, d));
            p.jump(label);
            p.place(&next);
        }
    }

    /// Pushes 1 when the groups of the running instance hide it, with
    /// several placed references: the instance is a reference's, the
    /// original or a copy, when its slot (`L_SLOT`, `Gen::find_slot`) is
    /// the reference's; one of no reference in a group reads 0. False, with
    /// nothing pushed, when no own reference is in a group.
    pub(crate) fn push_disabled_by_slot(&mut self, p: &mut Proc) -> bool {
        self.actor.is_some() && self.get_disabled_by_slot(p)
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

    /// Whether some slot of the actor goes with another person.
    pub(crate) fn goes_with_another(&self) -> bool {
        self.copied_runs().iter().any(|run| {
            run.presence
                .slots
                .iter()
                .flatten()
                .any(|r| leader(r).is_some())
        })
    }

    /// Whether somebody of the module goes with a reference of the actor's.
    fn leads_another(&self) -> bool {
        let own: Vec<FormKey> = self
            .copied_runs()
            .into_iter()
            .map(|run| run.presence.reference)
            .collect();
        self.ctx.module.runs.values().any(|run| {
            let single = run.slots.iter().flat_map(|s| &s.presence);
            let several = run.references.iter().flat_map(|r| r.slots.iter().flatten());
            single
                .chain(several)
                .filter_map(leader)
                .any(|r| own.contains(r))
        })
    }

    /// In the map update an entry ends with: who goes with another is there
    /// when that one is, before anybody has had a turn (contracts 14.201). The
    /// engine gives one critter a turn at a time and none in a fight, so
    /// whoever waited for his own missed a fight that opened before it. Who
    /// appears or goes here and leads others asks for one more update, for
    /// them.
    pub(crate) fn join_leader(&mut self, p: &mut Proc) {
        let end = p.label();
        p.branch_false(&end, |p| {
            p.push_i(locals::FLAGS as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(locals::ENTERED);
            p.binary("band");
        });
        let before = self.leads_another().then(|| p.temp());
        if let Some(before) = before {
            Self::push_visible(p);
            p.store_local(before);
        }
        self.appearing(p, |g, p| {
            g.apply_self_groups(p);
            g.presence_rule(p, Judged::Joining);
        });
        if let Some(before) = before {
            p.branch_false(&end, |p| {
                Self::push_visible(p);
                p.fetch_local(before);
                p.binary("ne");
            });
            Self::look_again(p);
        }
        p.place(&end);
    }

    /// One row: shown or hidden. A row that leaves the actor where it is
    /// ([`SlotPresence::stays`]) shows it on the map it was last seen on,
    /// where it stands, and hides it at once on any other; before it was
    /// seen anywhere the row's own rule holds.
    fn presence_row(&mut self, p: &mut Proc, row: &SlotPresence, trace: Trace, judged: Judged) {
        let entering = matches!(judged, Judged::Entering | Judged::Joining);
        let end = p.label();
        // Taken into the party, the party's own object is the one that comes
        // along, whomever a package follows (contracts 14.127).
        let joins = match row.with.as_ref().map(|w| &w.target) {
            Some(RunTarget::Player) => true,
            Some(_) => self.follows_player(),
            None => false,
        };
        if joins && !self.several() {
            let mark = p.mark();
            let t = p.temp();
            p.host(hw::SELF_OBJ);
            p.host(hw::OBJ_PID);
            p.host(super::runtime::words::PARTY_MEMBER_OBJ);
            p.store_local(t);
            let own = p.label();
            p.branch_false(&own, |p| p.fetch_local(t));
            p.branch_false(&own, |p| {
                p.fetch_local(t);
                p.host(hw::SELF_OBJ);
                p.binary("ne");
            });
            Self::visibility(p, true);
            self.flag_bit(p, locals::HERE | locals::LEAVING, false);
            p.jump(&end);
            p.place(&own);
            p.release(mark);
        }
        match &row.with {
            Some(Company {
                target: RunTarget::Player,
                ..
            }) => {
                if entering && row.here {
                    // He came in with the player, by the same door.
                    self.presence_here(p, row, trace, entering);
                    Self::beside_player(p);
                    p.jump(&end);
                }
            }
            Some(Company {
                target: RunTarget::Ref(target),
                home,
            }) => {
                if judged == Judged::Entering {
                    // Not every instance of this map has judged yet: as it
                    // was left, until the map update that ends the entry.
                    let hidden = p.label();
                    Self::unless_flag(p, locals::HERE, true, &hidden);
                    self.show_self(p);
                    p.jump(&end);
                    p.place(&hidden);
                    Self::visibility(p, true);
                    p.jump(&end);
                    p.place(&end);
                    return;
                }
                // Whom a round took elsewhere meanwhile has gone with his
                // company, and nobody sees them walk after him.
                let entering = entering || (self.first_tick && self.goes_round(target));
                let here = p.label();
                let gone = p.label();
                if row.here {
                    let absent = p.label();
                    self.unless_with(p, target, &absent);
                    p.jump(&here);
                    p.place(&absent);
                }
                if *home {
                    self.when_nowhere(p, target, &here);
                }
                p.jump(&gone);
                p.place(&here);
                self.presence_here(p, row, trace, entering);
                p.jump(&end);
                p.place(&gone);
                self.presence_gone(p, row, trace, entering);
                p.place(&end);
                return;
            }
            None => {}
        }
        if row.stays
            && let Some(g) = trace.seen
        {
            let unseen = p.label();
            let elsewhere = p.label();
            let there = SlotPresence {
                enter: None,
                arrive: None,
                door: None,
                sent: false,
                ways_in: Vec::new(),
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
            self.presence_here(p, &there, trace, entering);
            p.jump(&end);
            p.place(&elsewhere);
            self.presence_gone(p, &there, trace, entering);
            p.jump(&end);
            p.place(&unseen);
        }
        if row.here {
            self.presence_here(p, row, trace, entering);
        } else {
            self.presence_gone(p, row, trace, entering);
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
        // A point reached is no try that failed.
        let goal = |p: &mut Proc| {
            p.push_i(locals::GOAL as i32);
            p.host(hw::LOCAL_VAR);
        };
        if self.or_by_points(p, goal, |p| p.push_i(0)) {
            p.branch_false(&skip, |p| self.point_taken(p));
            self.set_local(p, locals::STUCK, 0);
        }
        p.jump(&skip);
        p.place(&gone);
        Self::visibility(p, true);
        self.flag_bit(p, locals::HERE | locals::LEAVING, false);
        p.place(&skip);
    }
}

/// The procedure of the actor's `n`-th patrol point script.
pub(super) fn point_proc(n: usize) -> String {
    format!("pp_{}", n + 1)
}

/// The selection procedure of an actor with presence copies.
pub(super) const PICK: &str = "pk_pick";

/// A sandboxing actor starts no walk while the player stands this many
/// hexes from it or nearer, on its elevation (spec 7.3): one beyond the
/// engine's talk distance (a talk from 9 hexes or more first walks to
/// where the person stood when clicked, and fails when it has moved on).
pub const HOLD_HEXES: i32 = 10;

/// The longest way, in hexes, of somebody who wanders round a place the
/// running game chose (contracts 14.183): no hex there is known to be free.
const SHORT_WAY: u32 = 6;

/// A sandboxing actor farther than this many hexes from its place, and
/// outside the place's radius, is away from it: it goes back though the
/// player is near ([`HOLD_HEXES`]). More than 1, since the hex itself can be
/// taken.
pub const AWAY_HEXES: u32 = 2;

/// The hexes the sandboxes of one base's people on one map draw from, all
/// together, and the least each one gets: a crowd's program grows by a hex
/// per entry.
const CROWD_HEXES: usize = 160;
const CROWD_LEAST: usize = 3;

/// The person a presence row goes with, the player apart.
fn leader(row: &SlotPresence) -> Option<&FormKey> {
    match row.with.as_ref().map(|w| &w.target) {
        Some(RunTarget::Ref(r)) => Some(r),
        _ => None,
    }
}

/// When a presence rule judges an instance ([`Gen::presence_rule`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Judged {
    /// At map entry, by a selection of its own.
    Entering,
    /// At a package evaluation, by the slot just selected.
    Selected,
    /// Again, by whatever slot was selected last; by a selection of its own
    /// for someone who may stay where he was last seen, or who goes with
    /// another.
    Again,
    /// In the map update an entry ends with, by a selection of its own: who
    /// goes with another looks whether that one is there, now that everybody
    /// has judged (contracts 14.201).
    Joining,
}

/// One placed reference with presence copies, for the program of its actor.
pub(super) struct CopiedRun {
    /// Its slot, when the actor has several placed references.
    pub(super) slot: Option<u32>,
    /// Its maps and rows.
    pub(super) presence: ReferencePresence,
}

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

/// How many game ticks longer than [`STUCK_TICKS`] somebody on wide ground
/// waits for a way while the player is within [`IN_VIEW_HEXES`]: the move is
/// a jump, and he would see it.
pub const IN_VIEW_TICKS: i32 = 250;

/// As far as the player sees a person on the screen, about.
pub const IN_VIEW_HEXES: i32 = 20;
