//! The program of the mines the world laid (contracts 14.112,
//! [`crate::mines`]).
//!
//! - `spatial_p_proc`: somebody steps within the mine's reach. Every mine
//!   of this kind he is near gets a timed event, after the ticks his skill
//!   gives him.
//! - `timed_event_p_proc`, on the item: it goes off and is gone.
//! - `pickup_p_proc`, on the item: somebody takes it up and has a plain one,
//!   a thing like any other.

use super::asm::Proc;
use super::generator::{Gen, Section};
use super::runtime::words;
use super::words::{self as hw};
use crate::lowered::Outcome;
use crate::mines::{self, MineKind};

/// The timed event of a mine that goes off.
const GOES_OFF: i32 = 1;
/// The skill the source's explosives became.
const TRAPS: i32 = 11;
/// The procedure that looks at one hex.
const LOOK: &str = "m_look";
/// The most people one explosion hurts.
const VICTIMS: u32 = 16;
/// `metarule3`'s "the next critter on a hex".
const NEXT_CRITTER: i32 = 106;
/// `critter_state`'s bit of the dead.
const DEAD: i32 = 1;
/// The largest reach and blast looked through, in hexes.
const FARTHEST: u32 = 6;

/// The hexes `far` steps from one, each as two straight legs: direction and
/// steps, twice.
fn ring(far: u32) -> Vec<[(i32, i32); 2]> {
    if far == 0 {
        return vec![[(0, 0), (0, 0)]];
    }
    (0..6)
        .flat_map(|side| {
            (0..far as i32).map(move |k| [(side, far as i32 - k), ((side + 1) % 6, k)])
        })
        .collect()
}

/// Stores in `to` the hex two legs from the one in `from`.
fn leg(p: &mut Proc, from: u32, legs: [(i32, i32); 2], to: u32) {
    p.fetch_local(from);
    for (side, steps) in legs {
        if steps > 0 {
            p.push_i(side);
            p.push_i(steps);
            p.host(hw::TILE_NUM_IN_DIRECTION);
        }
    }
    p.store_local(to);
}

impl Gen<'_, '_> {
    /// The program's procedures.
    pub fn mine_program(&mut self, kind: &MineKind) {
        self.scope.has_self = true;
        self.scope.owner = "mines".to_owned();
        self.scope.section = Some(Section::Scripts);
        self.local_count = 0;
        self.asm.add(Proc::new("start"));
        self.mine_steps(kind);
        self.mine_blast(kind);

        // A plain one is handed over, which lies with others of its kind and
        // goes off no more, and this one is gone.
        let mut p = Proc::new("pickup_p_proc");
        self.scope.temps.clear();
        let (who, plain) = (p.temp(), p.temp());
        p.host(hw::SOURCE_OBJ);
        p.store_local(who);
        let end = p.label();
        p.branch_false(&end, |p| p.fetch_local(who));
        p.host(hw::SCRIPT_OVERRIDES);
        for word in [kind.pid as i32, 0, 0, -1] {
            p.push_i(word);
        }
        p.host(hw::CREATE_OBJECT_SID);
        p.store_local(plain);
        p.fetch_local(who);
        p.fetch_local(plain);
        p.push_i(1);
        p.host(hw::ADD_MULT_OBJS_TO_INVEN);
        if kind.mine.experience > 0 {
            let other = p.label();
            p.branch_false(&other, |p| {
                p.fetch_local(who);
                p.host(hw::DUDE_OBJ);
                p.binary("eq");
            });
            p.push_i(kind.mine.experience);
            p.host(hw::GIVE_EXP_POINTS);
            p.place(&other);
        }
        self.self_obj(&mut p);
        p.host(hw::DESTROY_OBJECT);
        p.place(&end);
        self.asm.add(p);
        self.count(Outcome::Compiled, "");
    }

    /// `spatial_p_proc`: who came, and the time he has.
    fn mine_steps(&mut self, kind: &MineKind) {
        let mine = &kind.mine;
        let mut proc = Proc::new("spatial_p_proc");
        self.scope.temps.clear();
        let p = &mut proc;
        let end = p.label();
        let (who, pid) = (p.temp(), p.temp());
        p.host(hw::SOURCE_OBJ);
        p.store_local(who);
        p.branch_false(&end, |p| p.fetch_local(who));
        let goes = p.label();
        // The player always; anybody else only in a fight: people who walk
        // their daily ways stand here by the world's will and know the
        // place. Nobody of the party, who comes where the player went, and
        // nobody of the owner's side.
        p.branch_false(&goes, |p| {
            p.fetch_local(who);
            p.host(hw::DUDE_OBJ);
            p.binary("ne");
        });
        p.branch_false(&end, |p| p.host(hw::COMBAT_IS_INITIALIZED));
        p.fetch_local(who);
        p.host(hw::OBJ_PID);
        p.store_local(pid);
        p.branch_false(&end, |p| {
            p.fetch_local(pid);
            p.push_i(1 << 24);
            p.binary("div");
            p.push_i(1);
            p.binary("eq");
        });
        p.branch_false(&end, |p| {
            p.fetch_local(pid);
            p.host(words::PARTY_MEMBER_OBJ);
            p.unary("not");
        });
        let side = mines::owner_side(self.ctx.module, &self.ctx.facts.placement.objects, mine);
        if !side.is_empty() {
            let other = p.label();
            Self::unless_one_of(p, &side, pid, &other);
            p.jump(&end);
            p.place(&other);
        }
        p.place(&goes);
        // The setting's shortest time at skill 0, the record's at 100.
        let [least, most] = mine.delay.map(|d| d as i32);
        let (skill, delay) = (p.temp(), p.temp());
        p.fetch_local(who);
        p.push_i(TRAPS);
        p.host(hw::HAS_SKILL);
        p.store_local(skill);
        let below = p.label();
        p.branch_false(&below, |p| {
            p.fetch_local(skill);
            p.push_i(100);
            p.binary("gt");
        });
        p.push_i(100);
        p.store_local(skill);
        p.place(&below);
        let above = p.label();
        p.branch_false(&above, |p| {
            p.fetch_local(skill);
            p.push_i(0);
            p.binary("lt");
        });
        p.push_i(0);
        p.store_local(skill);
        p.place(&above);
        p.push_i(least);
        p.push_i(most - least);
        p.fetch_local(skill);
        p.binary("mul");
        p.push_i(100);
        p.binary("div");
        p.binary("add");
        p.store_local(delay);
        let (at, elevation, hex, found) = (p.temp(), p.temp(), p.temp(), p.temp());
        p.fetch_local(who);
        p.host(hw::TILE_NUM);
        p.store_local(at);
        p.fetch_local(who);
        p.host(hw::ELEVATION);
        p.store_local(elevation);
        for legs in (0..=mine.reach.min(FARTHEST)).flat_map(ring) {
            leg(p, at, legs, hex);
            p.fetch_local(hex);
            p.fetch_local(elevation);
            p.push_i(kind.pid as i32);
            p.host(hw::TILE_CONTAINS_PID_OBJ);
            p.store_local(found);
            let next = p.label();
            p.branch_false(&next, |p| p.fetch_local(found));
            // One a script or its parent has not switched on lies there
            // hidden.
            p.branch_false(&next, |p| {
                p.push_i(hw::OBJECT_TRAIT);
                p.fetch_local(found);
                p.push_i(hw::VISIBLE);
                p.host(hw::HAS_TRAIT);
            });
            p.fetch_local(found);
            p.fetch_local(delay);
            p.push_i(GOES_OFF);
            p.host(hw::ADD_TIMER_EVENT);
            p.place(&next);
        }
        p.place(&end);
        self.asm.add(proc);
    }

    /// `timed_event_p_proc`: the explosion. In a fight the engine shows none
    /// a script asks for; the damage is done all the same.
    fn mine_blast(&mut self, kind: &MineKind) {
        let mine = &kind.mine;
        let mut proc = Proc::new("timed_event_p_proc");
        self.scope.temps.clear();
        let p = &mut proc;
        let end = p.label();
        p.branch_false(&end, |p| {
            p.host(hw::FIXED_PARAM);
            p.push_i(GOES_OFF);
            p.binary("eq");
        });
        let (at, elevation, step) = (p.temp(), p.temp(), p.temp());
        self.self_obj(p);
        p.host(hw::TILE_NUM);
        p.store_local(at);
        self.self_obj(p);
        p.host(hw::ELEVATION);
        p.store_local(elevation);
        p.branch_false(&end, |p| {
            p.fetch_local(at);
            p.push_i(0);
            p.binary("gt");
        });
        let fight = p.label();
        p.branch_false(&fight, |p| {
            p.host(hw::COMBAT_IS_INITIALIZED);
            p.unary("not");
        });
        p.fetch_local(at);
        p.fetch_local(elevation);
        p.push_i(0);
        p.host(hw::EXPLOSION);
        p.place(&fight);
        // Who is hurt is thrown to another hex at once, so everybody near is
        // noted before anybody is hurt.
        let blast = mine.blast.min(FARTHEST);
        let near: Vec<[u32; 2]> = (1..=VICTIMS)
            .map(|n| {
                let who = self.asm.pvar(&format!("m_who{n}"), 0);
                [who, self.asm.pvar(&format!("m_far{n}"), 0)]
            })
            .collect();
        let (hex, storey) = (self.asm.pvar("m_hex", 0), self.asm.pvar("m_storey", 0));
        let far_off = self.asm.pvar("m_far", 0);
        for [who, _] in &near {
            p.push_i(0);
            p.store_global(*who);
        }
        p.fetch_local(elevation);
        p.store_global(storey);
        for far in 0..=blast {
            p.push_i(far as i32);
            p.store_global(far_off);
            for legs in ring(far) {
                leg(p, at, legs, step);
                p.fetch_local(step);
                p.store_global(hex);
                p.call_stmt(LOOK);
            }
        }
        let [least, most] = mine.damage;
        for [who, far] in &near {
            // The damage at the centre, less in equal steps to nothing just
            // beyond the edge.
            let nobody = p.label();
            p.branch_false(&nobody, |p| p.fetch_global(*who));
            p.fetch_global(*who);
            p.push_i(least);
            p.push_i(most);
            p.host(hw::RANDOM);
            p.push_i(blast as i32 + 1);
            p.fetch_global(*far);
            p.binary("sub");
            p.binary("mul");
            p.push_i(blast as i32 + 1);
            p.binary("div");
            p.push_i(mine.kind);
            self.hurt(p);
            p.place(&nobody);
        }
        self.self_obj(p);
        p.host(hw::DESTROY_OBJECT);
        p.place(&end);
        self.asm.add(proc);
        self.mine_look([hex, storey, far_off], &near);
    }

    /// [`LOOK`]: notes the living on a hex, with how far off it is.
    fn mine_look(&mut self, [hex, storey, far_off]: [u32; 3], near: &[[u32; 2]]) {
        let mut proc = Proc::new(LOOK);
        self.scope.temps.clear();
        let p = &mut proc;
        let who = p.temp();
        p.push_i(0);
        p.store_local(who);
        let (again, done) = (p.label(), p.label());
        p.place(&again);
        p.push_i(NEXT_CRITTER);
        p.fetch_global(hex);
        p.fetch_global(storey);
        p.fetch_local(who);
        p.host(hw::METARULE3);
        p.store_local(who);
        p.branch_false(&done, |p| p.fetch_local(who));
        let noted = p.label();
        p.branch_false(&noted, |p| {
            p.fetch_local(who);
            p.host(hw::CRITTER_STATE);
            p.push_i(DEAD);
            p.binary("band");
            p.unary("not");
        });
        p.branch_false(&noted, |p| {
            p.push_i(hw::OBJECT_TRAIT);
            p.fetch_local(who);
            p.push_i(hw::VISIBLE);
            p.host(hw::HAS_TRAIT);
        });
        for [slot, far] in near {
            let taken = p.label();
            p.branch_false(&taken, |p| {
                p.fetch_global(*slot);
                p.unary("not");
            });
            p.fetch_local(who);
            p.store_global(*slot);
            p.fetch_global(far_off);
            p.store_global(*far);
            p.jump(&noted);
            p.place(&taken);
        }
        p.place(&noted);
        p.jump(&again);
        p.place(&done);
        self.asm.add(proc);
    }
}
