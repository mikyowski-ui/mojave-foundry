//! Scripted shots in the critter programs ([`crate::shooting`]): a package
//! that uses a weapon ([`crate::ir::Runner::Shoot`]) and the shots other
//! code asks of the actor (`X.UseWeapon`).
//!
//! - **A package**: the actor walks to its place; there `L_PHASE` is the
//!   game time of the next shot (0: not there yet) and `L_STUCK` counts:
//!   bursts done times [`SHOT_UNIT`], and the shots left in this one. The
//!   last burst of a package that does not repeat completes it.
//! - **A call** leaves the number of the shot and its bursts in the
//!   shooter's global ([`crate::actor_state::SHOT_AV`]); the shooter's next
//!   tick begins, and its packages wait until the last burst. A call the
//!   shooter did not begin within [`STALE`] is forgotten: the player was on
//!   another map.
//! - **Nobody shoots** in a fight, while an animation runs, or on another
//!   map than the target: only the programs of the map the player is on run
//!   at all, and none while a dialogue is open. One tick starts one
//!   animation at most.

use super::asm::Proc;
use super::generator::{Gen, locals};
use super::words as hw;
use crate::actor_state::{SHOT_AV, SHOT_DUE_AV, SHOT_UNIT, av_global};
use crate::ir::{Aim, Anchor, Call, Place, RunSlot, RunTarget, ScriptedShot};
use crate::lowered::Outcome;

/// Game ticks after which a call nobody began is forgotten.
const STALE: i32 = 600;
/// Game ticks from one shot of a burst to the next.
const NEXT_SHOT: i32 = 5;
/// `anim`'s selector that turns an object.
const TURN: i32 = 1000;

/// The map, elevation and hex a shot goes to, or the person aimed at.
enum Goal<'a> {
    Spot(&'a crate::ir::HexAt),
    Person(&'a RunTarget),
}

impl Gen<'_, '_> {
    /// The shots code asks of the running actor's references, with their
    /// numbers (from 1).
    fn own_shots(&self) -> Vec<(i32, ScriptedShot)> {
        if self.actor.is_none() || self.ctx.module.shots.is_empty() {
            return Vec::new();
        }
        let own = self.own_references();
        self.ctx
            .module
            .shots
            .iter()
            .enumerate()
            .filter(|(_, s)| own.contains(&s.shooter))
            .map(|(i, s)| (i as i32 + 1, s.clone()))
            .collect()
    }

    /// Whether code asks the running actor to shoot.
    pub fn shoots_on_call(&self) -> bool {
        !self.own_shots().is_empty()
    }

    /// `X.UseWeapon weapon from target bursts ...`: the shot's number and
    /// bursts into the shooter's global.
    pub fn ask_for_shot(&mut self, p: &mut Proc, call: &Call) {
        let shots = self.ctx.module.shots.clone();
        let asked = crate::shooting::asked(call);
        let mut found = false;
        if let Some((weapon, target, bursts, harmless)) = asked
            && self.state_known(&call.on, SHOT_AV)
        {
            let numbers = self.ctx.numbers;
            self.with_state(
                p,
                &call.on,
                SHOT_AV,
                |g, p, index| {
                    let Some(i) = shots.iter().position(|s| {
                        numbers.global(&av_global(&s.shooter, SHOT_AV)) == Some(index)
                            && s.weapon == weapon
                            && s.target == target
                            && s.harmless == harmless
                            && s.aim.bursts == Some(bursts)
                    }) else {
                        return;
                    };
                    found = true;
                    let value = (i as i32 + 1) * SHOT_UNIT + i32::from(bursts);
                    g.set_global(p, index, value);
                    if let Some(due) = numbers.global(&av_global(&shots[i].shooter, SHOT_DUE_AV)) {
                        g.set_global_with(p, due, |_, p| p.host(hw::GAME_TIME));
                    }
                },
                |_, _| {},
            );
        }
        if found {
            self.count(Outcome::Compiled, "");
        } else {
            self.fallback(
                "UseWeapon at a person who may be hurt, or at nothing placed: no shot; dropped",
            );
        }
    }

    /// The shot a script asked of the running actor: jumps to `busy`, past
    /// the packages, while there is one.
    pub fn shot_tick(&mut self, p: &mut Proc, busy: &str) {
        let shots = self.own_shots();
        if shots.is_empty() {
            return;
        }
        let numbers = self.ctx.numbers;
        let idle = p.label();
        self.unless_here(p, &idle);
        self.with_state(
            p,
            &None,
            SHOT_AV,
            |g, p, index| {
                let v = p.temp();
                g.get_global(p, index);
                p.store_local(v);
                p.branch_false(&idle, |p| p.fetch_local(v));
                let mine: Vec<&(i32, ScriptedShot)> = shots
                    .iter()
                    .filter(|(_, s)| numbers.global(&av_global(&s.shooter, SHOT_AV)) == Some(index))
                    .collect();
                let due = mine
                    .first()
                    .and_then(|(_, s)| numbers.global(&av_global(&s.shooter, SHOT_DUE_AV)));
                let Some(due) = due else {
                    return;
                };
                let fresh = p.label();
                p.branch_false(&fresh, |p| {
                    p.host(hw::GAME_TIME);
                    p.push_i(due as i32);
                    p.host(hw::GLOBAL_VAR);
                    p.push_i(STALE);
                    p.binary("add");
                    p.binary("gt");
                });
                g.set_global(p, index, 0);
                p.jump(&idle);
                p.place(&fresh);
                Self::unless_ready(p, busy);
                p.branch_false(busy, |p| {
                    p.host(hw::GAME_TIME);
                    p.push_i(due as i32);
                    p.host(hw::GLOBAL_VAR);
                    p.binary("ge");
                });
                for (n, shot) in mine {
                    let next = p.label();
                    p.branch_false(&next, |p| {
                        p.fetch_local(v);
                        p.push_i(SHOT_UNIT);
                        p.binary("div");
                        p.push_i(*n);
                        p.binary("eq");
                    });
                    // A target out of reach ends the call.
                    let gone = p.label();
                    g.fire_anywhere(p, &shot.aim, &gone);
                    let last = p.label();
                    p.branch_false(&last, |p| {
                        p.fetch_local(v);
                        p.push_i(SHOT_UNIT);
                        p.binary("mod");
                        p.push_i(1);
                        p.binary("gt");
                    });
                    g.set_global_with(p, index, |_, p| {
                        p.fetch_local(v);
                        p.push_i(1);
                        p.binary("sub");
                    });
                    g.set_global_with(p, due, |_, p| {
                        p.host(hw::GAME_TIME);
                        p.push_i(shot.aim.pause.0 as i32);
                        p.binary("add");
                    });
                    p.jump(busy);
                    p.place(&gone);
                    p.place(&last);
                    g.set_global(p, index, 0);
                    p.jump(busy);
                    p.place(&next);
                }
                g.set_global(p, index, 0);
            },
            |_, _| {},
        );
        p.place(&idle);
    }

    /// Jumps to `label` in a fight and while the running actor moves.
    fn unless_ready(p: &mut Proc, label: &str) {
        p.branch_false(label, |p| {
            p.host(hw::COMBAT_IS_INITIALIZED);
            p.unary("not");
        });
        p.branch_false(label, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::ANIM_BUSY);
            p.unary("not");
        });
    }

    /// Fires on whichever of the target's maps this is; to `gone` when it is
    /// none of them.
    fn fire_anywhere(&mut self, p: &mut Proc, aim: &Aim, gone: &str) {
        if let Some(person) = &aim.person {
            self.fire(p, aim, &Goal::Person(person), gone, gone);
            return;
        }
        let end = p.label();
        for (map, at) in &aim.spots {
            let Some(number) = self.map_number(map) else {
                continue;
            };
            let next = p.label();
            p.branch_false(&next, |p| {
                p.host(hw::CUR_MAP_INDEX);
                p.push_i(number as i32);
                p.binary("eq");
            });
            self.fire(p, aim, &Goal::Spot(at), gone, gone);
            p.jump(&end);
            p.place(&next);
        }
        p.jump(gone);
        p.place(&end);
    }

    /// One attack animation at `goal`, and what it breaks; to `gone` when
    /// the target is on another floor or not there, to `dead` when it is a
    /// person who died.
    fn fire(&mut self, p: &mut Proc, aim: &Aim, goal: &Goal<'_>, gone: &str, dead: &str) {
        let hex = p.temp();
        let mut struck = None;
        let floor = |p: &mut Proc| {
            p.host(hw::SELF_OBJ);
            p.host(hw::ELEVATION);
        };
        match goal {
            Goal::Spot(at) => {
                p.branch_false(gone, |p| {
                    floor(p);
                    p.push_i(i32::from(at.elevation));
                    p.binary("eq");
                });
                p.push_i(at.hex as i32);
                p.store_local(hex);
            }
            Goal::Person(target) => {
                let who = p.temp();
                match target {
                    RunTarget::Player => p.host(hw::DUDE_OBJ),
                    RunTarget::Ref(r) => self.slot_object(p, r),
                }
                p.store_local(who);
                p.branch_false(gone, |p| p.fetch_local(who));
                p.branch_false(gone, |p| {
                    floor(p);
                    p.fetch_local(who);
                    p.host(hw::ELEVATION);
                    p.binary("eq");
                });
                p.fetch_local(who);
                p.host(hw::TILE_NUM);
                p.store_local(hex);
                if let (Some(strike), RunTarget::Ref(r)) = (&aim.strikes, target) {
                    // Nobody shoots at the dead, nor at one who is not here.
                    Self::when_dead(p, who, dead);
                    Self::unless_hidden(p, who, gone);
                    let by = self.ctx.module.strikers.get(r);
                    let n = by.and_then(|by| by.iter().position(|b| *b == strike.by));
                    struck = n.map(|n| (who, n as i32));
                }
            }
        }
        let there = p.label();
        // On the target's own hex there is no direction to turn to.
        p.branch_false(&there, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::TILE_NUM);
            p.fetch_local(hex);
            p.binary("ne");
        });
        p.host(hw::SELF_OBJ);
        p.push_i(TURN);
        p.host(hw::SELF_OBJ);
        p.host(hw::TILE_NUM);
        p.fetch_local(hex);
        p.host(hw::ROTATION_TO_TILE);
        p.host(hw::ANIM);
        p.place(&there);
        if let (Some((who, _)), Some(true)) = (struck, aim.strikes.as_ref().map(|s| s.holds_fire)) {
            p.branch_false(gone, |p| {
                p.host(hw::SELF_OBJ);
                p.fetch_local(who);
                p.host(hw::OBJ_CAN_SEE_OBJ);
            });
        }
        p.host(hw::SELF_OBJ);
        p.push_i(i32::from(aim.animation));
        p.push_i(0);
        p.host(hw::ANIM);
        if let Some((who, n)) = struck {
            Self::send_hit(p, who, n);
        }
        if let Some((thing, damage)) = &aim.breaks {
            self.break_thing(p, thing, *damage);
        }
    }

    /// A slot that uses a weapon, at one of its places.
    pub fn shoot_behaviour(
        &mut self,
        p: &mut Proc,
        slot: &RunSlot,
        place: &Place,
        evaluated: Option<u32>,
    ) {
        let Some(aim) = slot.aim.clone() else {
            return;
        };
        let skip = p.label();
        let phase = |p: &mut Proc| {
            p.push_i(locals::PHASE as i32);
            p.host(hw::LOCAL_VAR);
        };
        let count = |p: &mut Proc| {
            p.push_i(locals::STUCK as i32);
            p.host(hw::LOCAL_VAR);
        };
        let volley = |p: &mut Proc| Self::between(p, aim.volley.0.into(), aim.volley.1.into());
        let shooting = p.label();
        p.branch_false(&shooting, |p| {
            phase(p);
            p.unary("not");
        });
        if place.anchor != Anchor::Current {
            let goal = p.temp();
            self.anchor_hex(p, &place.anchor);
            p.store_local(goal);
            let there = p.label();
            p.branch_false(&there, |p| {
                p.fetch_local(goal);
                p.push_i(0);
                p.binary("ge");
            });
            self.change_storey(p, place, evaluated, &skip, |_, p| p.fetch_local(goal));
            p.branch_false(&there, |p| {
                p.host(hw::SELF_OBJ);
                p.host(hw::TILE_NUM);
                p.fetch_local(goal);
                p.host(hw::TILE_DISTANCE);
                p.push_i(place.radius.max(1) as i32);
                p.binary("gt");
            });
            self.walk_to(p, goal, i32::from(slot.run));
            p.jump(&skip);
            p.place(&there);
        }
        self.set_local_with(p, locals::PHASE, |_, p| p.host(hw::GAME_TIME));
        self.set_local_with(p, locals::STUCK, |_, p| volley(p));
        p.place(&shooting);
        Self::unless_ready(p, &skip);
        p.branch_false(&skip, |p| {
            p.host(hw::GAME_TIME);
            phase(p);
            p.binary("ge");
        });
        if self.completes(slot) {
            Self::unless_flag(p, locals::DONE, false, &skip);
        }
        if let Some(bursts) = aim.bursts {
            // Done: it stands there until another package is chosen.
            p.branch_false(&skip, |p| {
                count(p);
                p.push_i(i32::from(bursts.max(1)) * SHOT_UNIT);
                p.binary("lt");
            });
        }
        // Nobody left to shoot at: a package that ends is over, whatever is
        // left of its bursts. The first shot may have killed.
        let over = p.label();
        let ends = aim.bursts.is_some() && self.completes(slot);
        let dead = if ends { &over } else { &skip };
        match (&aim.person, aim.spots.iter().find(|(m, _)| *m == place.map)) {
            (Some(person), _) => self.fire(p, &aim, &Goal::Person(person), &skip, dead),
            (None, Some((_, at))) => self.fire(p, &aim, &Goal::Spot(at), &skip, dead),
            (None, None) => p.jump(&skip),
        }
        // More of this burst.
        let burst_done = p.label();
        p.branch_false(&burst_done, |p| {
            count(p);
            p.push_i(SHOT_UNIT);
            p.binary("mod");
            p.push_i(1);
            p.binary("gt");
        });
        self.set_local_with(p, locals::STUCK, |_, p| {
            count(p);
            p.push_i(1);
            p.binary("sub");
        });
        self.set_local_with(p, locals::PHASE, |_, p| {
            p.host(hw::GAME_TIME);
            p.push_i(NEXT_SHOT);
            p.binary("add");
        });
        p.jump(&skip);
        p.place(&burst_done);
        self.set_local_with(p, locals::STUCK, |_, p| {
            match aim.bursts {
                // One more burst done, and a new one.
                Some(_) => {
                    count(p);
                    p.push_i(SHOT_UNIT);
                    p.binary("div");
                    p.push_i(1);
                    p.binary("add");
                    p.push_i(SHOT_UNIT);
                    p.binary("mul");
                    volley(p);
                    p.binary("add");
                }
                None => volley(p),
            }
        });
        self.set_local_with(p, locals::PHASE, |_, p| {
            p.host(hw::GAME_TIME);
            Self::between(p, aim.pause.0 as i32, aim.pause.1 as i32);
            p.binary("add");
        });
        if let Some(bursts) = aim.bursts
            && self.completes(slot)
        {
            p.branch_false(&skip, |p| {
                count(p);
                p.push_i(i32::from(bursts.max(1)) * SHOT_UNIT);
                p.binary("ge");
            });
            p.place(&over);
            self.unless_it_ends(p, &slot.package, &skip);
            self.flag_bit(p, locals::DONE, true);
            self.package_completed(p, &slot.package);
            self.set_local(p, locals::EVP, 1);
        }
        p.place(&skip);
    }

    /// Pushes a number from `least` to `most`.
    fn between(p: &mut Proc, least: i32, most: i32) {
        p.push_i(least);
        if most > least {
            p.push_i(most);
            p.host(hw::RANDOM);
        }
    }

    /// The number of a map of the layer, by its stem.
    fn map_number(&self, map: &str) -> Option<u32> {
        self.ctx
            .facts
            .placement
            .objects
            .iter()
            .find(|o| o.map == map)
            .map(|o| o.map_number)
    }
}
