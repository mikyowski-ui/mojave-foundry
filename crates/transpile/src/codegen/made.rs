//! Things a script makes: `X.PlaceAtMe` and `X.PlaceLeveledActorAtMe`
//! (contracts 14.162).
//!
//! **Where.** X can be a marker or a trigger volume: a place, and no object.
//! The thing is made on the place's hex while the player is on its map. One
//! a variable or a link names is told by its number, in a procedure of its
//! own (`mp_<n>`), map by map.
//!
//! **Who.** The engine's reference of a made object is good only while its
//! map is loaded, so a `ref` variable keeps a number, of the same row as the
//! placed references' slots and after them, and the exported variable
//! `r<number>` the object, as a slot's does. The number belongs to the
//! variable the thing was made for: another one's is another thing. Where
//! other variables can take a copy, the variable has a number more for each,
//! and a new thing gets one that none of them holds.
//!
//! **After a load.** A made person's own program keeps the number
//! (`locals::SLOT`), told by a timer event with a negative parameter
//! ([`tell`]), and stores its object again whenever its map loads. A thing
//! without a program is nobody then.

use std::collections::{BTreeMap, BTreeSet};

use super::asm::Proc;
use super::generator::{Ctx, Gen, locals};
use super::runtime::MAX_SPAWN;
use super::runtime::words::WIELD_OBJ_CRITTER;
use super::words as hw;
use crate::ir::{Call, Expr, FormKey, Func, Module, PlacedObject, RefExpr, SimId, VarRef, VarTy};
use crate::lowered::Outcome;
use crate::numbering::{Numbering, ProgramKey};
use crate::package_bus::at;

/// How many steps from its place a made person may be put.
const FARTHEST: i32 = 8;

/// A thing a made person has: item PID, count, held or worn.
pub(super) type Good = (u32, i32, bool);
/// A made person's goods.
pub(super) type Kit = Vec<Good>;

/// One prototype a call makes.
pub(super) struct Unit {
    pub pid: u32,
    /// The program's number for `create_object_sid`, which counts from 1;
    /// -1: none.
    pub sid: i32,
    /// How many, where the count is a literal.
    pub n: i32,
    /// How many for each one asked for.
    pub times: i32,
    /// A person's goods.
    pub kit: Kit,
}

/// The program variable that tells `mk_<n>` where: hex times 4 and elevation.
const MADE_AT: &str = "made_at";

/// What a `ref` variable holds of the things made for it.
#[derive(Debug, Clone, Default)]
pub(crate) struct Made {
    /// The numbers, one more than there are `holders`.
    pub numbers: Vec<u32>,
    /// The other variables that can hold one of them.
    pub holders: Vec<VarRef>,
    /// The maps where one can be made.
    pub maps: BTreeSet<u32>,
    /// What can be made.
    pub bases: BTreeSet<FormKey>,
}

/// The exported variable of a made thing's number.
fn export_name(number: u32) -> String {
    format!("r{number}")
}

/// The timer parameter that tells a made person its number; 0: another one
/// has it now.
fn tell(number: u32) -> i32 {
    -(number as i32) - 1
}

/// Whether a call makes a thing at a place.
pub(crate) fn makes(call: &Call) -> bool {
    matches!(&call.func, Func::Known(id) if matches!(id.name(), "PlaceAtMe" | "PlaceLeveledActorAtMe"))
}

/// The bases and counts a spawned form stands for.
pub(crate) fn bases_of(module: &Module, form: &FormKey) -> Vec<(FormKey, i32)> {
    let list = module.runtime.spawns.get(form);
    match list.or_else(|| module.leveled.get(form)) {
        Some(list) => list.clone(),
        None => vec![(form.clone(), 1)],
    }
}

/// A script held back: it makes nobody at the places its variables hold.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct HeldBack {
    /// The script.
    pub script: SimId,
    /// Its calls there.
    pub calls: Vec<Call>,
    /// How many kinds of people they make, and which have no prototype.
    pub kinds: usize,
    pub missing: BTreeSet<FormKey>,
}

/// The scripts some of whose people have no prototype, with their calls at a
/// place in a variable. Half a scene, the animals without who fights them, is
/// worse than none (contracts 14.163).
pub(crate) fn held_back(module: &Module, numbers: &Numbering) -> Vec<HeldBack> {
    let mut by_script: BTreeMap<&SimId, Vec<Call>> = BTreeMap::new();
    for (script, body) in crate::ir::visit::module_bodies(module) {
        for call in crate::actor_state::calls_in(body) {
            if makes(&call) && matches!(call.on, Some(RefExpr::Var(_))) {
                by_script.entry(script).or_default().push(call);
            }
        }
    }
    let mut out = Vec::new();
    for (script, calls) in by_script {
        let forms = calls.iter().filter_map(form_of);
        let bases = forms.flat_map(|form| bases_of(module, form));
        let people: BTreeSet<FormKey> = bases
            .map(|(base, _)| base)
            .filter(|base| module.runtime.people.contains(base))
            .collect();
        let kinds = people.len();
        let mut missing = people;
        missing.retain(|base| !numbers.pids.contains_key(base));
        if !missing.is_empty() {
            out.push(HeldBack {
                script: script.clone(),
                calls,
                kinds,
                missing,
            });
        }
    }
    out
}

fn form_of(call: &Call) -> Option<&FormKey> {
    match call.args.first() {
        Some(Expr::Form(form)) => Some(form),
        _ => None,
    }
}

/// The things made for `ref` variables, numbered after the slots. `at` gives
/// the maps a subject can stand on in a script's code, `copies` the pairs
/// (taker, giver) of `ref` variables.
pub(crate) fn made_things(
    module: &Module,
    numbers: &Numbering,
    copies: &[(VarRef, VarRef)],
    held: &[HeldBack],
    at: &dyn Fn(&SimId, &Option<RefExpr>) -> BTreeSet<u32>,
) -> BTreeMap<VarRef, Made> {
    let mut out: BTreeMap<VarRef, Made> = BTreeMap::new();
    for (script, body) in crate::ir::visit::module_bodies(module) {
        crate::ref_flow::sets_in(body, &mut |var, value| {
            let Expr::Call(call) = value else { return };
            if !makes(call) || super::generator::var_ty(var) != Some(VarTy::Ref) {
                return;
            }
            if held.iter().any(|h| h.calls.contains(call)) {
                return;
            }
            let Some(form) = form_of(call) else { return };
            let maps = at(script, &call.on);
            if maps.is_empty() {
                return;
            }
            let made = out.entry(var.clone()).or_default();
            made.maps.extend(maps);
            let bases = bases_of(module, form).into_iter();
            made.bases.extend(bases.map(|(base, _)| base));
        });
    }
    let mut next = numbers.slots.values().map(|s| s.k).max().unwrap_or(0);
    for (var, made) in &mut out {
        let mut holders = BTreeSet::from([var.clone()]);
        loop {
            let before = holders.len();
            for (to, from) in copies {
                if holders.contains(from) {
                    holders.insert(to.clone());
                }
            }
            if holders.len() == before {
                break;
            }
        }
        holders.remove(var);
        made.holders = holders.into_iter().collect();
        for _ in 0..=made.holders.len() {
            next += 1;
            made.numbers.push(next);
        }
    }
    out
}

impl Ctx<'_> {
    /// The made things a number names.
    fn made_by_number(&self, number: i32) -> Option<&Made> {
        self.made
            .values()
            .find(|m| m.numbers.iter().any(|n| *n as i32 == number))
    }
}

/// A place that is no object: the number that names it, its map, hex and
/// elevation.
type Place = (Option<u32>, u32, u32, u8);

impl Gen<'_, '_> {
    /// The places without an object `on` can be.
    fn places_of(&self, on: &Option<RefExpr>) -> Vec<Place> {
        let slot = |r: &FormKey| self.ctx.numbers.slots.get(r).map(|s| s.k);
        let named: Vec<(Option<u32>, FormKey)> = match on {
            Some(RefExpr::Placed(form)) => vec![(None, form.clone())],
            None | Some(RefExpr::SelfRef) => {
                if !matches!(self.key, ProgramKey::Trigger(_)) {
                    return Vec::new();
                }
                match self.own_references().as_slice() {
                    [only] => vec![(None, only.clone())],
                    _ => return Vec::new(),
                }
            }
            Some(RefExpr::Var(var)) if self.temp_key(var).is_some() => return Vec::new(),
            Some(RefExpr::Var(_) | RefExpr::Linked(_)) => {
                let (forms, _) = self.held_subjects(on).unwrap_or_default();
                forms.into_iter().map(|r| (slot(&r), r)).collect()
            }
            _ => return Vec::new(),
        };
        let mut out = Vec::new();
        for (number, form) in named {
            let mut objects = self.ctx.facts.placement.of_reference(&form);
            if let Some(o) = objects.find(|o: &&PlacedObject| !o.presence && o.marker) {
                out.push((number, o.map_number, o.hex, o.elevation));
            }
        }
        out.sort_by_key(|(number, map, ..)| (*map, *number));
        out
    }

    /// The procedure that says where `on` is, when it can be a place: the
    /// hex times 4 and the elevation, -1 for nowhere on this map.
    pub(super) fn place_procedure(&mut self, on: &Option<RefExpr>) -> Option<String> {
        if !self.made_at_a_place(on) {
            return None;
        }
        let subject = on.clone().unwrap_or(RefExpr::SelfRef);
        let index = self.place_subjects.iter().position(|s| *s == subject);
        let index = index.unwrap_or_else(|| {
            self.place_subjects.push(subject);
            self.place_subjects.len() - 1
        });
        let name = format!("mp_{index}");
        self.pending_procs.insert(name.clone());
        Some(name)
    }

    /// The body of `mp_<index>`.
    pub(super) fn place_body(&mut self, p: &mut Proc, index: usize) {
        let Some(subject) = self.place_subjects.get(index).cloned() else {
            return;
        };
        let result = p.result_slot().unwrap_or(0);
        p.push_i(-1);
        p.store_local(result);
        let places = self.places_of(&Some(subject.clone()));
        let number = p.temp();
        if places.iter().any(|(n, ..)| n.is_some()) {
            self.stored_ref(p, &subject);
            p.store_local(number);
        }
        let end = p.label();
        if let Some(g) = self.moved_place(&Some(subject)) {
            // Where a script moved it last, when one did.
            let own = p.label();
            self.get_global(p, g);
            p.store_local(number);
            p.branch_false(&own, |p| p.fetch_local(number));
            p.branch_false(&end, |p| {
                p.fetch_local(number);
                p.push_i(at::MAP_UNIT);
                p.binary("div");
                p.host(hw::CUR_MAP_INDEX);
                p.binary("eq");
            });
            p.fetch_local(number);
            p.push_i(at::MAP_UNIT);
            p.binary("mod");
            p.store_local(result);
            p.jump(&end);
            p.place(&own);
        }
        let maps: BTreeSet<u32> = places.iter().map(|(_, map, ..)| *map).collect();
        for map in maps {
            let other = p.label();
            Self::unless_map(p, map, &other);
            for (k, _, hex, elevation) in places.iter().filter(|(_, m, ..)| *m == map) {
                let next = p.label();
                if let Some(k) = k {
                    p.branch_false(&next, |p| {
                        p.fetch_local(number);
                        p.push_i(*k as i32);
                        p.binary("eq");
                    });
                }
                p.push_i(*hex as i32 * 4 + i32::from(*elevation));
                p.store_local(result);
                p.place(&next);
            }
            p.jump(&end);
            p.place(&other);
        }
        p.place(&end);
    }

    /// Where `on` is, when that is here: a place, or an object. Its hex times
    /// four and its storey, or below 0.
    pub(super) fn where_there(&mut self, p: &mut Proc, on: &Option<RefExpr>) -> u32 {
        let (at, t) = (p.temp(), p.temp());
        p.push_i(-1);
        p.store_local(at);
        if let Some(name) = self.place_procedure(on) {
            p.call(&name);
            p.store_local(at);
        }
        if !matches!(on, Some(RefExpr::Placed(form)) if self.is_place(form)) {
            // An object, when it is no place.
            let there = p.label();
            p.branch_false(&there, |p| {
                p.fetch_local(at);
                p.push_i(0);
                p.binary("lt");
            });
            self.subject(p, on);
            p.store_local(t);
            p.branch_false(&there, |p| p.fetch_local(t));
            p.fetch_local(t);
            p.host(hw::TILE_NUM);
            p.push_i(4);
            p.binary("mul");
            p.fetch_local(t);
            p.host(hw::ELEVATION);
            p.binary("add");
            p.store_local(at);
            p.place(&there);
        }
        at
    }

    /// Makes each of `units` (PID, program, count) at `on`: at its hex when
    /// it is a place or an object here; a person on the nearest free one.
    /// The last one made is left in `kept`.
    pub(super) fn make_there(
        &mut self,
        p: &mut Proc,
        on: &Option<RefExpr>,
        units: &[Unit],
        asked: Option<&Expr>,
        kept: u32,
    ) {
        let at = self.where_there(p, on);
        let skip = p.label();
        p.branch_false(&skip, |p| {
            p.fetch_local(at);
            p.push_i(0);
            p.binary("ge");
        });
        for unit in units {
            let &Unit {
                pid, sid, n, times, ..
            } = unit;
            let left = p.temp();
            match asked {
                Some(count) => {
                    self.objects(p, count, pid, times);
                    p.store_local(left);
                    let few = p.label();
                    p.branch_false(&few, |p| {
                        p.fetch_local(left);
                        p.push_i(MAX_SPAWN);
                        p.binary("gt");
                    });
                    let said = format!("PlaceAtMe: more than {MAX_SPAWN} asked for\n");
                    let said = self.asm.literal(&said);
                    p.push_s(&said);
                    p.host_stmt(hw::DEBUG_MSG);
                    p.push_i(MAX_SPAWN);
                    p.store_local(left);
                    p.place(&few);
                }
                None => {
                    p.push_i(n.clamp(1, MAX_SPAWN));
                    p.store_local(left);
                }
            }
            let (again, enough) = (p.label(), p.label());
            p.place(&again);
            p.branch_false(&enough, |p| {
                p.fetch_local(left);
                p.push_i(0);
                p.binary("gt");
            });
            if pid >> 24 == 1 {
                // Long code, so once in the program for each kind of person.
                let place = self.asm.pvar(MADE_AT, 0);
                p.fetch_local(at);
                p.store_global(place);
                let name = self.person_procedure(unit);
                p.call(&name);
            } else {
                p.push_i(pid as i32);
                Self::push_place(p, at);
                p.push_i(sid);
                p.host(hw::CREATE_OBJECT_SID);
            }
            p.store_local(kept);
            if pid >> 24 != 1 && self.moved_place(on).is_some() {
                // A script chose the place, so something may stand in it: a
                // free hex beside it does.
                p.fetch_local(kept);
                p.fetch_local(at);
                p.push_i(4);
                p.binary("div");
                p.fetch_local(at);
                p.push_i(4);
                p.binary("mod");
                p.host_stmt(hw::CRITTER_ATTEMPT_PLACEMENT);
            }
            if pid >> 24 != 1 {
                Self::hand_over(p, kept, &unit.kit);
            }
            Self::step(p, left, -1);
            p.jump(&again);
            p.place(&enough);
        }
        p.place(&skip);
    }

    /// The procedure that makes one person of `unit` at [`MADE_AT`].
    fn person_procedure(&mut self, unit: &Unit) -> String {
        let key = (unit.pid, unit.sid, unit.kit.clone());
        let index = self.made_people.iter().position(|k| *k == key);
        let index = index.unwrap_or_else(|| {
            self.made_people.push(key);
            self.made_people.len() - 1
        });
        let name = format!("mk_{index}");
        self.pending_procs.insert(name.clone());
        name
    }

    /// The body of `mk_<index>`: the person, on a free hex and with its
    /// goods; 0 when there is no room.
    pub(super) fn person_body(&mut self, p: &mut Proc, index: usize) {
        let Some((pid, sid, kit)) = self.made_people.get(index).cloned() else {
            return;
        };
        let result = p.result_slot().unwrap_or(0);
        let place = self.asm.pvar(MADE_AT, 0);
        let at = p.temp();
        p.fetch_global(place);
        p.store_local(at);
        p.push_i(pid as i32);
        Self::push_place(p, at);
        p.push_i(sid);
        p.host(hw::CREATE_OBJECT_SID);
        p.store_local(result);
        Self::onto_free_hex(p, result, at);
        Self::hand_over(p, result, &kit);
    }

    /// Pushes the hex and the elevation of a place in temporary `at`.
    fn push_place(p: &mut Proc, at: u32) {
        p.fetch_local(at);
        p.push_i(4);
        p.binary("div");
        p.fetch_local(at);
        p.push_i(4);
        p.binary("mod");
    }

    /// Adds `by` to a counting temporary.
    fn step(p: &mut Proc, t: u32, by: i32) {
        p.fetch_local(t);
        p.push_i(by);
        p.binary("add");
        p.store_local(t);
    }

    /// The made person in `t` onto the hex of `at` or a free one beside it,
    /// else beside one two steps off in each direction, then four, up to
    /// [`FARTHEST`]: never where somebody or something stands. With none free
    /// there is nobody.
    fn onto_free_hex(p: &mut Proc, t: u32, at: u32) {
        let done = p.label();
        p.branch_false(&done, |p| p.fetch_local(t));
        let attempt = |p: &mut Proc, off: Option<(u32, u32)>| {
            p.branch_false(&done, |p| {
                p.fetch_local(t);
                p.fetch_local(at);
                p.push_i(4);
                p.binary("div");
                if let Some((direction, steps)) = off {
                    p.fetch_local(direction);
                    p.fetch_local(steps);
                    p.host(hw::TILE_NUM_IN_DIRECTION);
                }
                p.fetch_local(at);
                p.push_i(4);
                p.binary("mod");
                p.host(hw::CRITTER_ATTEMPT_PLACEMENT);
            });
        };
        attempt(p, None);
        let (direction, steps) = (p.temp(), p.temp());
        let (farther, turn, turned, none) = (p.label(), p.label(), p.label(), p.label());
        p.push_i(2);
        p.store_local(steps);
        p.place(&farther);
        p.branch_false(&none, |p| {
            p.fetch_local(steps);
            p.push_i(FARTHEST);
            p.binary("le");
        });
        p.push_i(0);
        p.store_local(direction);
        p.place(&turn);
        p.branch_false(&turned, |p| {
            p.fetch_local(direction);
            p.push_i(6);
            p.binary("lt");
        });
        attempt(p, Some((direction, steps)));
        Self::step(p, direction, 1);
        p.jump(&turn);
        p.place(&turned);
        Self::step(p, steps, 2);
        p.jump(&farther);
        p.place(&none);
        p.fetch_local(t);
        p.host_stmt(hw::DESTROY_OBJECT);
        p.push_i(0);
        p.store_local(t);
        p.place(&done);
    }

    /// The goods of the made person in `t`, if anybody was made: a
    /// prototype holds none (contracts 14.163).
    fn hand_over(p: &mut Proc, t: u32, kit: &[Good]) {
        if kit.is_empty() {
            return;
        }
        let nobody = p.label();
        p.branch_false(&nobody, |p| p.fetch_local(t));
        let item = p.temp();
        for &(pid, count, put_on) in kit {
            p.push_i(pid as i32);
            p.push_i(0);
            p.push_i(0);
            p.push_i(-1);
            p.host(hw::CREATE_OBJECT_SID);
            p.store_local(item);
            p.fetch_local(t);
            p.fetch_local(item);
            p.push_i(count);
            p.host_stmt(hw::ADD_MULT_OBJS_TO_INVEN);
            if put_on {
                p.fetch_local(t);
                p.fetch_local(item);
                p.host_stmt(WIELD_OBJ_CRITTER);
            }
        }
        p.place(&nobody);
    }

    /// Whether a reference is a place and no object.
    pub(super) fn is_place(&self, form: &FormKey) -> bool {
        let mut placed = self.ctx.facts.placement.of_reference(form).peekable();
        placed.peek().is_some() && placed.all(|o| o.marker)
    }

    /// Whether `X.PlaceAtMe` needs more than X's object.
    pub(super) fn made_at_a_place(&self, on: &Option<RefExpr>) -> bool {
        !self.places_of(on).is_empty() || self.moved_place(on).is_some()
    }

    /// `set var to X.PlaceAtMe ..`.
    pub(super) fn store_made(&mut self, p: &mut Proc, var: &VarRef, call: &Call) {
        let object = p.temp();
        p.push_i(0);
        p.store_local(object);
        let told = self.spawn(p, call, Some(object));
        if self.store_object(p, var, object) {
            self.count(Outcome::Compiled, "");
            return;
        }
        let code = p.temp();
        p.push_i(0);
        p.store_local(code);
        match self.ctx.made.get(var).cloned() {
            Some(made) => {
                let done = p.label();
                p.branch_false(&done, |p| p.fetch_local(object));
                self.free_number(p, &made, code);
                for number in &made.numbers {
                    let next = p.label();
                    p.branch_false(&next, |p| {
                        p.fetch_local(code);
                        p.push_i(*number as i32);
                        p.binary("eq");
                    });
                    self.name_made(p, *number, object, told);
                    p.jump(&done);
                    p.place(&next);
                }
                p.place(&done);
            }
            None => self.fallback(
                "a thing made where no map is known: made, but its variable reads as none",
            ),
        }
        self.store_code(p, var, code);
    }

    /// The first of a variable's numbers no other variable holds, into
    /// `code`.
    fn free_number(&mut self, p: &mut Proc, made: &Made, code: u32) {
        let found = p.label();
        for number in &made.numbers {
            let next = p.label();
            for holder in &made.holders {
                if !self.has_storage(holder) {
                    continue;
                }
                p.branch_false(&next, |p| {
                    self.load_raw(p, holder);
                    p.push_i(*number as i32);
                    p.binary("ne");
                });
            }
            p.push_i(*number as i32);
            p.store_local(code);
            p.jump(&found);
            p.place(&next);
        }
        p.place(&found);
    }

    /// The object in `object` is `number` from now on; who had it before is
    /// not. A person with a program (`told`) keeps it for a load.
    fn name_made(&mut self, p: &mut Proc, number: u32, object: u32, told: bool) {
        let name = export_name(number);
        self.asm.name(&name);
        if told {
            let old = p.temp();
            p.push_n(&name);
            p.core("fetch_external", 1, 1);
            p.store_local(old);
            for (who, what) in [(old, tell(0)), (object, tell(number))] {
                let skip = p.label();
                p.branch_false(&skip, |p| p.fetch_local(who));
                p.fetch_local(who);
                p.push_i(0);
                p.push_i(what);
                p.host(hw::ADD_TIMER_EVENT);
                p.place(&skip);
            }
        }
        p.fetch_local(object);
        p.push_n(&name);
        p.core("store_external", 2, 0);
    }

    /// Pushes the object of a made thing's number, on the maps where it can
    /// be; false, with nothing emitted, for another number.
    pub(super) fn made_object(&mut self, p: &mut Proc, number: i32) -> bool {
        let Some(made) = self.ctx.made_by_number(number) else {
            return false;
        };
        let maps = made.maps.clone();
        let name = export_name(number as u32);
        self.asm.name(&name);
        let (here, end) = (p.label(), p.label());
        for map in maps {
            let next = p.label();
            Self::unless_map(p, map, &next);
            p.jump(&here);
            p.place(&next);
        }
        p.push_i(0);
        p.jump(&end);
        p.place(&here);
        p.push_n(&name);
        p.core("fetch_external", 1, 1);
        p.place(&end);
        true
    }

    /// The numbers a person of this program can be made under.
    pub(super) fn made_numbers(&self) -> Vec<u32> {
        let Some(base) = &self.actor else {
            return Vec::new();
        };
        let made = self.ctx.made.values().filter(|m| m.bases.contains(base));
        made.flat_map(|m| m.numbers.iter().copied()).collect()
    }

    /// A made person stores its object under its number.
    pub(super) fn store_made_self(&mut self, p: &mut Proc) {
        for number in self.made_numbers() {
            let name = export_name(number);
            self.asm.name(&name);
            let next = p.label();
            p.branch_false(&next, |p| {
                self.get_local(p, locals::SLOT);
                p.push_i(number as i32);
                p.binary("eq");
            });
            p.host(hw::SELF_OBJ);
            p.push_n(&name);
            p.core("store_external", 2, 0);
            p.place(&next);
        }
    }

    /// In `timed_event_p_proc`: a made person is told its number.
    pub(super) fn told_a_number(&mut self, p: &mut Proc) {
        if self.made_numbers().is_empty() {
            return;
        }
        let skip = p.label();
        p.branch_false(&skip, |p| {
            p.host(hw::FIXED_PARAM);
            p.push_i(0);
            p.binary("lt");
        });
        self.set_local_with(p, locals::SLOT, |_, p| {
            p.push_i(-1);
            p.host(hw::FIXED_PARAM);
            p.binary("sub");
        });
        self.store_made_self(p);
        p.place(&skip);
    }

    /// The exported variables of what can be made on map `map`.
    pub(super) fn made_exports(&self, map: u32) -> Vec<String> {
        let here = self.ctx.made.values().filter(|m| m.maps.contains(&map));
        here.flat_map(|m| m.numbers.iter().map(|n| export_name(*n)))
            .collect()
    }
}
