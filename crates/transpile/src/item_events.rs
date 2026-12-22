//! Item events (contracts 11.12): an item's `OnEquip`, `OnUnequip`,
//! `OnAdd` and `OnFire` blocks.
//!
//! The pinned engine runs no item procedure when an item goes on, comes
//! off or enters an inventory by any route: its item scripts get
//! `pickup_p_proc` only for a pickup from the ground, and the
//! `HOOK_INVENWIELD` point does not run for the player's inventory screen
//! (SPEC-024b 6.19), where a player equips. So the lowering watches: a
//! manifest global script (`mxitems`, `crate::codegen`) that runs every few
//! steps on every map and the world map polls, per watched item, the
//! player's worn armour and active hand (`critter_inven_obj` 0, 1, 2 and
//! `obj_pid`) and the count the player carries (`obj_is_carrying_obj_pid`),
//! keeps what it saw in campaign globals (saved with the game, the same on
//! every map), and runs the item's blocks on a change: `OnEquip` once when
//! the item goes on, `OnUnequip` once when it comes off, `OnAdd` once each
//! time the count rises, whatever brought the item (a pickup, barter, a
//! container, a script's `AddItem`).
//!
//! `OnFire` is not polled. The items stage makes a weapon whose script has
//! the block and that does no damage of its own a miscellaneous item with
//! the use action flag, so the player uses it instead of firing it, from
//! the inventory or the item slot; the engine then runs the `HOOK_USEOBJ`
//! chain (SPEC-024b 6.15) before the item's own path, and the watcher's
//! hook procedure ([`ITEM_USED`]) runs the item's `OnFire` blocks and ends
//! the action with the item kept. A weapon that does damage stays a weapon,
//! which never reaches that hook.
//!
//! This module is the build's half: which items are watched
//! ([`watched_blocks`], [`ITEM_SIGS`]), and the globals they need
//! ([`compile`]): the equipped flag and the last count, each only for an
//! item with the blocks that read it, and one global per variable of a
//! watched script (the watcher has no instance locals; a placed item's
//! program reads the same global). A layer with no watched item gains
//! nothing.

use std::collections::BTreeMap;

use crate::build::Pass;
use crate::ir::{
    Event, FormKey, Global, GlobalPurpose, RefExpr, Script, SimId, SimKind, VarTy, global_name,
};

/// The record signatures of items, whose scripts' `OnAdd`, `OnEquip`,
/// `OnUnequip` and `OnFire` blocks the watcher runs.
pub const ITEM_SIGS: &[&str] = &[
    "ALCH", "AMMO", "ARMA", "ARMO", "BOOK", "CCRD", "CHIP", "CMNY", "IMOD", "INGR", "KEYM", "LIGH",
    "MISC", "NOTE", "WEAP",
];

/// The watcher's procedure on [`USE_HOOK`], emitted only when a watched item
/// has `OnFire` blocks.
pub const ITEM_USED: &str = "item_used";

/// The hook point a critter's use of an inventory item with the use action
/// flag runs, before the item's own path (SPEC-024b 6.15).
pub const USE_HOOK: &str = "HOOK_USEOBJ";

/// The block a weapon's shot runs, as the front end keeps it: by name, in
/// [`Event::Other`].
const ON_FIRE: &str = "OnFire";

/// Whether an event is a weapon's `OnFire` block.
pub fn is_fire_event(event: &Event) -> bool {
    matches!(event, Event::Other(name) if name.eq_ignore_ascii_case(ON_FIRE))
}

/// Subrecord numbers of the watcher's globals, under the item base's
/// [`SimKind::Global`] id.
pub mod sub {
    /// The item is on the player (worn or in the active hand): 0 or 1.
    pub const EQUIPPED: u32 = 0x0002_0100;
    /// The count of the item the player carried at the last poll.
    pub const COUNT: u32 = 0x0002_0200;
}

/// The equipped flag of a watched item.
pub fn equipped_global(base: &FormKey) -> SimId {
    SimId::new(SimKind::Global, base.clone(), sub::EQUIPPED)
}

/// The last count of a watched item.
pub fn count_global(base: &FormKey) -> SimId {
    SimId::new(SimKind::Global, base.clone(), sub::COUNT)
}

/// The global of a watched script's variable `index` (shared by every item
/// with the script, as the watcher runs the script once per item base).
pub fn var_global(script: &SimId, index: u32) -> SimId {
    crate::numbering::derived::hoisted(&script.form, index)
}

/// Whether a script's text has an `OnAdd`, `OnEquip`, `OnUnequip` or
/// `OnFire` block (a `begin` line naming one), without compiling it.
pub fn text_has_blocks(source: &str) -> bool {
    text_begins(source, &["onadd", "onequip", "onunequip"]) || text_has_fire_block(source)
}

/// Whether a script's text has an `OnFire` block, without compiling it: with
/// no damage of its own, what makes a weapon an item the player uses (the
/// items stage).
pub fn text_has_fire_block(source: &str) -> bool {
    text_begins(source, &[ON_FIRE])
}

/// Whether a `begin` line of the text names one of `events`.
fn text_begins(source: &str, events: &[&str]) -> bool {
    source.lines().any(|line| {
        let mut words = line.split(';').next().unwrap_or("").split_whitespace();
        words
            .next()
            .is_some_and(|w| w.eq_ignore_ascii_case("begin"))
            && words
                .next()
                .is_some_and(|w| events.iter().any(|e| w.eq_ignore_ascii_case(e)))
    })
}

/// A watched script's blocks, by kind.
#[derive(Debug, Clone, Default)]
pub struct WatchedBlocks {
    /// `OnEquip` bodies the watcher runs (the player, or no filter).
    pub equip: Vec<Vec<crate::ir::Stmt>>,
    /// `OnUnequip` bodies.
    pub unequip: Vec<Vec<crate::ir::Stmt>>,
    /// `OnAdd` bodies (into the player's inventory, or no filter).
    pub add: Vec<Vec<crate::ir::Stmt>>,
    /// `OnFire` bodies (the block takes no filter: only the player's use of
    /// the item runs them).
    pub fire: Vec<Vec<crate::ir::Stmt>>,
    /// Blocks it cannot run, with why.
    pub dropped: Vec<(String, &'static str)>,
}

impl WatchedBlocks {
    /// Whether the watcher has anything to run.
    pub fn is_empty(&self) -> bool {
        !self.polled() && self.fire.is_empty()
    }
    /// Whether the watcher polls the item (all but `OnFire`, which the use
    /// hook runs).
    pub fn polled(&self) -> bool {
        self.watches_equip() || !self.add.is_empty()
    }
    /// Whether the equipped flag is read.
    pub fn watches_equip(&self) -> bool {
        !self.equip.is_empty() || !self.unequip.is_empty()
    }
}

/// Whether an event filter names the player (or nothing: the player is the
/// one actor and inventory watched).
fn player_or_none(filter: &Option<RefExpr>) -> bool {
    matches!(filter, None | Some(RefExpr::Player))
}

/// What the watcher runs of a script: the item blocks whose filter is the
/// player or absent; one filtered on another actor or container is not
/// watched (only the player's slots and inventory are).
pub fn watched_blocks(script: &Script) -> WatchedBlocks {
    let mut out = WatchedBlocks::default();
    for block in &script.blocks {
        match &block.event {
            Event::OnEquip { by } if player_or_none(by) => out.equip.push(block.body.clone()),
            Event::OnUnequip { by } if player_or_none(by) => out.unequip.push(block.body.clone()),
            Event::OnAdd { to } if player_or_none(to) => out.add.push(block.body.clone()),
            event if is_fire_event(event) => out.fire.push(block.body.clone()),
            Event::OnEquip { .. } => out.dropped.push((
                "OnEquip".to_owned(),
                "OnEquip filtered on an actor other than the player: only the player's slots are \
                 watched",
            )),
            Event::OnUnequip { .. } => out.dropped.push((
                "OnUnequip".to_owned(),
                "OnUnequip filtered on an actor other than the player: only the player's slots \
                 are watched",
            )),
            Event::OnAdd { .. } => out.dropped.push((
                "OnAdd".to_owned(),
                "OnAdd into a container other than the player's inventory: only the player's \
                 inventory is watched",
            )),
            _ => {}
        }
    }
    out
}

/// Whether the watcher runs an item event's block (always true for any
/// other event): its filter is the player or absent.
pub fn watcher_runs(event: &Event) -> bool {
    match event {
        Event::OnAdd { to: filter }
        | Event::OnEquip { by: filter }
        | Event::OnUnequip { by: filter } => player_or_none(filter),
        _ => true,
    }
}

/// Whether an event is one the watcher handles (for the object program of
/// a placed watched item, which leaves them to it).
pub fn is_item_event(event: &Event) -> bool {
    matches!(
        event,
        Event::OnAdd { .. } | Event::OnEquip { .. } | Event::OnUnequip { .. }
    ) || is_fire_event(event)
}

fn add(module: &mut crate::ir::Module, id: SimId, name: String, ty: VarTy) {
    module.globals.entry(id.clone()).or_insert(Global {
        id,
        purpose: GlobalPurpose::Item,
        name: global_name(&name),
        ty,
        initial: 0,
    });
}

/// The watched items' globals (the build put the items in
/// [`crate::ir::Module::item_scripts`]).
pub fn compile(pass: &mut Pass<'_>) {
    let items: BTreeMap<FormKey, SimId> = pass.module.item_scripts.clone();
    for (base, script_id) in &items {
        let Some(script) = pass.module.scripts.get(script_id).cloned() else {
            continue;
        };
        let blocks = watched_blocks(&script);
        if blocks.is_empty() {
            continue;
        }
        let name = editor_id(pass, base);
        if blocks.watches_equip() {
            add(
                pass.module,
                equipped_global(base),
                format!("{name}_EQUIPPED"),
                VarTy::Int,
            );
        }
        if !blocks.add.is_empty() {
            add(
                pass.module,
                count_global(base),
                format!("{name}_COUNT"),
                VarTy::Int,
            );
        }
        for var in &script.vars {
            add(
                pass.module,
                var_global(script_id, var.index),
                format!("{}_{}", script.editor_id, var.name),
                var.ty,
            );
        }
    }
}

fn editor_id(pass: &Pass<'_>, form: &FormKey) -> String {
    pass.source
        .names
        .binary_search_by(|n| n.form.cmp(form))
        .ok()
        .and_then(|i| pass.source.names.get(i))
        .map(|n| n.editor_id.clone())
        .unwrap_or_else(|| form.as_str().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_blocks_are_found_in_the_text() {
        assert!(text_has_blocks("scn A\nbegin OnEquip player\nend\n"));
        assert!(text_has_blocks("scn A\r\n  BEGIN onadd ; c\r\nend\r\n"));
        assert!(text_has_blocks("begin OnUnequip\nend"));
        assert!(!text_has_blocks(
            "scn A\nbegin GameMode\nend\n; begin OnAdd\n"
        ));
        assert!(!text_has_blocks("begin OnAddSomething\nend"));
        assert!(text_has_blocks("scn A\n\tBegin onfire\nend"));
        assert!(text_has_fire_block("scn A\nBEGIN OnFire ; c\nend"));
        assert!(!text_has_fire_block("begin OnEquip\nend\n; begin OnFire"));
        assert!(!text_has_fire_block("begin OnFireSomething\nend"));
    }
}
