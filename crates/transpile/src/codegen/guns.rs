//! `X.FireWeapon W`: a gun a script fires (contracts 14.184): the shotgun a
//! trip wire sets off, the flame out of a marker in a wall.
//!
//! The `sim` stage says which way each shot goes, hex by hex
//! ([`LowerFacts::gun_lines`]), and what the weapon does
//! ([`LowerFacts::shots`]). At run time the gun is told by its place, the
//! line is walked (`gun_line`), and the first who stands in it is hurt.
//!
//! The way is steps, not an end to go to: the engine's direction to a far hex
//! is one of six, so going by it bends, first along one side and then along
//! the other, and passes beside what the gun is aimed at (contracts 14.229).
//!
//! [`LowerFacts::gun_lines`]: crate::lowered::LowerFacts::gun_lines
//! [`LowerFacts::shots`]: crate::lowered::LowerFacts::shots

use super::asm::Proc;
use super::generator::Gen;
use super::words as hw;
use crate::ir::{Call, FormKey, RefExpr};
use crate::lowered::Outcome;

/// The procedure that walks a line, or a part of one; its result is who was
/// hit.
pub(super) const LINE: &str = "gun_line";
/// Where the shot is, hex times 4 and elevation: at first the gun, then where
/// it struck.
const AT: &str = "gun_at";
/// The steps still to go: [`steps`].
const WAY: &str = "gun_way";
/// So many steps one number holds.
const STEPS: usize = 10;
/// `metarule3`'s "the next critter on a hex".
const NEXT_CRITTER: i32 = 106;
/// `critter_state`'s bit of the dead.
const DEAD: i32 = 1;
/// The damage type of explosions.
const EXPLODES: i32 = 6;

/// The way along `hexes` as numbers of up to [`STEPS`] steps: each step a
/// direction in base 8, the first one lowest, with a 1 above the last.
fn steps(hexes: &[u32]) -> Vec<i32> {
    use vault_formats::geometry::HexGrid;
    let side = |pair: &[u32]| {
        let [a, b] = [pair[0], pair[1]].map(|h| i32::try_from(h).unwrap_or(-1));
        (0..6u8).find(|side| HexGrid::neighbor(a, *side) == Ok(Some(b)))
    };
    // A gap, which no line has, ends the way.
    let sides: Vec<u8> = hexes.windows(2).map_while(side).collect();
    if sides.is_empty() {
        return vec![1];
    }
    let number = |part: &[u8]| part.iter().rfold(1, |n, side| n * 8 + i32::from(*side));
    sides.chunks(STEPS).map(number).collect()
}

/// One gun of a program: where it is, and where its shot goes.
struct Line {
    map: u32,
    /// The gun's own hex times 4 and elevation.
    gun: i32,
    /// The first hex of the shot, times 4 and elevation.
    first: i32,
    way: Vec<i32>,
}

impl Gen<'_, '_> {
    /// `X.FireWeapon W`.
    pub(super) fn fire_weapon(&mut self, p: &mut Proc, call: &Call) {
        let weapon = super::runtime::form_at(call, 0).cloned();
        let Some((weapon, shot)) = weapon.and_then(|w| {
            let shot = self.ctx.facts.shots.get(&w)?.clone();
            Some((w, shot))
        }) else {
            self.count(
                Outcome::Dropped,
                "FireWeapon of a weapon with no prototype in the layer",
            );
            return;
        };
        let lines = self.lines_of(&weapon, &call.on);
        if lines.is_empty() {
            self.count(
                Outcome::Dropped,
                "FireWeapon: the gun stands on no map of the program, or shoots into the sky",
            );
            return;
        }
        let end = p.label();
        let at = p.temp();
        let longest = lines.iter().map(|l| l.way.len()).max().unwrap_or(0);
        let way: Vec<u32> = (0..longest).map(|_| p.temp()).collect();
        // Where the gun is.
        if let Some((_, map, hex, elevation)) = call.on.as_ref().and_then(|on| self.fixed_place(on))
        {
            Self::unless_map(p, map, &end);
            p.push_i(hex as i32 * 4 + i32::from(elevation));
            p.store_local(at);
        } else if let Some(place) = self.place_procedure(&call.on) {
            p.call(&place);
            p.store_local(at);
        } else {
            p.push_i(-1);
            p.store_local(at);
            self.with_object(p, &call.on, |_, p, t| {
                p.fetch_local(t);
                p.host(hw::TILE_NUM);
                p.push_i(4);
                p.binary("mul");
                p.fetch_local(t);
                p.host(hw::ELEVATION);
                p.binary("add");
                p.store_local(at);
            });
        }
        // Which way its shot goes.
        for slot in &way {
            p.push_i(0);
            p.store_local(*slot);
        }
        let known = p.label();
        for line in &lines {
            let next = p.label();
            Self::unless_map(p, line.map, &next);
            p.branch_false(&next, |p| {
                p.fetch_local(at);
                p.push_i(line.gun);
                p.binary("eq");
            });
            for (slot, part) in way.iter().zip(&line.way) {
                p.push_i(*part);
                p.store_local(*slot);
            }
            p.push_i(line.first);
            p.store_local(at);
            p.jump(&known);
            p.place(&next);
        }
        p.jump(&end);
        p.place(&known);
        if let Some(letter) = shot.sound {
            let name = self
                .asm
                .literal(&format!("WA{}1XXX1", char::from(letter).to_uppercase()));
            p.push_s(&name);
            p.host_stmt(hw::PLAY_SFX);
        }
        let (gun_at, gun_way) = (self.asm.pvar(AT, 0), self.asm.pvar(WAY, 0));
        p.fetch_local(at);
        p.store_global(gun_at);
        self.pending_procs.insert(LINE.to_owned());
        let who = p.temp();
        let struck = p.label();
        for (i, slot) in way.iter().enumerate() {
            if i > 0 {
                // Nobody so far, and it goes on.
                p.branch_false(&struck, |p| {
                    p.fetch_local(who);
                    p.unary("not");
                });
                p.branch_false(&struck, |p| p.fetch_local(*slot));
            }
            p.fetch_local(*slot);
            p.store_global(gun_way);
            p.call(LINE);
            p.store_local(who);
        }
        p.place(&struck);
        if shot.kind == EXPLODES {
            // The picture; in a fight the engine shows none.
            let fight = p.label();
            p.branch_false(&fight, |p| {
                p.host(hw::COMBAT_IS_INITIALIZED);
                p.unary("not");
            });
            for part in ["div", "mod"] {
                p.fetch_global(gun_at);
                p.push_i(4);
                p.binary(part);
            }
            p.push_i(0);
            p.host(hw::EXPLOSION);
            p.place(&fight);
        }
        p.branch_false(&end, |p| p.fetch_local(who));
        p.fetch_local(who);
        p.push_i(shot.damage[0]);
        p.push_i(shot.damage[1]);
        p.host(hw::RANDOM);
        p.push_i(shot.kind);
        self.hurt(p);
        p.at_statement();
        p.place(&end);
        self.count(Outcome::Compiled, "FireWeapon: along its line");
    }

    /// The lines of the guns `on` can be, with `weapon`.
    fn lines_of(&self, weapon: &FormKey, on: &Option<RefExpr>) -> Vec<Line> {
        let named = match on {
            Some(RefExpr::Placed(form)) => Some(form.clone()),
            Some(RefExpr::Linked(inner)) => match &**inner {
                RefExpr::Placed(form) => self.linked_target(form),
                _ => None,
            },
            _ => None,
        };
        let maps = self.candidate_maps();
        let mut out = Vec::new();
        for ((with, gun), line) in &self.ctx.facts.gun_lines {
            if with != weapon || named.as_ref().is_some_and(|n| n != gun) {
                continue;
            }
            let Some(first) = line.hexes.first() else {
                continue;
            };
            let at = |hex: u32, elevation: u8| hex as i32 * 4 + i32::from(elevation);
            let stands = self.ctx.facts.placement.of_reference(gun);
            for o in stands.filter(|o| !o.presence && maps.contains(&o.map)) {
                out.push(Line {
                    map: o.map_number,
                    gun: at(o.hex, o.elevation),
                    first: at(*first, line.elevation),
                    way: steps(&line.hexes),
                });
            }
        }
        out.sort_by_key(|l| (l.map, l.gun));
        out.dedup_by_key(|l| (l.map, l.gun));
        out
    }

    /// The body of [`LINE`]: from [`AT`] along [`WAY`], the first living one
    /// who is to be seen. [`AT`] is then where the shot struck, or its end.
    pub(super) fn gun_line_body(&mut self, p: &mut Proc) {
        let result = p.result_slot().unwrap_or(0);
        let (gun_at, gun_way) = (self.asm.pvar(AT, 0), self.asm.pvar(WAY, 0));
        let (hex, storey, who) = (p.temp(), p.temp(), p.temp());
        for (part, slot) in [("div", hex), ("mod", storey)] {
            p.fetch_global(gun_at);
            p.push_i(4);
            p.binary(part);
            p.store_local(slot);
        }
        p.push_i(0);
        p.store_local(result);
        let (on, again, nobody, end) = (p.label(), p.label(), p.label(), p.label());
        p.place(&on);
        p.fetch_local(hex);
        p.push_i(4);
        p.binary("mul");
        p.fetch_local(storey);
        p.binary("add");
        p.store_global(gun_at);
        p.push_i(0);
        p.store_local(who);
        p.place(&again);
        p.push_i(NEXT_CRITTER);
        p.fetch_local(hex);
        p.fetch_local(storey);
        p.fetch_local(who);
        p.host(hw::METARULE3);
        p.store_local(who);
        p.branch_false(&nobody, |p| p.fetch_local(who));
        p.branch_false(&again, |p| {
            p.fetch_local(who);
            p.host(hw::CRITTER_STATE);
            p.push_i(DEAD);
            p.binary("band");
            p.unary("not");
        });
        p.branch_false(&again, |p| {
            p.push_i(hw::OBJECT_TRAIT);
            p.fetch_local(who);
            p.push_i(hw::VISIBLE);
            p.host(hw::HAS_TRAIT);
        });
        p.fetch_local(who);
        p.store_local(result);
        p.jump(&end);
        p.place(&nobody);
        p.branch_false(&end, |p| {
            p.fetch_global(gun_way);
            p.push_i(1);
            p.binary("gt");
        });
        p.fetch_local(hex);
        p.fetch_global(gun_way);
        p.push_i(8);
        p.binary("mod");
        p.push_i(1);
        p.host(hw::TILE_NUM_IN_DIRECTION);
        p.store_local(hex);
        p.fetch_global(gun_way);
        p.push_i(8);
        p.binary("div");
        p.store_global(gun_way);
        p.branch_false(&end, |p| {
            p.fetch_local(hex);
            p.push_i(0);
            p.binary("gt");
        });
        p.jump(&on);
        p.place(&end);
    }
}
