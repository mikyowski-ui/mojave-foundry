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
//! The state is stored before the blocks run, so that a block that takes
//! the item off or gives another does not run the same event again in one
//! poll. The blocks run without an object of their own (no `self`): what
//! reads the item itself takes the lowering's usual fallback.

use super::asm::Proc;
use super::generator::{Gen, Section};
use super::runtime::words as rw;
use super::words::{self as hw};
use crate::ir::{FormKey, Stmt};
use crate::item_events::{ITEM_USED, count_global, equipped_global, watched_blocks};
use crate::lowered::Outcome;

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

    /// The hook procedure of the watched items the player uses: `(PID,
    /// procedure)`. Its arguments are the user and the item; any use but the
    /// player's of one of them leaves the return unset, for the engine's
    /// own handler. The return is set before the blocks run, which may end
    /// the procedure or run a hook chain of their own.
    fn item_used(&mut self, used: &[(u32, String)]) -> Proc {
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
        for (pid, name) in used {
            let next = p.label();
            p.branch_false(&next, |p| {
                p.fetch_local(item);
                p.push_i(*pid as i32);
                p.binary("eq");
            });
            p.push_i(0);
            p.push_i(0);
            p.host_stmt(hw::MOD_SET_HOOK_RETURN);
            p.call_stmt(name);
            p.jump(&end);
            p.place(&next);
        }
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
                used.push((pid, name));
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
        self.scope.owner = "items".to_owned();
        self.asm.add(start);
        for p in procs.into_iter().chain(fires) {
            self.asm.add(p);
        }
        if !used.is_empty() {
            let p = self.item_used(&used);
            self.asm.add(p);
        }
    }
}
