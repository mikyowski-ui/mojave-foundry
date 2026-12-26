//! The item watcher `mxitems` (contracts 11.12, [`crate::item_events`]): a
//! manifest global script whose `start` runs every few steps and calls one
//! procedure per watched item with a PID (`it_<k>`, in item order). Each
//! one:
//!
//! - with `OnEquip` or `OnUnequip` blocks, finds whether the item is on
//!   the player (`critter_inven_obj(dude_obj, 0..=2)`, whose PID is the
//!   item's); when that differs from the equipped global it stores the new
//!   state, then runs the `OnEquip` blocks (on) or the `OnUnequip` blocks
//!   (off);
//! - with `OnAdd` blocks, reads the count the player carries
//!   (`obj_is_carrying_obj_pid`); above the count global, it runs them;
//!   the global then takes the count.
//!
//! An item with `OnFire` blocks gets a procedure that runs them (`fi_<k>`),
//! and the program the hook procedure [`ITEM_USED`], which the layer
//! registers on `HOOK_USEOBJ` ([`crate::lower`]): the player's use of the
//! item calls it and ends the engine's action with the item kept
//! (SPEC-024b 6.15: return 0), so that the engine neither runs its own use
//! path nor destroys the item. Without such an item neither exists.
//!
//! It sees to the player's notes too ([`crate::recordings`]): `notes` opens
//! the reader of a carried note he used (`nt_used`) and, once each, that of
//! a recording he gained whose line has a result script (`nt_<k>`), not in
//! a fight; [`ITEM_USED`] takes the use of a carried note.
//!
//! The state is stored before the blocks run, so that a block that takes
//! the item off or gives another does not run the same event again in one
//! poll. The blocks run without an object of their own (no `self`): what
//! reads the item itself takes the lowering's usual fallback.

use std::collections::{BTreeMap, BTreeSet};

use super::asm::Proc;
use super::generator::{Gen, Section};
use super::runtime::words as rw;
use super::words::{self as hw};
use crate::ir::{FormKey, LimbUse, SimId, Stmt};
use crate::item_events::{
    AIDED_HIT, ITEM_USED, LIMB_USED, LIMBS, RESTED, SLEEP_HOURS, carry_global, count_global,
    damage_global, equipped_global, gift_blocks, watched_blocks,
};
use crate::lowered::Outcome;
use crate::recordings;
use crate::runtime_state::perk_global;

/// Ticks of game time in a minute.
const TICKS_A_MINUTE: i32 = 600;

/// The layer's skills by number, as the message names them.
const SKILL_NAMES: [&str; 18] = [
    "Small Guns",
    "Big Guns",
    "Energy Weapons",
    "Unarmed",
    "Melee Weapons",
    "Throwing",
    "First Aid",
    "Doctor",
    "Sneak",
    "Lockpick",
    "Steal",
    "Traps",
    "Science",
    "Repair",
    "Speech",
    "Barter",
    "Gambling",
    "Outdoorsman",
];

impl Gen<'_, '_> {
    fn run_item_blocks(&mut self, p: &mut Proc, bodies: &[Vec<Stmt>]) {
        for body in bodies {
            self.block(p, body);
            self.count_in(Section::Scripts, Outcome::Compiled, "block");
        }
    }

    /// The equip half of an item's procedure.
    fn watch_equip(
        &mut self,
        p: &mut Proc,
        base: &FormKey,
        pid: u32,
        equip: &[Vec<Stmt>],
        unequip: &[Vec<Stmt>],
    ) {
        let Some(flag) = self.ctx.numbers.global(&equipped_global(base)) else {
            return;
        };
        let on = p.temp();
        p.push_i(0);
        p.store_local(on);
        for slot in 0..3 {
            let item = p.temp();
            p.host(hw::DUDE_OBJ);
            p.push_i(slot);
            p.host(rw::CRITTER_INVEN_OBJ);
            p.store_local(item);
            let next = p.label();
            p.branch_false(&next, |p| p.fetch_local(item));
            p.branch_false(&next, |p| {
                p.fetch_local(item);
                p.host(hw::OBJ_PID);
                p.push_i(pid as i32);
                p.binary("eq");
            });
            p.push_i(1);
            p.store_local(on);
            p.place(&next);
        }
        let done = p.label();
        p.branch_false(&done, |p| {
            p.fetch_local(on);
            p.push_i(flag as i32);
            p.host(hw::GLOBAL_VAR);
            p.binary("ne");
        });
        self.set_global_with(p, flag, |_, p| p.fetch_local(on));
        let off = p.label();
        p.branch_false(&off, |p| p.fetch_local(on));
        self.run_item_blocks(p, equip);
        p.jump(&done);
        p.place(&off);
        self.run_item_blocks(p, unequip);
        p.place(&done);
    }

    /// The add half of an item's procedure.
    fn watch_add(&mut self, p: &mut Proc, base: &FormKey, pid: u32, add: &[Vec<Stmt>]) {
        let Some(last) = self.ctx.numbers.global(&count_global(base)) else {
            return;
        };
        let count = p.temp();
        p.host(hw::DUDE_OBJ);
        p.push_i(pid as i32);
        p.host(hw::OBJ_IS_CARRYING_OBJ_PID);
        p.store_local(count);
        let same = p.label();
        p.branch_false(&same, |p| {
            p.fetch_local(count);
            p.push_i(last as i32);
            p.host(hw::GLOBAL_VAR);
            p.binary("ne");
        });
        let rose = p.temp();
        p.fetch_local(count);
        p.push_i(last as i32);
        p.host(hw::GLOBAL_VAR);
        p.binary("gt");
        p.store_local(rose);
        self.set_global_with(p, last, |_, p| p.fetch_local(count));
        p.branch_false(&same, |p| p.fetch_local(rose));
        self.run_item_blocks(p, add);
        p.place(&same);
    }

    /// The notes that are items, with their PIDs, in PID order.
    fn note_items(&self) -> Vec<(u32, SimId)> {
        let mut notes: Vec<(u32, SimId)> = self
            .ctx
            .module
            .notes
            .keys()
            .filter_map(|n| Some((*self.ctx.numbers.pids.get(&n.form)?, n.clone())))
            .collect();
        notes.sort();
        notes
    }

    /// The hook's half for the notes: the use of a carried one is asked for
    /// in the used global, its item kept. One that lies in the world keeps
    /// its own program's use.
    fn note_used(&mut self, p: &mut Proc, item: u32, notes: &[(u32, SimId)], end: &str) {
        let Some(used) = self.global(&recordings::used_global()) else {
            return;
        };
        for (first, last) in pid_runs(notes) {
            let next = p.label();
            for (pid, word) in [(first, "ge"), (last, "le")] {
                p.branch_false(&next, |p| {
                    p.fetch_local(item);
                    p.push_i(pid as i32);
                    p.binary(word);
                });
            }
            p.branch_false(&next, |p| {
                p.host(hw::DUDE_OBJ);
                p.fetch_local(item);
                p.host(hw::OBJ_IS_CARRYING_OBJ_PID);
            });
            p.push_i(0);
            p.push_i(0);
            p.host_stmt(hw::MOD_SET_HOOK_RETURN);
            self.set_global_with(p, used, |_, p| p.fetch_local(item));
            p.jump(end);
            p.place(&next);
        }
    }

    /// `nt_used`: opens the reader of the note the player used.
    fn used_note_opens(&mut self, notes: &[(u32, SimId)]) -> Option<Proc> {
        let used = self.global(&recordings::used_global())?;
        if notes.is_empty() {
            return None;
        }
        let mut p = Proc::new("nt_used");
        self.scope.temps.clear();
        let pid = p.temp();
        p.push_i(used as i32);
        p.host(hw::GLOBAL_VAR);
        p.store_local(pid);
        let end = p.label();
        p.branch_false(&end, |p| p.fetch_local(pid));
        self.set_global(&mut p, used, 0);
        for (k, (own, note)) in notes.iter().enumerate() {
            let next = p.label();
            p.branch_false(&next, |p| {
                p.fetch_local(pid);
                p.push_i(*own as i32);
                p.binary("eq");
            });
            self.scope.owner = note.form.to_string();
            let id = self.note_reader(note, k + 1);
            self.open_reader(&mut p, &id, false);
            self.results_when_read(&mut p, note);
            p.jump(&end);
            p.place(&next);
        }
        p.place(&end);
        Some(p)
    }

    /// `nt_<k>`: a recording with a result script opens once by itself when
    /// the player has it, and its script runs when it closes. A reader that
    /// could not open (another window) is asked again on the next run.
    fn recording_opens(&mut self, name: &str, note: &SimId, id: &str) -> Option<Proc> {
        let played = self.global(&recordings::played_global(note))?;
        let has = self.global(note)?;
        let mut p = Proc::new(name);
        self.scope.temps.clear();
        self.scope.owner = note.form.to_string();
        let end = p.label();
        p.branch_false(&end, |p| {
            p.push_i(played as i32);
            p.host(hw::GLOBAL_VAR);
            p.push_i(0);
            p.binary("eq");
        });
        let gained = p.label();
        let without = p.label();
        p.branch_false(&without, |p| {
            p.push_i(has as i32);
            p.host(hw::GLOBAL_VAR);
        });
        p.jump(&gained);
        p.place(&without);
        // Not in his Pip-Boy: from a container or a body it is only carried.
        match self.ctx.numbers.pids.get(&note.form).copied() {
            Some(pid) => {
                p.branch_false(&end, |p| {
                    p.host(hw::DUDE_OBJ);
                    p.push_i(pid as i32);
                    p.host(hw::OBJ_IS_CARRYING_OBJ_PID);
                });
                self.add_note(&mut p, note);
            }
            None => p.jump(&end),
        }
        p.place(&gained);
        let r = p.temp();
        self.open_reader(&mut p, id, false);
        p.store_local(r);
        p.branch_false(&end, |p| {
            p.fetch_local(r);
            p.push_i(-1);
            p.binary("ne");
        });
        self.set_global(&mut p, played, recordings::SHOWN);
        self.play_results(&mut p, note);
        p.place(&end);
        self.count_in(
            Section::Terminals,
            Outcome::Compiled,
            "voice note with a result script: opens once by itself when the player gains it",
        );
        Some(p)
    }

    /// The watcher's procedures for the notes, `notes` first (called by
    /// `start`); empty when there is nothing to see to.
    fn note_procs(&mut self, notes: &[(u32, SimId)]) -> Vec<Proc> {
        let mut procs: Vec<(String, Proc)> = Vec::new();
        let mut ids = std::collections::BTreeMap::new();
        for (k, (_, note)) in notes.iter().enumerate() {
            ids.insert(note.clone(), k + 1);
        }
        if let Some(p) = self.used_note_opens(notes) {
            procs.push(("nt_used".to_owned(), p));
        }
        for (k, note) in recordings::scripted_notes(self.ctx.module)
            .iter()
            .enumerate()
        {
            // A carried note's reader is the one its use opens.
            let id = match ids.get(note) {
                Some(n) => self.note_reader_id(note, *n),
                None => self.note_reader(note, notes.len() + k + 1),
            };
            let name = format!("nt_{}", k + 1);
            if let Some(p) = self.recording_opens(&name, note, &id) {
                procs.push((name, p));
            }
        }
        if procs.is_empty() {
            return Vec::new();
        }
        let mut all = Proc::new("notes");
        let end = all.label();
        all.branch_false(&end, |p| {
            p.host(hw::COMBAT_IS_INITIALIZED);
            p.unary("not");
        });
        for (name, _) in &procs {
            all.call_stmt(name);
        }
        all.place(&end);
        std::iter::once(all)
            .chain(procs.into_iter().map(|(_, p)| p))
            .collect()
    }

    /// The hook procedure of the watched items the player uses: `(PID,
    /// procedure)`, and of the notes he carries. Its arguments are the user and the item; any use but the
    /// player's of one of them leaves the return unset, for the engine's
    /// own handler. The return is set before the blocks run, which may end
    /// the procedure or run a hook chain of their own.
    fn item_used(&mut self, used: &[(u32, String, bool)], notes: &[(u32, SimId)]) -> Proc {
        let mut p = Proc::new(ITEM_USED);
        let end = p.label();
        p.branch_false(&end, |p| {
            p.push_i(0);
            p.host(hw::MOD_GET_HOOK_ARG);
            p.host(hw::DUDE_OBJ);
            p.binary("eq");
        });
        let item = p.temp();
        p.push_i(1);
        p.host(hw::MOD_GET_HOOK_ARG);
        p.host(hw::OBJ_PID);
        p.store_local(item);
        for (pid, name, spent) in used {
            let next = p.label();
            p.branch_false(&next, |p| {
                p.fetch_local(item);
                p.push_i(*pid as i32);
                p.binary("eq");
            });
            p.push_i(0);
            p.push_i(i32::from(*spent));
            p.host_stmt(hw::MOD_SET_HOOK_RETURN);
            p.call_stmt(name);
            p.jump(&end);
            p.place(&next);
        }
        self.note_used(&mut p, item, notes, &end);
        p.place(&end);
        p
    }

    /// One procedure per source skill the layer's skill books teach
    /// (`bk_<actor value>`), and the books it is used for, which the use
    /// destroys (contracts 14.102). Each of the layer's skills for it is
    /// raised by the books' points less what the last book overshot.
    fn skill_books(&mut self, used: &mut Vec<(u32, String, bool)>, procs: &mut Vec<Proc>) {
        let module = self.ctx.module;
        let facts = self.ctx.facts;
        let mut made = BTreeSet::new();
        for (base, av) in &module.skill_books {
            let Some(pid) = self.ctx.numbers.pids.get(base).copied() else {
                continue;
            };
            let Some(skills) = facts.book_skills.get(av).filter(|s| !s.is_empty()) else {
                continue;
            };
            let name = format!("bk_{av}");
            used.push((pid, name.clone(), true));
            if !made.insert(*av) {
                continue;
            }
            let mut p = Proc::new(&name);
            self.scope.temps.clear();
            let owed = p.temp();
            // The book's points, with what the player's perks add.
            let points = p.temp();
            p.push_i(facts.book_points);
            p.store_local(points);
            for (perk, bonus) in &module.book_perks {
                let Some(g) = self.ctx.numbers.global(&perk_global(perk)) else {
                    continue;
                };
                let without = p.label();
                p.branch_false(&without, |p| {
                    p.push_i(g as i32);
                    p.host(hw::GLOBAL_VAR);
                    p.push_i(0);
                    p.binary("gt");
                });
                p.fetch_local(points);
                p.push_i(*bonus);
                p.binary("add");
                p.store_local(points);
                p.place(&without);
            }
            let mut names = Vec::new();
            for &skill in skills {
                names.push(SKILL_NAMES.get(usize::from(skill)).copied().unwrap_or("?"));
                let carry = self.ctx.numbers.global(&carry_global(u32::from(skill)));
                p.fetch_local(points);
                if let Some(g) = carry {
                    self.get_global(&mut p, g);
                    p.binary("sub");
                }
                p.store_local(owed);
                self.raise_skill(&mut p, i32::from(skill), owed);
                if let Some(g) = carry {
                    self.set_global(&mut p, g, 0);
                    let none = p.label();
                    p.branch_false(&none, |p| {
                        p.fetch_local(owed);
                        p.push_i(0);
                        p.binary("lt");
                    });
                    self.set_global_with(&mut p, g, |_, p| {
                        p.push_i(0);
                        p.fetch_local(owed);
                        p.binary("sub");
                    });
                    p.place(&none);
                }
            }
            let said = self
                .asm
                .literal(&format!("You read the book: {} +", names.join(" and ")));
            let stop = self.asm.literal(".");
            p.push_s(&said);
            p.fetch_local(points);
            p.binary("add");
            p.push_s(&stop);
            p.binary("add");
            p.host_stmt(hw::DISPLAY_MSG);
            self.count_in(Section::Scripts, Outcome::Compiled, "skill book");
            procs.push(p);
        }
    }

    /// A procedure for each item whose use gives something (`gv_<k>`): what
    /// the scripts of its effects do when the effect begins.
    fn gift_procs(&mut self) -> Vec<(u32, String, bool)> {
        let module = self.ctx.module;
        let mut out = Vec::new();
        for (item, gift) in &module.use_gifts {
            let Some(pid) = self.ctx.numbers.pids.get(item).copied() else {
                continue;
            };
            let name = format!("gv_{}", out.len() + 1);
            let mut p = Proc::new(&name);
            for script in gift.scripts.iter().filter_map(|s| module.scripts.get(s)) {
                self.scope.owner = script.editor_id.clone();
                self.scope.temps.clear();
                self.scope.seconds = None;
                self.scope.seconds_const = 1.0;
                self.run_item_blocks(&mut p, &gift_blocks(script, item, gift.kept));
            }
            self.asm.add(p);
            out.push((pid, name, gift.kept));
        }
        self.scope.owner = "items".to_owned();
        out
    }

    /// A procedure for each item that changes the player's damage for a time
    /// (`pw_<k>`): the time is kept in the lent perk's global, the later end
    /// of two uses. As [`Self::gift_procs`]' rows; none is kept.
    fn damage_procs(&mut self) -> Vec<(u32, String, bool)> {
        let module = self.ctx.module;
        let mut out = Vec::new();
        for (item, aids) in &module.damage_aids {
            let Some(pid) = self.ctx.numbers.pids.get(item).copied() else {
                continue;
            };
            let name = format!("pw_{}", out.len() + 1);
            let mut p = Proc::new(&name);
            let ends = p.temp();
            for aid in aids {
                let Some(g) = self.ctx.numbers.global(&damage_global(&aid.perk)) else {
                    continue;
                };
                // As long as the item's own prototype has it (the table's
                // rule for drugs: whole minutes, one at least).
                let minutes = (aid.seconds as f32 * self.ctx.facts.health.aid_minutes).round();
                p.host(hw::GAME_TIME);
                p.push_i((minutes as i32).max(1) * TICKS_A_MINUTE);
                p.binary("add");
                p.store_local(ends);
                let later = p.label();
                p.branch_false(&later, |p| {
                    p.fetch_local(ends);
                    p.push_i(g as i32);
                    p.host(hw::GLOBAL_VAR);
                    p.binary("gt");
                });
                self.set_global_with(&mut p, g, |_, p| p.fetch_local(ends));
                p.place(&later);
                self.count_in(
                    Section::Scripts,
                    Outcome::Compiled,
                    "item that changes the player's damage for a time",
                );
            }
            self.asm.add(p);
            out.push((pid, name, false));
        }
        out
    }

    /// The hook procedure of a hit by the player: the damage to the target
    /// by the percent of each lent perk whose time is not over, rounded to
    /// the nearest once. Argument and return are both set, so that another
    /// member that changes the damage builds on it. `None` when no item
    /// lends one.
    fn aided_hit(&mut self) -> Option<Proc> {
        let module = self.ctx.module;
        let perks: BTreeMap<&FormKey, i32> = (module.damage_aids.values().flatten())
            .map(|aid| (&aid.perk, aid.percent))
            .collect();
        if perks.is_empty() {
            return None;
        }
        let mut p = Proc::new(AIDED_HIT);
        let end = p.label();
        let percent = p.temp();
        p.branch_false(&end, |p| {
            p.push_i(1);
            p.host(hw::MOD_GET_HOOK_ARG);
            p.host(hw::DUDE_OBJ);
            p.binary("eq");
        });
        p.push_i(100);
        p.store_local(percent);
        for (perk, by) in perks {
            let Some(g) = self.ctx.numbers.global(&damage_global(perk)) else {
                continue;
            };
            let over = p.label();
            p.branch_false(&over, |p| {
                p.host(hw::GAME_TIME);
                p.push_i(g as i32);
                p.host(hw::GLOBAL_VAR);
                p.binary("lt");
            });
            p.fetch_local(percent);
            p.push_i(by);
            p.binary("mul");
            p.push_i(100);
            p.binary("div");
            p.store_local(percent);
            p.place(&over);
        }
        p.branch_false(&end, |p| {
            p.fetch_local(percent);
            p.push_i(100);
            p.binary("ne");
        });
        let damage = p.temp();
        p.push_i(2);
        p.host(hw::MOD_GET_HOOK_ARG);
        p.fetch_local(percent);
        p.binary("mul");
        p.push_i(50);
        p.binary("add");
        p.push_i(100);
        p.binary("div");
        p.store_local(damage);
        for (index, word) in [(2, hw::MOD_SET_HOOK_ARG), (0, hw::MOD_SET_HOOK_RETURN)] {
            p.push_i(index);
            p.fetch_local(damage);
            p.host_stmt(word);
        }
        p.place(&end);
        Some(p)
    }

    /// The hook procedure of the items that mend limbs, whoever uses one
    /// and on whom: a stimpak the first crippled one of the target in the
    /// order of [`LIMBS`], another those its effects restore. The return
    /// stays unset, so the engine's own use of the item follows, but for an
    /// item that does nothing else when there is nothing to mend: 0 ends
    /// the use and keeps it.
    /// Before that, what the scripts of the used item's effects give
    /// (`gifts`: PID, procedure, kept), when the player used it on himself.
    fn limb_used(&mut self, gifts: &[(u32, String, bool)]) -> Option<Proc> {
        let mut aids: Vec<(u32, LimbUse)> = (self.ctx.module.limb_aids.iter())
            .filter_map(|(aid, does)| Some((self.ctx.numbers.pids.get(aid).copied()?, *does)))
            .collect();
        aids.sort_unstable_by_key(|(pid, _)| *pid);
        if aids.is_empty() && gifts.is_empty() {
            return None;
        }
        let mut p = Proc::new(LIMB_USED);
        let (end, mends) = (p.label(), p.label());
        let (item, who) = (p.temp(), p.temp());
        p.push_i(2);
        p.host(hw::MOD_GET_HOOK_ARG);
        p.host(hw::OBJ_PID);
        p.store_local(item);
        p.push_i(0);
        p.host(hw::MOD_GET_HOOK_ARG);
        p.store_local(who);
        for (pid, name, kept) in gifts {
            let next = p.label();
            p.branch_false(&next, |p| {
                p.fetch_local(item);
                p.push_i(*pid as i32);
                p.binary("eq");
            });
            for arg in [0, 1] {
                p.branch_false(&next, |p| {
                    p.push_i(arg);
                    p.host(hw::MOD_GET_HOOK_ARG);
                    p.host(hw::DUDE_OBJ);
                    p.binary("eq");
                });
            }
            if *kept {
                p.push_i(0);
                p.push_i(0);
                p.host_stmt(hw::MOD_SET_HOOK_RETURN);
            }
            p.call_stmt(name);
            p.place(&next);
        }
        let crippled = |p: &mut Proc, limbs: i32| {
            p.fetch_local(who);
            p.host(hw::CRITTER_STATE);
            p.push_i(limbs);
            p.binary("band");
        };
        let mut one = false;
        for (pid, does) in aids {
            let next = p.label();
            p.branch_false(&next, |p| {
                p.fetch_local(item);
                p.push_i(pid as i32);
                p.binary("eq");
            });
            if does.limbs == 0 {
                one = true;
                p.jump(&mends);
            } else {
                let whole = p.label();
                p.branch_false(&whole, |p| crippled(p, does.limbs));
                self.cure_limbs(&mut p, who, does.limbs);
                p.jump(&end);
                p.place(&whole);
                if does.only {
                    p.push_i(0);
                    p.push_i(0);
                    p.host_stmt(hw::MOD_SET_HOOK_RETURN);
                }
                p.jump(&end);
            }
            p.place(&next);
            self.count_in(
                Section::Scripts,
                Outcome::Compiled,
                "item that mends a limb",
            );
        }
        p.jump(&end);
        p.place(&mends);
        if one {
            for limb in LIMBS {
                let next = p.label();
                p.branch_false(&next, |p| crippled(p, limb));
                self.cure_limbs(&mut p, who, limb);
                p.jump(&end);
                p.place(&next);
            }
        }
        p.place(&end);
        Some(p)
    }

    /// The hook procedure of the player's rest: one that ended by itself
    /// and was long enough to count as sleep mends every limb.
    fn rested(&mut self) -> Proc {
        let mut p = Proc::new(RESTED);
        let end = p.label();
        for (arg, word, value) in [(1, "eq", 1), (2, "ge", SLEEP_HOURS)] {
            p.branch_false(&end, |p| {
                p.push_i(arg);
                p.host(hw::MOD_GET_HOOK_ARG);
                p.push_i(value);
                p.binary(word);
            });
        }
        p.host(hw::DUDE_OBJ);
        p.push_i(LIMBS.iter().sum());
        p.host_stmt(hw::MOD_CRITTER_HEAL_INJURY);
        p.place(&end);
        p
    }

    /// The watcher's program.
    pub fn item_watch_program(&mut self) {
        self.scope.has_self = false;
        self.scope.section = Some(Section::Scripts);
        self.local_count = 0;
        let module = self.ctx.module;
        let mut start = Proc::new("start");
        let mut procs = Vec::new();
        let mut fires = Vec::new();
        let mut used = Vec::new();
        for (base, script_id) in &module.item_scripts {
            let Some(script) = module.scripts.get(script_id) else {
                continue;
            };
            let blocks = watched_blocks(script);
            self.scope.owner = script.editor_id.clone();
            for (event, why) in &blocks.dropped {
                self.count_in(
                    Section::Scripts,
                    Outcome::Dropped,
                    &format!("block {event}: {why}"),
                );
            }
            if blocks.is_empty() {
                continue;
            }
            let Some(pid) = self.ctx.numbers.pids.get(base).copied() else {
                for _ in 0..blocks.equip.len()
                    + blocks.unequip.len()
                    + blocks.add.len()
                    + blocks.fire.len()
                {
                    self.count_in(
                        Section::Scripts,
                        Outcome::Dropped,
                        "item block of an item with no PID in the layer: nothing to watch",
                    );
                }
                continue;
            };
            if !blocks.fire.is_empty() {
                let name = format!("fi_{}", fires.len() + 1);
                let mut p = Proc::new(&name);
                self.scope.temps.clear();
                self.scope.seconds = None;
                self.scope.seconds_const = 1.0;
                self.run_item_blocks(&mut p, &blocks.fire);
                used.push((pid, name, false));
                fires.push(p);
            }
            if !blocks.polled() {
                continue;
            }
            let name = format!("it_{}", procs.len() + 1);
            let mut p = Proc::new(&name);
            self.scope.temps.clear();
            self.scope.seconds = None;
            self.scope.seconds_const = 1.0;
            if blocks.watches_equip() {
                self.watch_equip(&mut p, base, pid, &blocks.equip, &blocks.unequip);
            }
            if !blocks.add.is_empty() {
                self.watch_add(&mut p, base, pid, &blocks.add);
            }
            start.call_stmt(&name);
            procs.push(p);
        }
        self.skill_books(&mut used, &mut fires);
        let notes = self.note_items();
        let note_procs = self.note_procs(&notes);
        self.scope.owner = "items".to_owned();
        if !note_procs.is_empty() {
            start.call_stmt("notes");
        }
        self.asm.add(start);
        for p in procs.into_iter().chain(fires).chain(note_procs) {
            self.asm.add(p);
        }
        if !used.is_empty() || !notes.is_empty() {
            let p = self.item_used(&used, &notes);
            self.asm.add(p);
        }
        let mut gifts = self.gift_procs();
        gifts.extend(self.damage_procs());
        if let Some(p) = self.aided_hit() {
            self.asm.add(p);
        }
        if let Some(p) = self.limb_used(&gifts) {
            self.asm.add(p);
        }
        if !module.limb_aids.is_empty() {
            let p = self.rested();
            self.asm.add(p);
        }
    }
}

/// The runs of successive PIDs of the notes, first and last of each.
fn pid_runs(notes: &[(u32, SimId)]) -> Vec<(u32, u32)> {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for (pid, _) in notes {
        match runs.last_mut() {
            Some((_, last)) if *pid <= *last + 1 => *last = *pid,
            _ => runs.push((*pid, *pid)),
        }
    }
    runs
}
