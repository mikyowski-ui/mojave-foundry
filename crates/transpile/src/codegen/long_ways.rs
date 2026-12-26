//! A walk whose route the engine does not find goes on by points
//! (contracts 14.104, `crate::long_ways`).
//!
//! The engine searches the route when the walk is ordered. Whoever has one
//! is busy right after it; whoever has none is not, and nothing else says
//! so. Every order of a walk is therefore followed by that question
//! ([`Gen::or_by_points`]), and the program's one procedure [`POINTS`] looks
//! for a nearer aim. It remembers nothing: after a talk, a fight or a change
//! of package the walk is ordered to the goal again, from where he stands.
//! What counts as arrival is asked of the goal alone.

use super::asm::Proc;
use super::generator::Gen;
use super::words::{self as hw};
use crate::long_ways::SURE_STEPS;

/// The procedure that orders the walk to a nearer aim.
const POINTS: &str = "way_points";
/// The program variables it reads: the goal, and whether he runs.
const GOAL: &str = "w_goal";
const RUN: &str = "w_run";

/// How far he goes in the goal's direction where no point serves, the
/// longer first.
const HOPS: [i32; 2] = [24, 12];

impl Gen<'_, '_> {
    /// Whether the actor of this program can be sent farther than the
    /// engine finds a route.
    pub(super) fn goes_far(&self) -> bool {
        self.actor
            .as_ref()
            .and_then(|b| self.ctx.module.runs.get(b))
            .is_some_and(|r| r.far || !r.ways.is_empty())
    }

    /// After the order of a walk to the hex `goal` pushes: when he did not
    /// set off, he goes by a point on the way. `false` when nothing was
    /// written, for somebody who never has such a way.
    pub(super) fn or_by_points(
        &mut self,
        p: &mut Proc,
        goal: impl Fn(&mut Proc),
        run: impl Fn(&mut Proc),
    ) -> bool {
        if !self.goes_far() {
            return false;
        }
        let (to, fast) = (self.asm.pvar(GOAL, 0), self.asm.pvar(RUN, 0));
        let set_off = p.label();
        run(p);
        p.store_global(fast);
        p.branch_false(&set_off, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::ANIM_BUSY);
            p.unary("not");
        });
        goal(p);
        p.store_global(to);
        p.call_stmt(POINTS);
        p.place(&set_off);
        true
    }

    /// Pushes whether the last walk [`Gen::or_by_points`] saw goes to a
    /// point, not to its goal.
    pub(super) fn point_taken(&mut self, p: &mut Proc) {
        let fast = self.asm.pvar(RUN, 0);
        p.fetch_global(fast);
        p.push_i(TAKEN);
        p.binary("eq");
    }

    /// The procedure [`POINTS`], when some walk of the program asks for it.
    pub(crate) fn points_procedure(&mut self) {
        if !self.asm.has_pvar(GOAL) {
            return;
        }
        let ways = self
            .actor
            .as_ref()
            .and_then(|b| self.ctx.module.runs.get(b))
            .map(|r| r.ways.clone())
            .unwrap_or_default();
        let (to, fast) = (self.asm.pvar(GOAL, 0), self.asm.pvar(RUN, 0));
        let mut p = Proc::new(POINTS);
        let end = p.label();
        let taken = p.label();
        let here = p.temp();
        p.host(hw::SELF_OBJ);
        p.host(hw::TILE_NUM);
        p.store_local(here);
        p.branch_false(&end, |p| {
            p.fetch_global(to);
            p.push_i(0);
            p.binary("ge");
        });
        // Not one step: he is there, or somebody stands on the goal.
        p.branch_false(&end, |p| {
            Self::apart(p, here, |p| p.fetch_global(to));
            p.push_i(1);
            p.binary("gt");
        });
        for of_map in ways.chunk_by(|a, b| a.map == b.map) {
            let Some(map) = self.ctx.numbers.map_number(&of_map[0].map) else {
                continue;
            };
            let elsewhere = p.label();
            Self::unless_on_map(&mut p, map, &elsewhere);
            for way in of_map {
                let next = p.label();
                p.branch_false(&next, |p| {
                    p.fetch_global(to);
                    p.push_i(way.goal as i32);
                    if way.reach == 0 {
                        p.binary("eq");
                    } else {
                        p.host(hw::TILE_DISTANCE);
                        p.push_i(way.reach as i32);
                        p.binary("le");
                    }
                });
                p.branch_false(&next, |p| {
                    p.host(hw::SELF_OBJ);
                    p.host(hw::ELEVATION);
                    p.push_i(i32::from(way.elevation));
                    p.binary("eq");
                });
                for point in &way.points {
                    // At this one, and none nearer to the goal can be
                    // reached now: he waits for the way to clear.
                    p.branch_false(&end, |p| {
                        Self::apart(p, here, |p| p.push_i(*point as i32));
                        p.push_i(1);
                        p.binary("gt");
                    });
                    Self::try_point(&mut p, fast, &taken, |p| p.push_i(*point as i32));
                }
                p.place(&next);
            }
            p.place(&elsewhere);
        }
        self.hops(&mut p, here, (to, fast), (&taken, &end));
        p.place(&taken);
        p.push_i(TAKEN);
        p.store_global(fast);
        p.place(&end);
        self.asm.add(p);
    }

    /// Where no point serves (somebody a fight or a script took off his
    /// ways, or who follows another): some way in the goal's direction, to a
    /// hex nearer to it that is not on the rim.
    fn hops(
        &mut self,
        p: &mut Proc,
        here: u32,
        (to, fast): (u32, u32),
        (taken, end): (&str, &str),
    ) {
        p.branch_false(end, |p| {
            Self::apart(p, here, |p| p.fetch_global(to));
            p.push_i(SURE_STEPS as i32 / 2);
            p.binary("gt");
        });
        let aim = p.temp();
        for steps in HOPS {
            for turn in [0, 1, 5] {
                let next = p.label();
                p.fetch_local(here);
                p.fetch_local(here);
                p.fetch_global(to);
                p.host(hw::ROTATION_TO_TILE);
                p.push_i(turn);
                p.binary("add");
                p.push_i(6);
                p.binary("mod");
                p.push_i(steps);
                p.host(hw::TILE_NUM_IN_DIRECTION);
                p.store_local(aim);
                // Nearer, and off the rim: nobody steps from there again.
                p.branch_false(&next, |p| {
                    p.fetch_local(aim);
                    p.fetch_global(to);
                    p.host(hw::TILE_DISTANCE);
                    Self::apart(p, here, |p| p.fetch_global(to));
                    p.binary("lt");
                });
                for (word, least) in [("mod", 1), ("div", 1)] {
                    p.branch_false(&next, |p| {
                        p.fetch_local(aim);
                        p.push_i(200);
                        p.binary(word);
                        p.push_i(least);
                        p.binary("ge");
                    });
                    p.branch_false(&next, |p| {
                        p.fetch_local(aim);
                        p.push_i(200);
                        p.binary(word);
                        p.push_i(198);
                        p.binary("le");
                    });
                }
                Self::try_point(p, fast, taken, |p| p.fetch_local(aim));
                p.place(&next);
            }
        }
        p.jump(end);
    }

    /// The distance from the hex in `here` to the one `to` pushes.
    fn apart(p: &mut Proc, here: u32, to: impl Fn(&mut Proc)) {
        p.fetch_local(here);
        to(p);
        p.host(hw::TILE_DISTANCE);
    }

    /// Orders the walk to the hex `aim` pushes; `taken` when he sets off.
    fn try_point(p: &mut Proc, fast: u32, taken: &str, aim: impl Fn(&mut Proc)) {
        p.host(hw::SELF_OBJ);
        aim(p);
        p.fetch_global(fast);
        p.host(hw::ANIMATE_MOVE_OBJ_TO_TILE);
        let next = p.label();
        p.branch_false(&next, |p| {
            p.host(hw::SELF_OBJ);
            p.host(hw::ANIM_BUSY);
        });
        p.jump(taken);
        p.place(&next);
    }
}

/// What [`RUN`] holds once a point is taken.
const TAKEN: i32 = -1;
