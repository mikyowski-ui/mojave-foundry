//! People who stand by the player in a fight (contracts 14.126,
//! [`crate::helpers`]).
//!
//! **The program `mzzhelp`** keeps what the fight is about:
//!
//! - `roll`, on `HOOK_AFTERHITROLL` (misses too): an outsider's roll at the
//!   player's side makes that one the striker; the player's side rolling at
//!   somebody else first makes it his doing. A helper's roll at somebody
//!   who has no part in it misses.
//! - `hit`, on `HOOK_COMBATDAMAGE`: the acting helper leaves the player's
//!   team for the blow, so that the engine does not credit a kill to him.
//! - `turn`, on `HOOK_COMBATTURN`: that one is back at the turn's end; the
//!   fight's end clears everything, and so does a map's entry.
//! - `hit` and `turn` first serve the companions who are knocked out
//!   instead of killed ([`crate::companions`]).
//!
//! **In a helper's own program** one local says where it stands: 0 not
//! helping, `team + 1` helping (the team it had), the same negative after a
//! stray shot of the player's side hit it: then it does nothing more until
//! an outsider strikes it. While it helps it is on the player's team, so
//! the engine itself finds whom to fight, and ends the fight when nobody
//! else is left.
//!
//! **In the program of somebody hostile** its own turn takes back "his
//! doing", when that named it or one of its own.

use super::asm::Proc;
use super::generator::{Gen, Section};
use super::words as hw;
use crate::helpers::{self, Bond, HIT, REACH, ROLL, TEAM, TURN, Tie};
use crate::ir::{FormKey, RefExpr};
use crate::lowered::Outcome;
use crate::runtime_state::{self as rt, hostility};

/// The team a critter has that nobody gave one.
pub(super) const NO_TEAM: i32 = 99;
/// `has_trait`'s selector of an object's team.
const TEAM_OF: i32 = 6;
/// `anim`'s selector that only turns.
pub(super) const FACE: i32 = 1000;
/// A roll that misses.
const MISS: i32 = 1;

/// Pushes the team of the object in a temporary.
pub(super) fn team_of(p: &mut Proc, who: u32) {
    p.push_i(hw::OBJECT_TRAIT);
    p.fetch_local(who);
    p.push_i(TEAM_OF);
    p.host(hw::HAS_TRAIT);
}

/// Jumps to `label` when what `value` pushes is 0.
pub(super) fn unless(p: &mut Proc, label: &str, value: impl FnOnce(&mut Proc)) {
    p.branch_false(label, value);
}

/// Jumps to `label` when the object in `who` is on the player's team, or
/// when it is not, by `on`.
fn unless_side(p: &mut Proc, who: u32, on: bool, label: &str) {
    p.branch_false(label, |p| {
        team_of(p, who);
        p.push_i(0);
        p.binary(if on { "eq" } else { "ne" });
    });
}

/// Pushes 1 when the critter in `who` lives.
pub(super) fn alive(p: &mut Proc, who: u32) {
    p.fetch_local(who);
    p.host(hw::CRITTER_STATE);
    p.push_i(1);
    p.binary("band");
    p.unary("not");
}

/// Puts the object `who` pushes on the team `team` pushes.
pub(super) fn put_on(p: &mut Proc, who: impl FnOnce(&mut Proc), team: impl FnOnce(&mut Proc)) {
    who(p);
    p.push_i(hw::OBJECT_TRAIT);
    p.push_i(TEAM_OF);
    team(p);
    p.host_stmt(hw::CRITTER_ADD_TRAIT);
}

/// Jumps to `label` unless the objects in `a` and `b` are of one kind: of
/// one team that is a team, or of one prototype.
fn unless_akin(p: &mut Proc, a: u32, b: u32, label: &str) {
    let yes = p.label();
    let teams = p.label();
    p.branch_false(&teams, |p| {
        team_of(p, a);
        team_of(p, b);
        p.binary("eq");
    });
    p.branch_false(&teams, |p| {
        team_of(p, a);
        p.push_i(NO_TEAM);
        p.binary("ne");
    });
    p.jump(&yes);
    p.place(&teams);
    p.branch_false(label, |p| {
        p.fetch_local(a);
        p.host(hw::OBJ_PID);
        p.fetch_local(b);
        p.host(hw::OBJ_PID);
        p.binary("eq");
    });
    p.place(&yes);
}

/// Pushes whether the objects are within a helper's reach.
fn near(p: &mut Proc, a: u32, b: u32) {
    p.fetch_local(a);
    p.fetch_local(b);
    p.host(hw::TILE_DISTANCE_OBJS);
    p.push_i(REACH);
    p.binary("le");
}

/// Pushes whether `a` sees `b`.
pub(super) fn sees(p: &mut Proc, a: u32, b: u32) {
    p.fetch_local(a);
    p.fetch_local(b);
    p.host(hw::OBJ_CAN_SEE_OBJ);
}

impl Gen<'_, '_> {
    /// Pushes `GetLOS` (contracts 14.194): the engine's own test of sight,
    /// for two placed objects on one storey, neither hidden, seen by one who
    /// lives. The test's ray reports only what blocks movement, which a dead
    /// body does not: a body is seen from [`BODY_SIGHT`] hexes.
    pub(super) fn line_of_sight(&mut self, p: &mut Proc, on: &Option<RefExpr>, other: &RefExpr) {
        let a = p.temp();
        let b = p.temp();
        self.subject(p, on);
        p.store_local(a);
        self.object(p, other);
        p.store_local(b);
        let no = p.label();
        let body = p.label();
        let end = p.label();
        p.branch_false(&no, |p| p.fetch_local(a));
        p.branch_false(&no, |p| p.fetch_local(b));
        p.branch_false(&no, |p| {
            for who in [a, b] {
                p.fetch_local(who);
                p.host(hw::ELEVATION);
            }
            p.binary("eq");
        });
        Self::unless_hidden(p, a, &no);
        Self::unless_hidden(p, b, &no);
        p.branch_false(&no, |p| alive(p, a));
        // `critter_state` answers 1 for the dead, and for what is no
        // critter at all, which the ray passes by as well.
        p.branch_false(&body, |p| {
            p.fetch_local(b);
            p.host(hw::CRITTER_STATE);
            p.push_i(1);
            p.binary("band");
        });
        p.fetch_local(a);
        p.fetch_local(b);
        p.host(hw::TILE_DISTANCE_OBJS);
        p.push_i(BODY_SIGHT);
        p.binary("le");
        p.jump(&end);
        p.place(&body);
        sees(p, a, b);
        p.jump(&end);
        p.place(&no);
        p.push_i(0);
        p.place(&end);
    }
}

/// How far a dead body is seen (14.194), in hexes.
const BODY_SIGHT: i32 = 10;

/// Turns `a` to `b` at once.
pub(super) fn turn_to(p: &mut Proc, a: u32, b: u32) {
    p.fetch_local(a);
    p.push_i(FACE);
    for who in [a, b] {
        p.fetch_local(who);
        p.host(hw::TILE_NUM);
    }
    p.host(hw::ROTATION_TO_TILE);
    p.host(hw::ANIM);
}

/// The globals of a fight, by their numbers.
#[derive(Clone, Copy)]
struct Fight {
    striker: u32,
    doing: u32,
    acting: u32,
    aimed: u32,
    lent: u32,
    lent_team: u32,
}

impl Gen<'_, '_> {
    /// The global of whom the last roll was aimed at.
    pub(super) fn aimed(&self) -> Option<u32> {
        self.fight().map(|g| g.aimed)
    }

    fn fight(&self) -> Option<Fight> {
        let of = |id| self.ctx.numbers.global(&id);
        Some(Fight {
            striker: of(helpers::striker_global())?,
            doing: of(helpers::doing_global())?,
            acting: of(helpers::acting_global())?,
            aimed: of(helpers::aimed_global())?,
            lent: of(helpers::lent_global())?,
            lent_team: of(helpers::lent_team_global())?,
        })
    }

    /// Reads a global into a new temporary.
    fn global_temp(&mut self, p: &mut Proc, global: u32) -> u32 {
        let t = p.temp();
        self.get_global(p, global);
        p.store_local(t);
        t
    }

    /// Reads a hook argument into a new temporary.
    pub(super) fn argument(p: &mut Proc, index: i32) -> u32 {
        let t = p.temp();
        p.push_i(index);
        p.host(hw::MOD_GET_HOOK_ARG);
        p.store_local(t);
        t
    }

    /// The program's procedures.
    pub fn help_program(&mut self) {
        self.scope.has_self = false;
        self.scope.owner = "helpers in a fight".to_owned();
        self.scope.section = Some(Section::Scripts);
        self.local_count = 0;
        let Some(g) = self.fight() else { return };
        self.asm.add(Proc::new("start"));

        let mut roll = Proc::new(ROLL);
        let p = &mut roll;
        self.scope.temps.clear();
        let end = p.label();
        let from = Self::argument(p, 1);
        let to = Self::argument(p, 2);
        unless(p, &end, |p| p.fetch_local(from));
        unless(p, &end, |p| p.fetch_local(to));
        self.lend_back(p, g);
        self.set_global_with(p, g.aimed, |_, p| p.fetch_local(to));
        self.others_roll(p, from, to);
        let striker = self.global_temp(p, g.striker);
        let ours = p.label();
        unless_side(p, from, false, &ours);
        // An outsider: the first at the player's side is the striker, and
        // the next one once that one is dead.
        unless_side(p, to, true, &end);
        let free = p.label();
        unless(p, &free, |p| p.fetch_local(striker));
        p.branch_false(&end, |p| {
            alive(p, striker);
            p.unary("not");
        });
        p.place(&free);
        self.set_global_with(p, g.striker, |_, p| p.fetch_local(from));
        p.jump(&end);

        p.place(&ours);
        let other = p.label();
        unless(p, &other, |p| p.fetch_local(striker));
        p.branch_false(&end, |p| {
            p.fetch_local(to);
            p.fetch_local(striker);
            p.binary("ne");
        });
        // Those of the striker's kind are in it too.
        let stranger = p.label();
        unless_akin(p, to, striker, &stranger);
        p.jump(&end);
        p.place(&stranger);
        // The acting helper leaves strangers alone.
        let not_acting = p.label();
        p.branch_false(&not_acting, |p| {
            self.get_global(p, g.acting);
            p.fetch_local(from);
            p.binary("eq");
        });
        p.push_i(0);
        p.push_i(MISS);
        p.host_stmt(hw::MOD_SET_HOOK_RETURN);
        p.jump(&end);
        p.place(&not_acting);
        // A fight is on: only he himself makes a stranger his doing.
        p.branch_false(&end, |p| {
            p.fetch_local(from);
            p.host(hw::DUDE_OBJ);
            p.binary("eq");
        });
        p.place(&other);
        p.branch_false(&end, |p| {
            self.get_global(p, g.doing);
            p.unary("not");
        });
        // At one of his own only he himself means it.
        let meant = p.label();
        unless_side(p, to, true, &meant);
        p.branch_false(&end, |p| {
            p.fetch_local(from);
            p.host(hw::DUDE_OBJ);
            p.binary("eq");
        });
        p.place(&meant);
        self.set_global_with(p, g.doing, |_, p| p.fetch_local(to));
        p.place(&end);
        self.asm.add(roll);

        let mut hit = Proc::new(HIT);
        let p = &mut hit;
        self.scope.temps.clear();
        self.call_spare(p);
        let end = p.label();
        let from = Self::argument(p, 1);
        unless(p, &end, |p| p.fetch_local(from));
        let to = Self::argument(p, 0);
        unless(p, &end, |p| p.fetch_local(to));
        self.lend(p, g, from, to, &end);
        p.branch_false(&end, |p| {
            self.get_global(p, g.acting);
            p.fetch_local(from);
            p.binary("eq");
            // A burst that has hit a comrade too.
            self.get_global(p, g.lent);
            p.fetch_local(from);
            p.binary("ne");
            p.binary("band");
        });
        unless_side(p, to, false, &end);
        put_on(p, |p| p.fetch_local(from), |p| p.push_i(TEAM));
        p.place(&end);
        self.asm.add(hit);

        let mut turn = Proc::new(TURN);
        let p = &mut turn;
        self.scope.temps.clear();
        self.call_down(p);
        let end = p.label();
        let event = Self::argument(p, 0);
        let who = Self::argument(p, 1);
        self.others_start(p, event, who);
        p.branch_false(&end, |p| {
            p.fetch_local(event);
            p.push_i(1);
            p.binary("ne");
        });
        self.others_turn(p, event, who);
        self.lend_back(p, g);
        let acting = self.global_temp(p, g.acting);
        let nobody = p.label();
        unless(p, &nobody, |p| p.fetch_local(acting));
        put_on(p, |p| p.fetch_local(acting), |p| p.push_i(0));
        self.set_global(p, g.acting, 0);
        p.place(&nobody);
        p.branch_false(&end, |p| {
            p.fetch_local(event);
            p.push_i(0);
            p.binary("lt");
        });
        self.set_global(p, g.striker, 0);
        self.set_global(p, g.doing, 0);
        self.others_end(p);
        p.place(&end);
        self.asm.add(turn);

        let mut enter = Proc::new("map_enter_p_proc");
        for global in [g.striker, g.doing, g.acting, g.aimed] {
            self.set_global(&mut enter, global, 0);
        }
        // Saved between his stray shot and his next one, the player still
        // stands on another's team, and no team changes while a game is
        // loaded: the first roll or turn puts him back.
        let his = enter.label();
        enter.branch_false(&his, |p| {
            self.get_global(p, g.lent);
            p.host(hw::DUDE_OBJ);
            p.binary("ne");
        });
        self.set_global(&mut enter, g.lent, 0);
        enter.place(&his);
        self.others_enter(&mut enter);
        self.clear_seats(&mut enter);
        self.asm.add(enter);
        self.companion_procs();
        self.count(Outcome::Compiled, "");
    }

    /// At a hit: a stray shot starts no quarrel among those who fight the
    /// striker. A helper is on the player's team and its comrades are not, so
    /// the engine would take the one's stray shot for an attack on the other;
    /// on the victim's own team it does not. The shooter has his own back at
    /// the next roll, or when his turn is over.
    fn lend(&mut self, p: &mut Proc, g: Fight, from: u32, to: u32, end: &str) {
        let meant = p.label();
        let striker = self.global_temp(p, g.striker);
        unless(p, &meant, |p| p.fetch_local(striker));
        p.branch_false(&meant, |p| {
            p.fetch_local(to);
            self.get_global(p, g.aimed);
            p.binary("ne");
            team_of(p, from);
            team_of(p, to);
            p.binary("ne");
            p.binary("band");
        });
        for who in [from, to] {
            let other = p.label();
            unless_akin(p, who, striker, &other);
            p.jump(&meant);
            p.place(&other);
        }
        let lent = p.label();
        p.branch_false(&lent, |p| {
            self.get_global(p, g.lent);
            p.unary("not");
        });
        self.set_global_with(p, g.lent, |_, p| p.fetch_local(from));
        self.set_global_with(p, g.lent_team, |_, p| team_of(p, from));
        p.place(&lent);
        put_on(p, |p| p.fetch_local(from), |p| team_of(p, to));
        p.jump(end);
        p.place(&meant);
    }

    /// Whoever stood on another's team for a stray shot has his own back.
    fn lend_back(&mut self, p: &mut Proc, g: Fight) {
        let nobody = p.label();
        let lent = self.global_temp(p, g.lent);
        unless(p, &nobody, |p| p.fetch_local(lent));
        put_on(
            p,
            |p| p.fetch_local(lent),
            |p| self.get_global(p, g.lent_team),
        );
        self.set_global(p, g.lent, 0);
        p.place(&nobody);
    }

    /// The critter in `who`, outside a fight, attacks the player: it struck
    /// first, whatever is hit before its own first blow.
    pub(crate) fn began_it(&mut self, p: &mut Proc, who: u32) {
        if let Some(g) = self.fight() {
            self.set_global_with(p, g.striker, |_, p| p.fetch_local(who));
        }
    }

    /// A script lets the critter in `who` attack the object in `whom`,
    /// perhaps within a fight: when that is the player and nobody alive is
    /// noted, that one struck first.
    pub(crate) fn began_it_by_script(&mut self, p: &mut Proc, who: u32, whom: u32) {
        let Some(g) = self.fight() else { return };
        let skip = p.label();
        p.branch_false(&skip, |p| {
            p.fetch_local(whom);
            p.host(hw::DUDE_OBJ);
            p.binary("eq");
        });
        unless_side(p, who, false, &skip);
        let striker = self.global_temp(p, g.striker);
        let free = p.label();
        unless(p, &free, |p| p.fetch_local(striker));
        p.branch_false(&skip, |p| {
            alive(p, striker);
            p.unary("not");
        });
        p.place(&free);
        self.began_it(p, who);
        p.place(&skip);
    }

    /// Whether the running actor may help: it then has the helper's local.
    pub(crate) fn declare_help_local(&mut self) {
        self.help_local = None;
        if let Some(base) = &self.actor
            && self.ctx.module.helpers.contains_key(base)
        {
            self.help_local = Some(self.local_count);
            self.local_count += 1;
        }
    }

    /// Whether the running actor may be hostile where somebody may help.
    pub(crate) fn takes_back_doing(&self) -> bool {
        self.fight().is_some() && (self.hostile() || self.faction_hostility_live())
    }

    /// In `combat_p_proc` of somebody hostile: at its own turn a blow at it
    /// or its own was no attack on somebody at peace.
    pub(crate) fn take_back_doing(&mut self, p: &mut Proc) {
        let Some(g) = self.fight().filter(|_| self.takes_back_doing()) else {
            return;
        };
        let skip = p.label();
        p.branch_false(&skip, |p| {
            p.host(hw::FIXED_PARAM);
            p.push_i(4);
            p.binary("eq");
        });
        let doing = self.global_temp(p, g.doing);
        unless(p, &skip, |p| p.fetch_local(doing));
        self.unless_hostile(p, &skip);
        let me = p.temp();
        p.host(hw::SELF_OBJ);
        p.store_local(me);
        unless_akin(p, me, doing, &skip);
        self.set_global(p, g.doing, 0);
        p.place(&skip);
    }

    /// Gives `raise` the tie of two factions now: the records' (`tie`), or
    /// what scripts made of it, kept in the global `set`.
    fn tie_now(
        &mut self,
        p: &mut Proc,
        set: Option<u32>,
        tie: Tie,
        raise: &impl Fn(&mut Proc, Tie),
    ) {
        let Some(set) = set else {
            raise(p, tie);
            return;
        };
        let now = self.global_temp(p, set);
        for (value, tie) in [
            (hostility::SOURCE, tie),
            (hostility::ENEMY, Tie::Enemy),
            (hostility::ALLY, Tie::Ally),
            (hostility::FRIEND, Tie::Friend),
        ] {
            if tie == Tie::Neutral {
                continue;
            }
            let other = p.label();
            p.branch_false(&other, |p| {
                p.fetch_local(now);
                p.push_i(value);
                p.binary("eq");
            });
            raise(p, tie);
            p.place(&other);
        }
    }

    /// Gives `raise` the tie to the player now of each of the actor's factions
    /// in `bonds`: his own faction's, and that of each he has joined.
    fn each_tie(
        &mut self,
        p: &mut Proc,
        base: &FormKey,
        bonds: &[Bond],
        raise: &impl Fn(&mut Proc, Tie),
    ) {
        for bond in bonds {
            let next = p.label();
            let member = self
                .ctx
                .module
                .runtime
                .ordinal(&bond.faction)
                .and_then(|o| self.ctx.numbers.global(&rt::actor_member_global(base, o)));
            match member {
                Some(m) => p.branch_false(&next, |p| self.get_global(p, m)),
                None if !bond.member => continue,
                None => {}
            }
            let own = self
                .ctx
                .numbers
                .global(&rt::hostility_global(&bond.faction));
            self.tie_now(p, own, bond.tie, raise);
            for (his, tie) in &bond.through {
                let Some(m) = self.ctx.numbers.global(&rt::player_member_global(his)) else {
                    continue;
                };
                let set = self
                    .ctx
                    .module
                    .enemies
                    .pair_of(&bond.faction, his)
                    .and_then(|n| self.ctx.numbers.global(&crate::enemies::pair_global(n)));
                let not_in = p.label();
                p.branch_false(&not_in, |p| self.get_global(p, m));
                self.tie_now(p, set, *tie, raise);
                p.place(&not_in);
            }
            p.place(&next);
        }
    }

    /// Jumps to `label` when the running actor, who guards the player, is his
    /// enemy now (contracts 14.173).
    pub(super) fn if_enemy(&mut self, p: &mut Proc, label: &str) {
        let Some(base) = self.actor.clone() else {
            return;
        };
        let Some(bonds) = self.ctx.module.guards.get(&base).cloned() else {
            return;
        };
        self.each_tie(p, &base, &bonds, &|p, tie| {
            if tie == Tie::Enemy {
                p.jump(label);
            }
        });
    }

    /// Jumps to `label` when the running actor is "very aggressive" by a
    /// script (`aggression` 2) and the player's friend or ally, and no enemy
    /// of his: such a one attacks strangers, not friends (contracts 14.190).
    pub(super) fn if_spares_a_friend(&mut self, p: &mut Proc, aggression: u32, label: &str) {
        let Some(base) = self.actor.clone() else {
            return;
        };
        let Some(bonds) = self.ctx.module.tempers.get(&base).cloned() else {
            return;
        };
        let end = p.label();
        p.branch_false(&end, |p| {
            self.get_global(p, aggression);
            p.push_i(2);
            p.binary("eq");
        });
        let friend = p.temp();
        p.push_i(0);
        p.store_local(friend);
        self.each_tie(p, &base, &bonds, &|p, tie| match tie {
            Tie::Enemy => p.jump(&end),
            Tie::Friend | Tie::Ally => {
                p.push_i(1);
                p.store_local(friend);
            }
            Tie::Neutral => {}
        });
        p.branch_false(&end, |p| p.fetch_local(friend));
        p.jump(label);
        p.place(&end);
    }

    /// Jumps to `label` unless the running actor's assistance and ties to
    /// the player make it help now.
    fn unless_tied(&mut self, p: &mut Proc, label: &str) {
        let Some(base) = self.actor.clone() else {
            return;
        };
        let Some(helper) = self.ctx.module.helpers.get(&base).cloned() else {
            return;
        };
        let best = p.temp();
        p.push_i(0);
        p.store_local(best);
        let raise = |p: &mut Proc, tie: Tie| match tie {
            Tie::Enemy => p.jump(label),
            Tie::Neutral => {}
            Tie::Ally => {
                p.push_i(2);
                p.store_local(best);
            }
            Tie::Friend => {
                let more = p.label();
                p.branch_false(&more, |p| {
                    p.fetch_local(best);
                    p.unary("not");
                });
                p.push_i(1);
                p.store_local(best);
                p.place(&more);
            }
        };
        self.each_tie(p, &base, &helper.bonds, &raise);
        unless(p, label, |p| p.fetch_local(best));
        let assistance = p.temp();
        match self.ctx.numbers.global(&rt::assistance_global(&base)) {
            Some(a) => self.get_global(p, a),
            None => p.push_i(i32::from(helper.assistance)),
        }
        p.store_local(assistance);
        p.branch_false(label, |p| {
            p.fetch_local(assistance);
            p.push_i(0);
            p.binary("gt");
        });
        // An ally (2) is helped from 1 on, a friend (1) from 2 on.
        p.branch_false(label, |p| {
            p.fetch_local(assistance);
            p.fetch_local(best);
            p.binary("add");
            p.push_i(3);
            p.binary("ge");
        });
    }

    /// In `combat_p_proc` of a helper: asked whether to join (5), or at its
    /// own turn (4).
    pub(crate) fn help_fight(&mut self, p: &mut Proc) {
        let (Some(local), Some(g)) = (self.help_local, self.fight()) else {
            return;
        };
        let end = p.label();
        let turn = p.temp();
        p.host(hw::FIXED_PARAM);
        p.push_i(4);
        p.binary("eq");
        p.store_local(turn);
        let asked = p.label();
        let skip = p.label();
        unless(p, &asked, |p| p.fetch_local(turn));
        p.jump(&skip);
        p.place(&asked);
        p.branch_false(&end, |p| {
            p.host(hw::FIXED_PARAM);
            p.push_i(5);
            p.binary("eq");
        });
        p.place(&skip);

        let striker = self.global_temp(p, g.striker);
        let doing = self.global_temp(p, g.doing);
        let helping = p.label();
        p.branch_false(&helping, |p| {
            self.get_local(p, local);
            p.unary("not");
        });
        // Not helping yet.
        unless(p, &end, |p| p.fetch_local(striker));
        p.branch_false(&end, |p| {
            p.fetch_local(doing);
            p.unary("not");
        });
        let me = p.temp();
        p.host(hw::SELF_OBJ);
        p.store_local(me);
        // Those of the player's team are in it already.
        unless_side(p, me, false, &end);
        p.branch_false(&end, |p| {
            p.fetch_local(me);
            p.fetch_local(striker);
            p.binary("ne");
        });
        unless(p, &end, |p| alive(p, striker));
        self.unless_tied(p, &end);
        // One's own do not count as somebody to fight.
        let own = p.label();
        unless_akin(p, me, striker, &own);
        p.jump(&end);
        p.place(&own);
        let dude = p.temp();
        p.host(hw::DUDE_OBJ);
        p.store_local(dude);
        // Near him, or near the striker.
        p.branch_false(&end, |p| {
            near(p, me, dude);
            near(p, me, striker);
            p.binary("bor");
        });
        // It looks at him, then at the striker, and sees either: ahead the
        // engine lets a critter perceive much farther than behind.
        let seen = p.temp();
        turn_to(p, me, dude);
        sees(p, me, dude);
        p.store_local(seen);
        turn_to(p, me, striker);
        p.branch_false(&end, |p| {
            p.fetch_local(seen);
            sees(p, me, striker);
            p.binary("bor");
        });
        self.set_local_with(p, local, |_, p| {
            team_of(p, me);
            p.push_i(1);
            p.binary("add");
        });
        put_on(p, |p| p.fetch_local(me), |p| p.push_i(0));
        p.fetch_local(me);
        p.fetch_local(striker);
        p.host_stmt(hw::ATTACK_SETUP);
        unless(p, &end, |p| p.fetch_local(turn));
        self.set_global_with(p, g.acting, |_, p| p.host(hw::SELF_OBJ));
        p.jump(&end);

        p.place(&helping);
        unless(p, &end, |p| p.fetch_local(turn));
        // He turned on it himself: it is its own again, and defends itself.
        let friend = p.label();
        p.branch_false(&friend, |p| {
            p.fetch_local(doing);
            p.host(hw::SELF_OBJ);
            p.binary("eq");
        });
        self.stop_helping(p, local);
        p.jump(&end);
        p.place(&friend);
        let idle = p.label();
        p.branch_false(&idle, |p| {
            self.get_local(p, local);
            p.push_i(0);
            p.binary("gt");
        });
        p.branch_false(&idle, |p| {
            p.fetch_local(doing);
            p.unary("not");
        });
        unless(p, &idle, |p| p.fetch_local(striker));
        unless(p, &idle, |p| alive(p, striker));
        let me = p.temp();
        p.host(hw::SELF_OBJ);
        p.store_local(me);
        turn_to(p, me, striker);
        self.set_global_with(p, g.acting, |_, p| p.fetch_local(me));
        p.jump(&end);
        p.place(&idle);
        p.host_stmt(hw::SCRIPT_OVERRIDES);
        p.place(&end);
        self.count_in(Section::Packages, Outcome::Compiled, "");
    }

    /// The helper has its own team again.
    fn stop_helping(&mut self, p: &mut Proc, local: u32) {
        let minus = p.label();
        p.branch_false(&minus, |p| {
            self.get_local(p, local);
            p.push_i(0);
            p.binary("lt");
        });
        self.negate(p, local);
        p.place(&minus);
        put_on(
            p,
            |p| p.host(hw::SELF_OBJ),
            |p| {
                self.get_local(p, local);
                p.push_i(1);
                p.binary("sub");
            },
        );
        self.set_local(p, local, 0);
    }

    fn negate(&mut self, p: &mut Proc, local: u32) {
        self.set_local_with(p, local, |g, p| {
            p.push_i(0);
            g.get_local(p, local);
            p.binary("sub");
        });
    }

    /// At a helper's tick, which the engine runs outside fights only.
    pub(crate) fn help_over(&mut self, p: &mut Proc) {
        let Some(local) = self.help_local else {
            return;
        };
        let skip = p.label();
        p.branch_false(&skip, |p| self.get_local(p, local));
        self.stop_helping(p, local);
        p.place(&skip);
    }

    /// In `damage_p_proc` of a helper: a stray shot of the player's side
    /// ends its help, an outsider's blow wakes it again.
    pub(crate) fn help_hit(&mut self, p: &mut Proc) {
        let (Some(local), Some(g)) = (self.help_local, self.fight()) else {
            return;
        };
        let end = p.label();
        p.branch_false(&end, |p| self.get_local(p, local));
        let from = p.temp();
        p.host(hw::SOURCE_OBJ);
        p.store_local(from);
        unless(p, &end, |p| p.fetch_local(from));
        // A comrade's stray shot.
        p.branch_false(&end, |p| {
            self.get_global(p, g.lent);
            p.fetch_local(from);
            p.binary("ne");
        });
        let outsider = p.label();
        unless_side(p, from, true, &outsider);
        p.branch_false(&end, |p| {
            self.get_global(p, g.doing);
            p.host(hw::SELF_OBJ);
            p.binary("ne");
        });
        p.branch_false(&end, |p| {
            self.get_local(p, local);
            p.push_i(0);
            p.binary("gt");
        });
        self.negate(p, local);
        p.jump(&end);
        p.place(&outsider);
        p.branch_false(&end, |p| {
            self.get_local(p, local);
            p.push_i(0);
            p.binary("lt");
        });
        self.negate(p, local);
        p.place(&end);
    }
}
