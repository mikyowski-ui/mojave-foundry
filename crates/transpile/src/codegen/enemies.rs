//! People whose factions are enemies fight each other (contracts 14.143,
//! [`crate::enemies`]).
//!
//! **In the program of somebody who may meet an enemy:**
//!
//! - `en_sit` takes a seat in the lists of his own factions;
//! - `en_on` says whether he fights on his own account now;
//! - `en_find` finds the nearest of his enemies, the player among them while
//!   he is hostile to him: of those he sees, to begin or to join, of all, to
//!   look round at his own turn;
//! - `en_tick`, outside a fight, begins one when he sees his enemy and the
//!   player sees one of the two or is seen by one;
//! - `en_turn`, within a fight, lets him join when he is asked (5), and at
//!   his own turn (4) turn to a clearly nearer enemy.
//!
//! Whoever is in the player's party neither begins nor joins by this rule:
//! he fights with the player ([`super::helpers`]).
//!
//! What he remembers of a fight are program variables, which a load resets:
//! no object of an earlier session is ever read from them.
//!
//! **In `mzzhelp`** a fight in which the player has not aimed at anybody
//! nor been aimed at, his own side's too, ends once, for a whole
//! round, nobody of it saw the player nor was seen by him, or nobody of it
//! aimed at anybody nor moved. After such a standstill who began it does not
//! begin it again while the two stand where they stood.

use super::asm::Proc;
use super::generator::{Gen, Section, locals};
use super::helpers::{FACE, NO_TEAM, alive, put_on, sees, team_of, turn_to, unless};
use super::words as hw;
use crate::enemies::{self, Fighter, SLOTS};
use crate::ir::Call;
use crate::lowered::Outcome;
use crate::runtime_state::{self as rt, hostility};

const SIT: &str = "en_sit";
const ON: &str = "en_on";
const FIND: &str = "en_find";
/// Outside a fight.
pub(super) const TICK: &str = "en_tick";
/// Within one.
pub(super) const TURN: &str = "en_turn";

/// How many hexes nearer another enemy must be than the present opponent,
/// for him to turn from the one to the other. Our own choice.
const CLEARLY: i32 = 3;
/// The engine's perception without the field of view, in hexes a point.
const AHEAD: i32 = 5;
/// `get_critter_stat`'s perception.
const PERCEPTION: i32 = 1;
/// `has_trait`'s selector of an object's direction.
const DIRECTION: i32 = 10;
/// Farther than any two hexes.
const FAR: i32 = 100_000;

/// What a round of a fight between others has had, in one global: somebody
/// of it met the player; somebody aimed or moved.
const MET: i32 = 1;
const DONE: i32 = 2;
/// The value of "a fight between others" once somebody aimed at the player.
const SHOT_AT: i32 = 2;
/// The standstill's global while the fight that stood still is closing; 1
/// after it.
const CLOSING: i32 = 2;

/// The program variables.
#[derive(Clone, Copy)]
struct Vars {
    /// Whether he fights on his own account now.
    on: u32,
    /// The nearest enemy found, 0 none.
    foe: u32,
    /// How far that one is.
    far: u32,
    /// Whom he fights, as far as he knows.
    with: u32,
    /// Whether he was struck since his last turn.
    hit: u32,
    /// Whether only whom he sees counts, for `en_find`.
    seen: u32,
    /// The hexes he and his enemy stood on when he last began.
    at: u32,
    there: u32,
}

/// Pushes the distance of the objects in two temporaries.
fn distance(p: &mut Proc, a: u32, b: u32) {
    p.fetch_local(a);
    p.fetch_local(b);
    p.host(hw::TILE_DISTANCE_OBJS);
}

/// The object `push` pushes in a new temporary.
fn object(p: &mut Proc, push: impl FnOnce(&mut Proc)) -> u32 {
    let t = p.temp();
    push(p);
    p.store_local(t);
    t
}

/// Jumps to `label` unless `who` lives, is shown and is on `other`'s floor.
fn unless_there(p: &mut Proc, who: u32, other: u32, label: &str) {
    unless(p, label, |p| alive(p, who));
    Gen::unless_hidden(p, who, label);
    p.branch_false(label, |p| {
        p.fetch_local(who);
        p.host(hw::ELEVATION);
        p.fetch_local(other);
        p.host(hw::ELEVATION);
        p.binary("eq");
    });
}

/// Pushes whether one of the two sees the other.
fn meet(p: &mut Proc, a: u32, b: u32) {
    sees(p, a, b);
    sees(p, b, a);
    p.binary("bor");
}

impl Gen<'_, '_> {
    fn fighter(&self) -> Option<Fighter> {
        let base = self.actor.as_ref()?;
        self.ctx.module.enemies.fighters.get(base).cloned()
    }

    /// Whether the running actor may meet an enemy by faction.
    pub(crate) fn meets_enemies(&self) -> bool {
        self.actor
            .as_ref()
            .is_some_and(|b| self.ctx.module.enemies.fighters.contains_key(b))
    }

    /// The globals of a fight between others: whether it is one, and what
    /// this round has had ([`MET`], [`DONE`]).
    fn others(&self) -> Option<(u32, u32)> {
        Some((
            self.ctx.numbers.global(&enemies::others_global())?,
            self.ctx.numbers.global(&enemies::met_global())?,
        ))
    }

    fn stood_still(&self) -> Option<u32> {
        self.ctx.numbers.global(&enemies::still_global())
    }

    /// Notes for this round of a fight between others what `bit` says.
    fn round_had(&mut self, p: &mut Proc, bit: i32) {
        if let Some((_, met)) = self.others() {
            self.set_global_with(p, met, |s, p| {
                s.get_global(p, met);
                p.push_i(bit);
                p.binary("bor");
            });
        }
    }

    fn enemy_vars(&mut self) -> Vars {
        Vars {
            on: self.asm.pvar("e_on", 0),
            foe: self.asm.pvar("e_foe", 0),
            far: self.asm.pvar("e_far", 0),
            with: self.asm.pvar("e_with", 0),
            hit: self.asm.pvar("e_hit", 0),
            seen: self.asm.pvar("e_seen", 0),
            at: self.asm.pvar("e_at", -1),
            there: self.asm.pvar("e_there", -1),
        }
    }

    /// The first seat of a list. The seats of one list follow each other.
    fn seats(&self, list: usize) -> Option<u32> {
        let first = self.ctx.numbers.global(&enemies::seat_global(list, 0))?;
        let last = self
            .ctx
            .numbers
            .global(&enemies::seat_global(list, SLOTS - 1))?;
        assert_eq!(
            last,
            first + SLOTS as u32 - 1,
            "the seats of list {list} do not follow each other"
        );
        Some(first)
    }

    /// `SetEnemy` or `SetAlly` between two factions, neither the player's:
    /// whether somebody may meet by it.
    pub(crate) fn set_between(&mut self, p: &mut Proc, call: &Call, name: &str) -> bool {
        let (Some(a), Some(b)) = (
            super::runtime::form_at(call, 0),
            super::runtime::form_at(call, 1),
        ) else {
            return false;
        };
        let Some(g) = self
            .ctx
            .module
            .enemies
            .pair_of(a, b)
            .and_then(|n| self.ctx.numbers.global(&enemies::pair_global(n)))
        else {
            return false;
        };
        // Peace needs both sides' neutral flags: either side's word makes
        // enemies.
        let neutral = |n| super::runtime::int_at(call, n).is_some_and(|v| v != 0);
        let value = match name {
            "SetEnemy" if neutral(2) && neutral(3) => hostility::NEUTRAL,
            "SetEnemy" => hostility::ENEMY,
            _ if neutral(2) && neutral(3) => hostility::FRIEND,
            _ => hostility::ALLY,
        };
        self.set_global(p, g, value);
        self.count_in(Section::Packages, Outcome::Compiled, "");
        true
    }

    /// Runs `body` for each list, with its first seat in `seat` and what
    /// `lists` pushes true: one loop over the lists, the code of `body` once.
    fn each_list(
        &mut self,
        p: &mut Proc,
        lists: &[(u32, usize, Option<usize>)],
        body: impl FnOnce(&mut Self, &mut Proc, u32, &str),
    ) {
        let (turn, seat) = (p.temp(), p.temp());
        p.push_i(0);
        p.store_local(turn);
        let (next, done, scan) = (p.label(), p.label(), p.label());
        p.place(&next);
        p.fetch_local(turn);
        p.push_i(1);
        p.binary("add");
        p.store_local(turn);
        for (n, (first, side, foe)) in lists.iter().enumerate() {
            let other = p.label();
            p.branch_false(&other, |p| {
                p.fetch_local(turn);
                p.push_i(n as i32 + 1);
                p.binary("eq");
            });
            self.unless_side_counts(p, *side, *foe, &next);
            p.push_i(*first as i32);
            p.store_local(seat);
            p.jump(&scan);
            p.place(&other);
        }
        p.jump(&done);
        p.place(&scan);
        body(self, p, seat, &next);
        p.jump(&next);
        p.place(&done);
    }

    /// Jumps to `label` unless the actor is a member of the side now, and
    /// the foe is its enemy now.
    fn unless_side_counts(&mut self, p: &mut Proc, side: usize, foe: Option<usize>, label: &str) {
        let Some((base, fighter)) = self.actor.clone().zip(self.fighter()) else {
            return;
        };
        let side = &fighter.sides[side];
        let member = self
            .ctx
            .module
            .runtime
            .ordinal(&side.faction)
            .and_then(|o| self.ctx.numbers.global(&rt::actor_member_global(&base, o)));
        if let Some(m) = member {
            p.branch_false(label, |p| self.get_global(p, m));
        }
        let Some(foe) = foe.map(|f| &side.foes[f]) else {
            return;
        };
        if let Some(g) = foe
            .pair
            .and_then(|n| self.ctx.numbers.global(&enemies::pair_global(n)))
        {
            p.branch_false(label, |p| {
                self.get_global(p, g);
                p.push_i(hostility::ENEMY);
                p.binary("eq");
                if foe.enemy {
                    self.get_global(p, g);
                    p.push_i(hostility::SOURCE);
                    p.binary("eq");
                    p.binary("bor");
                }
            });
        }
    }

    /// The procedures of somebody who may meet an enemy.
    pub(crate) fn enemy_procs(&mut self) {
        let Some(fighter) = self.fighter() else {
            return;
        };
        let v = self.enemy_vars();
        self.sit_proc(&fighter);
        self.on_proc(&fighter, v);
        self.find_proc(&fighter, v);
        self.begin_proc(v);
        self.turn_proc(v);
        self.count_in(Section::Packages, Outcome::Compiled, "");
    }

    fn sit_proc(&mut self, fighter: &Fighter) {
        let mut proc = Proc::new(SIT);
        self.scope.temps.clear();
        let p = &mut proc;
        let end = p.label();
        let me = object(p, |p| p.host(hw::SELF_OBJ));
        let dude = object(p, |p| p.host(hw::DUDE_OBJ));
        unless_there(p, me, dude, &end);
        self.when_disabled(p, &end);
        self.unless_here(p, &end);
        let lists: Vec<_> = fighter
            .sides
            .iter()
            .enumerate()
            .filter_map(|(n, s)| Some((self.seats(s.list?)?, n, None)))
            .collect();
        self.each_list(p, &lists, |_, p, seat, next| {
            // A free seat, or the one of who is farthest from him.
            let (n, best, far, who) = (p.temp(), p.temp(), p.temp(), p.temp());
            p.push_i(0);
            p.store_local(best);
            distance(p, me, dude);
            p.store_local(far);
            p.push_i(0);
            p.store_local(n);
            let (again, full, step, free) = (p.label(), p.label(), p.label(), p.label());
            p.place(&again);
            p.branch_false(&full, |p| {
                p.fetch_local(n);
                p.push_i(SLOTS as i32);
                p.binary("lt");
            });
            p.fetch_local(seat);
            p.fetch_local(n);
            p.binary("add");
            p.host(hw::GLOBAL_VAR);
            p.store_local(who);
            unless(p, &free, |p| p.fetch_local(who));
            // He sits already.
            p.branch_false(next, |p| {
                p.fetch_local(who);
                p.fetch_local(me);
                p.binary("ne");
            });
            unless_there(p, who, me, &free);
            p.branch_false(&step, |p| {
                distance(p, who, dude);
                p.fetch_local(far);
                p.binary("gt");
            });
            distance(p, who, dude);
            p.store_local(far);
            let take = p.label();
            p.jump(&take);
            p.place(&free);
            p.push_i(FAR);
            p.store_local(far);
            p.place(&take);
            p.fetch_local(seat);
            p.fetch_local(n);
            p.binary("add");
            p.store_local(best);
            p.place(&step);
            p.fetch_local(n);
            p.push_i(1);
            p.binary("add");
            p.store_local(n);
            p.jump(&again);
            p.place(&full);
            unless(p, next, |p| p.fetch_local(best));
            p.fetch_local(best);
            p.fetch_local(me);
            p.host(hw::SET_GLOBAL_VAR);
        });
        p.place(&end);
        self.asm.add(proc);
    }

    fn on_proc(&mut self, fighter: &Fighter, v: Vars) {
        let mut proc = Proc::new(ON);
        self.scope.temps.clear();
        let p = &mut proc;
        let end = p.label();
        p.push_i(0);
        p.store_global(v.on);
        match self.own_aggression() {
            Some(g) => p.branch_false(&end, |p| {
                self.get_global(p, g);
                p.push_i(0);
                p.binary("gt");
            }),
            None if fighter.aggression == 0 => {
                p.place(&end);
                self.asm.add(proc);
                return;
            }
            None => {}
        }
        let me = object(p, |p| p.host(hw::SELF_OBJ));
        let dude = object(p, |p| p.host(hw::DUDE_OBJ));
        unless_there(p, me, dude, &end);
        // Whoever travels with the player leaves the beginning to him.
        p.branch_false(&end, |p| {
            p.fetch_local(me);
            p.host(hw::OBJ_PID);
            p.host(super::runtime::words::PARTY_MEMBER_OBJ);
            p.fetch_local(me);
            p.binary("ne");
        });
        p.branch_false(&end, |p| {
            p.push_i(locals::FLAGS as i32);
            p.host(hw::LOCAL_VAR);
            p.push_i(locals::INACTIVE);
            p.binary("band");
            p.unary("not");
        });
        self.when_disabled(p, &end);
        self.unless_here(p, &end);
        self.when_restrained(p, |_, p| p.jump(&end));
        // A conversation of his own runs (above 0; -1 is one that is over).
        if let Some((state, _)) = self.cv_local {
            p.branch_false(&end, |p| {
                self.get_local(p, state);
                p.push_i(0);
                p.binary("le");
            });
        }
        // The package he follows holds him back.
        for slot in &fighter.held {
            p.branch_false(&end, |p| {
                self.get_local(p, locals::PKG);
                p.push_i(*slot as i32 + 1);
                p.binary("ne");
            });
        }
        // This one does not once a script made him very aggressive.
        if let Some(g) = self.own_aggression() {
            for slot in &fighter.until_very {
                p.branch_false(&end, |p| {
                    self.get_local(p, locals::PKG);
                    p.push_i(*slot as i32 + 1);
                    p.binary("ne");
                    self.get_global(p, g);
                    p.push_i(i32::from(crate::enemies::VERY));
                    p.binary("ge");
                    p.binary("bor");
                });
            }
        }
        p.push_i(1);
        p.store_global(v.on);
        p.place(&end);
        self.asm.add(proc);
    }

    /// Jumps to `label` when only whom he sees counts, and he does not see
    /// the one in `who`.
    fn unless_noticed(p: &mut Proc, me: u32, who: u32, v: Vars, label: &str) {
        let any = p.label();
        unless(p, &any, |p| p.fetch_global(v.seen));
        unless(p, label, |p| sees(p, me, who));
        p.place(&any);
    }

    /// Finds the nearest enemy, only among those he sees when `seen`.
    fn find(p: &mut Proc, v: Vars, seen: bool) {
        p.push_i(i32::from(seen));
        p.store_global(v.seen);
        p.call_stmt(FIND);
    }

    fn find_proc(&mut self, fighter: &Fighter, v: Vars) {
        let mut proc = Proc::new(FIND);
        self.scope.temps.clear();
        let p = &mut proc;
        let me = object(p, |p| p.host(hw::SELF_OBJ));
        p.push_i(0);
        p.store_global(v.foe);
        p.push_i(FAR);
        p.store_global(v.far);
        // The player is one of them while the actor is hostile to him.
        if self.hostile() || self.faction_hostility_live() {
            let peace = p.label();
            self.unless_hostile(p, &peace);
            let dude = object(p, |p| p.host(hw::DUDE_OBJ));
            Self::unless_noticed(p, me, dude, v, &peace);
            p.fetch_local(dude);
            p.store_global(v.foe);
            distance(p, me, dude);
            p.store_global(v.far);
            p.place(&peace);
        }
        let lists: Vec<_> = fighter
            .sides
            .iter()
            .enumerate()
            .flat_map(|(n, s)| s.foes.iter().enumerate().map(move |(k, f)| (f.list, n, k)))
            .filter_map(|(list, n, k)| Some((self.seats(list)?, n, Some(k))))
            .collect();
        self.each_list(p, &lists, |_, p, seat, next| {
            let (n, who) = (p.temp(), p.temp());
            p.push_i(0);
            p.store_local(n);
            let (again, step) = (p.label(), p.label());
            p.place(&again);
            p.branch_false(next, |p| {
                p.fetch_local(n);
                p.push_i(SLOTS as i32);
                p.binary("lt");
            });
            p.fetch_local(seat);
            p.fetch_local(n);
            p.binary("add");
            p.host(hw::GLOBAL_VAR);
            p.store_local(who);
            unless(p, &step, |p| p.fetch_local(who));
            p.branch_false(&step, |p| {
                p.fetch_local(who);
                p.fetch_local(me);
                p.binary("ne");
            });
            unless_there(p, who, me, &step);
            // His own team is no enemy, whatever else the two belong to.
            p.branch_false(&step, |p| {
                team_of(p, who);
                team_of(p, me);
                p.binary("ne");
                team_of(p, me);
                p.push_i(NO_TEAM);
                p.binary("eq");
                p.binary("bor");
            });
            p.branch_false(&step, |p| {
                distance(p, me, who);
                p.fetch_global(v.far);
                p.binary("lt");
            });
            Self::unless_noticed(p, me, who, v, &step);
            p.fetch_local(who);
            p.store_global(v.foe);
            distance(p, me, who);
            p.store_global(v.far);
            p.place(&step);
            p.fetch_local(n);
            p.push_i(1);
            p.binary("add");
            p.store_local(n);
            p.jump(&again);
        });
        self.asm.add(proc);
    }

    fn begin_proc(&mut self, v: Vars) {
        let mut proc = Proc::new(TICK);
        self.scope.temps.clear();
        let p = &mut proc;
        let end = p.label();
        for var in [v.with, v.hit] {
            p.push_i(0);
            p.store_global(var);
        }
        p.call_stmt(SIT);
        p.call_stmt(ON);
        unless(p, &end, |p| p.fetch_global(v.on));
        Self::find(p, v, true);
        unless(p, &end, |p| p.fetch_global(v.foe));
        let me = object(p, |p| p.host(hw::SELF_OBJ));
        let dude = object(p, |p| p.host(hw::DUDE_OBJ));
        let foe = object(p, |p| p.fetch_global(v.foe));
        // The player himself is the hostility rule's.
        p.branch_false(&end, |p| {
            p.fetch_local(foe);
            p.fetch_local(dude);
            p.binary("ne");
        });
        p.branch_false(&end, |p| {
            meet(p, me, dude);
            meet(p, foe, dude);
            p.binary("bor");
        });
        // The last fight stood still, and both stand where they stood.
        if let Some(still) = self.stood_still() {
            p.branch_false(&end, |p| {
                self.get_global(p, still);
                p.unary("not");
                for (who, var) in [(me, v.at), (foe, v.there)] {
                    p.fetch_local(who);
                    p.host(hw::TILE_NUM);
                    p.fetch_global(var);
                    p.binary("ne");
                    p.binary("bor");
                }
            });
        }
        for (who, var) in [(me, v.at), (foe, v.there)] {
            p.fetch_local(who);
            p.host(hw::TILE_NUM);
            p.store_global(var);
        }
        if let Some((others, met)) = self.others() {
            self.set_global(p, others, 1);
            // Its first round, begun in the middle, is a full one.
            self.set_global(p, met, MET | DONE);
        }
        p.fetch_local(foe);
        p.store_global(v.with);
        p.fetch_local(me);
        p.fetch_local(foe);
        p.host_stmt(hw::ATTACK_SETUP);
        p.place(&end);
        self.asm.add(proc);
    }

    fn turn_proc(&mut self, v: Vars) {
        let mut proc = Proc::new(TURN);
        self.scope.temps.clear();
        let p = &mut proc;
        let (end, own, asked) = (p.label(), p.label(), p.label());
        p.branch_false(&end, |p| {
            p.host(hw::FIXED_PARAM);
            p.push_i(4);
            p.binary("eq");
            p.host(hw::FIXED_PARAM);
            p.push_i(5);
            p.binary("eq");
            p.binary("bor");
        });
        p.call_stmt(SIT);
        let me = object(p, |p| p.host(hw::SELF_OBJ));
        let dude = object(p, |p| p.host(hw::DUDE_OBJ));
        // Whoever stands by the player fights as the engine lets him.
        if let Some(local) = self.help_local {
            p.branch_false(&end, |p| {
                self.get_local(p, local);
                p.unary("not");
            });
        }
        p.branch_false(&asked, |p| {
            p.host(hw::FIXED_PARAM);
            p.push_i(4);
            p.binary("eq");
        });
        p.jump(&own);

        // Asked whether to join.
        p.place(&asked);
        p.call_stmt(ON);
        unless(p, &end, |p| p.fetch_global(v.on));
        Self::find(p, v, true);
        let foe = object(p, |p| p.fetch_global(v.foe));
        unless(p, &end, |p| p.fetch_local(foe));
        p.branch_false(&end, |p| {
            p.fetch_local(foe);
            p.fetch_local(dude);
            p.binary("ne");
        });
        p.fetch_local(foe);
        p.store_global(v.with);
        p.fetch_local(me);
        p.fetch_local(foe);
        p.host_stmt(hw::ATTACK_SETUP);
        p.jump(&end);

        // His own turn.
        p.place(&own);
        // He or his opponent meets the player, as when it began.
        let apart = p.label();
        let with = object(p, |p| p.fetch_global(v.with));
        let alone = p.label();
        let met = p.temp();
        meet(p, me, dude);
        p.store_local(met);
        unless(p, &alone, |p| p.fetch_local(with));
        unless_there(p, with, me, &alone);
        meet(p, with, dude);
        p.fetch_local(met);
        p.binary("bor");
        p.store_local(met);
        p.place(&alone);
        unless(p, &apart, |p| p.fetch_local(met));
        self.round_had(p, MET);
        p.place(&apart);
        // Who struck him since his last turn comes first.
        let calm = p.label();
        unless(p, &calm, |p| p.fetch_global(v.hit));
        p.push_i(0);
        p.store_global(v.hit);
        p.jump(&end);
        p.place(&calm);
        p.call_stmt(ON);
        unless(p, &end, |p| p.fetch_global(v.on));
        Self::find(p, v, false);
        let foe = object(p, |p| p.fetch_global(v.foe));
        unless(p, &end, |p| p.fetch_local(foe));
        let with = object(p, |p| p.fetch_global(v.with));
        p.branch_false(&end, |p| {
            p.fetch_local(foe);
            p.fetch_local(with);
            p.binary("ne");
        });
        // Near enough to be noticed without looking there.
        p.branch_false(&end, |p| {
            p.fetch_global(v.far);
            p.fetch_local(me);
            p.push_i(PERCEPTION);
            p.host(hw::GET_CRITTER_STAT);
            p.push_i(AHEAD);
            p.binary("mul");
            p.binary("le");
        });
        // The present one stays while in sight and not clearly farther.
        let leave = p.label();
        unless(p, &leave, |p| p.fetch_local(with));
        unless_there(p, with, me, &leave);
        unless(p, &leave, |p| sees(p, me, with));
        p.branch_false(&end, |p| {
            distance(p, me, with);
            p.fetch_global(v.far);
            p.binary("sub");
            p.push_i(CLEARLY);
            p.binary("ge");
        });
        p.place(&leave);
        let look = p.temp();
        p.push_i(hw::OBJECT_TRAIT);
        p.fetch_local(me);
        p.push_i(DIRECTION);
        p.host(hw::HAS_TRAIT);
        p.store_local(look);
        turn_to(p, me, foe);
        let unseen = p.label();
        unless(p, &unseen, |p| sees(p, me, foe));
        // On the opponent's own team for a moment, the engine lets go of
        // him, and looks for the nearest it perceives. Nothing runs between
        // the two words.
        let (nobody, team, his) = (p.label(), p.temp(), p.temp());
        unless(p, &nobody, |p| p.fetch_local(with));
        team_of(p, me);
        p.store_local(team);
        team_of(p, with);
        p.store_local(his);
        put_on(p, |p| p.fetch_local(me), |p| p.fetch_local(his));
        put_on(p, |p| p.fetch_local(me), |p| p.fetch_local(team));
        p.place(&nobody);
        p.fetch_local(foe);
        p.store_global(v.with);
        p.jump(&end);
        p.place(&unseen);
        p.fetch_local(me);
        p.push_i(FACE);
        p.fetch_local(look);
        p.host(hw::ANIM);
        p.place(&end);
        self.asm.add(proc);
    }

    /// In `damage_p_proc`: who struck him is his opponent now, as the
    /// engine has it.
    pub(crate) fn enemy_hit(&mut self, p: &mut Proc) {
        if !self.meets_enemies() {
            return;
        }
        let v = self.enemy_vars();
        let end = p.label();
        let from = object(p, |p| p.host(hw::SOURCE_OBJ));
        unless(p, &end, |p| p.fetch_local(from));
        // Not one that was meant for somebody else.
        if let Some(aimed) = self.aimed() {
            p.branch_false(&end, |p| {
                self.get_global(p, aimed);
                p.unary("not");
                self.get_global(p, aimed);
                p.host(hw::SELF_OBJ);
                p.binary("eq");
                p.binary("bor");
            });
        }
        p.fetch_local(from);
        p.store_global(v.with);
        p.push_i(1);
        p.store_global(v.hit);
        p.place(&end);
    }

    /// In the turn hook, before anybody's turn: where he stands.
    pub(super) fn others_start(&mut self, p: &mut Proc, event: u32, who: u32) {
        if self.others().is_none() {
            return;
        }
        let from = self.asm.pvar("o_from", -1);
        let skip = p.label();
        p.branch_false(&skip, |p| {
            p.fetch_local(event);
            p.push_i(1);
            p.binary("eq");
        });
        p.fetch_local(who);
        p.host(hw::TILE_NUM);
        p.store_global(from);
        if let Some(time) = self.ctx.numbers.global(&enemies::time_global()) {
            self.set_global_with(p, time, |_, p| p.host(hw::GAME_TIME));
        }
        p.place(&skip);
    }

    /// In the roll hook: somebody aims. Once it is the player himself, the
    /// fight is his, and he ends it; one of his side does not make it so. Shot
    /// at, he is in it wherever he stands, but it still ends when nobody of
    /// it aims or moves any more.
    pub(super) fn others_roll(&mut self, p: &mut Proc, from: u32, to: u32) {
        let Some((others, _)) = self.others() else {
            return;
        };
        self.round_had(p, DONE);
        let (end, not_his) = (p.label(), p.label());
        p.branch_false(&not_his, |p| {
            p.fetch_local(from);
            p.host(hw::DUDE_OBJ);
            p.binary("eq");
        });
        self.set_global(p, others, 0);
        p.jump(&end);
        p.place(&not_his);
        p.branch_false(&end, |p| {
            self.get_global(p, others);
            p.fetch_local(to);
            p.host(hw::DUDE_OBJ);
            p.binary("eq");
            p.binary("band");
        });
        self.set_global(p, others, SHOT_AT);
        p.place(&end);
    }

    /// In the turn hook, at the end of the turn of the critter in `who`:
    /// whether he moved; after the player's, a fight between others is over
    /// that nobody of it brings near him, or that stands still.
    pub(super) fn others_turn(&mut self, p: &mut Proc, event: u32, who: u32) {
        let Some((others, met)) = self.others() else {
            return;
        };
        let (skip, stays, his) = (p.label(), p.label(), p.label());
        unless(p, &skip, |p| {
            p.fetch_local(event);
            p.unary("not");
        });
        p.branch_false(&his, |p| {
            p.fetch_local(who);
            p.host(hw::DUDE_OBJ);
            p.binary("ne");
        });
        let from = self.asm.pvar("o_from", -1);
        p.branch_false(&skip, |p| {
            p.fetch_local(who);
            p.host(hw::TILE_NUM);
            p.fetch_global(from);
            p.binary("ne");
        });
        self.round_had(p, DONE);
        p.jump(&skip);
        p.place(&his);
        // Shot at, he is in it near or far, until it stands still.
        let had = p.temp();
        self.get_global(p, met);
        self.get_global(p, others);
        p.push_i(SHOT_AT);
        p.binary("eq");
        p.push_i(MET);
        p.binary("mul");
        p.binary("bor");
        p.store_local(had);
        p.branch_false(&stays, |p| {
            self.get_global(p, others);
            p.push_i(0);
            p.binary("ne");
            p.fetch_local(had);
            p.push_i(MET | DONE);
            p.binary("ne");
            p.binary("band");
        });
        // He was met, so it stood still.
        if let Some(still) = self.stood_still() {
            let gone = p.label();
            p.branch_false(&gone, |p| {
                p.fetch_local(had);
                p.push_i(MET);
                p.binary("eq");
            });
            self.set_global(p, still, CLOSING);
            p.place(&gone);
        }
        p.push_i(0);
        p.push_i(-1);
        p.host_stmt(hw::MOD_SET_HOOK_RETURN);
        p.place(&stays);
        self.set_global(p, met, 0);
        p.place(&skip);
    }

    /// The fight is over: whether it stood still.
    pub(super) fn others_end(&mut self, p: &mut Proc) {
        if let Some(still) = self.stood_still() {
            self.set_global_with(p, still, |s, p| {
                s.get_global(p, still);
                p.push_i(CLOSING);
                p.binary("eq");
            });
        }
        self.others_over(p);
    }

    /// A map is entered: no fight between others, unless a game saved within
    /// one was loaded. The engine then goes on with the fight, at the time of
    /// its last turn; its round begins in the middle and is a full one.
    pub(super) fn others_enter(&mut self, p: &mut Proc) {
        let Some((others, met)) = self.others() else {
            return;
        };
        let Some(time) = self.ctx.numbers.global(&enemies::time_global()) else {
            return;
        };
        let (over, end) = (p.label(), p.label());
        unless(p, &over, |p| {
            self.get_global(p, others);
        });
        p.branch_false(&over, |p| {
            self.get_global(p, time);
            p.host(hw::GAME_TIME);
            p.binary("eq");
        });
        self.set_global(p, met, MET | DONE);
        p.jump(&end);
        p.place(&over);
        self.others_over(p);
        p.place(&end);
    }

    /// The fight is over.
    pub(super) fn others_over(&mut self, p: &mut Proc) {
        if let Some((others, met)) = self.others() {
            self.set_global(p, others, 0);
            self.set_global(p, met, 0);
        }
    }

    /// A map is entered, or a game loaded: nobody sits anywhere.
    pub(super) fn clear_seats(&mut self, p: &mut Proc) {
        if let Some(still) = self.stood_still() {
            self.set_global(p, still, 0);
        }
        for list in 0..self.ctx.module.enemies.lists.len() {
            for seat in 0..SLOTS {
                if let Some(g) = self.ctx.numbers.global(&enemies::seat_global(list, seat)) {
                    self.set_global(p, g, 0);
                }
            }
        }
    }
}
