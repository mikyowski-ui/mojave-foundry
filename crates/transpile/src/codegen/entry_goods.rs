//! What a map's entry gives or makes (contracts 14.212).
//!
//! While the engine puts a saved map back, `create_object_sid` makes nothing
//! and returns 0 (SPEC-005, word `0x80B7`), and `map_enter_p_proc` runs then.
//! So a block of the entry that gives a thing or makes somebody loses it on
//! every visit but the first, and one that counts on having done so never does
//! it again.
//!
//! Such blocks run at the entry of a first visit, as before, and on a return
//! at the map update the entry asks for (`mod_request_map_update`): the engine
//! runs it once the map stands. The load's own update comes before that and
//! may still be part of it, so a local counts the two. Blocks that make
//! nothing keep their place.

use super::asm::Proc;
use super::generator::Gen;
use super::words as hw;
use crate::ir::{Block, Event, Func, Stmt};

/// The words that make an object: a thing given that is not there yet, a
/// thing put on that is not carried, somebody made.
const MAKERS: [&str; 4] = ["AddItem", "EquipItem", "PlaceAtMe", "PlaceLeveledActorAtMe"];

/// The procedure of an object's or a person's blocks that wait.
const LOADED: &str = "loaded";

/// The counting local's values: this map has been entered before, and the
/// update the entry asked for, or the one before it, is still to come.
const SEEN: i32 = -1;
const ASKED: i32 = 1;
const BEFORE: i32 = 2;

/// Whether statements make an object.
fn makes(body: &[Stmt]) -> bool {
    crate::ir::visit::calls_in_stmts(body)
        .iter()
        .any(|c| matches!(&c.func, Func::Known(id) if MAKERS.contains(&id.name())))
}

/// Whether a trigger volume's blocks that look for people make an object.
pub(super) fn looks_and_makes(blocks: &[Block]) -> bool {
    blocks
        .iter()
        .any(|b| crate::numbering::is_trigger_event(&b.event) && makes(&b.body))
}

/// Whether `OnLoad` blocks make an object.
pub(super) fn loads_and_makes(blocks: &[Block]) -> bool {
    blocks
        .iter()
        .any(|b| b.event == Event::OnLoad && makes(&b.body))
}

impl Gen<'_, '_> {
    /// Allocates the local that counts the updates.
    pub(super) fn entry_counter(&mut self) -> u32 {
        self.local_count += 1;
        self.local_count - 1
    }

    /// At the map's entry: goes on when the map is entered for the first
    /// time, else asks for the update and jumps to `later`.
    pub(super) fn first_entry_or(&mut self, p: &mut Proc, counter: u32, later: &str) {
        let first = p.label();
        p.branch_false(&first, |p| self.get_local(p, counter));
        self.set_local(p, counter, BEFORE);
        p.host(hw::MOD_REQUEST_MAP_UPDATE);
        p.pop();
        p.jump(later);
        p.place(&first);
        self.set_local(p, counter, SEEN);
    }

    /// At a map update: jumps to `wait` while the entry's update is still to
    /// come; goes on at that update and at every later one. The temporary it
    /// returns tells whether this is that update.
    pub(super) fn update_after_entry(&mut self, p: &mut Proc, counter: u32, wait: &str) -> u32 {
        let now = p.temp();
        p.keep(now);
        self.get_local(p, counter);
        p.push_i(ASKED);
        p.binary("eq");
        p.store_local(now);
        let there = p.label();
        p.branch_false(&there, |p| {
            self.get_local(p, counter);
            p.push_i(BEFORE);
            p.binary("eq");
        });
        self.set_local(p, counter, ASKED);
        p.jump(wait);
        p.place(&there);
        let other = p.label();
        p.branch_false(&other, |p| p.fetch_local(now));
        self.set_local(p, counter, SEEN);
        p.place(&other);
        now
    }

    /// The `OnLoad` blocks of an object's or a person's `map_enter_p_proc`,
    /// where some make a thing: `counter`, else run at once.
    pub(super) fn load_blocks(
        &mut self,
        p: &mut Proc,
        on_load: &[Vec<Stmt>],
        counter: Option<u32>,
    ) {
        let Some(counter) = counter else {
            self.run_blocks(p, on_load);
            return;
        };
        let later = p.label();
        self.first_entry_or(p, counter, &later);
        p.call_stmt(LOADED);
        p.place(&later);
    }

    /// Their part of `map_update_p_proc`.
    pub(super) fn late_load_blocks(&mut self, p: &mut Proc, counter: Option<u32>) {
        let Some(counter) = counter else {
            return;
        };
        let skip = p.label();
        let now = self.update_after_entry(p, counter, &skip);
        p.branch_false(&skip, |p| p.fetch_local(now));
        p.call_stmt(LOADED);
        p.place(&skip);
    }

    /// The procedure both call.
    pub(super) fn loaded_procedure(&mut self, on_load: &[Vec<Stmt>], counter: Option<u32>) {
        if counter.is_some() {
            let mut p = Proc::new(LOADED);
            self.scope.temps.clear();
            self.run_blocks(&mut p, on_load);
            self.asm.add(p);
        }
    }
}
