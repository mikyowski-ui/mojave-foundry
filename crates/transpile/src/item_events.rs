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
use crate::codegen::runtime::crippled_bit;
use crate::ir::{
    Call, DamageAid, Event, Expr, FormKey, Func, Global, GlobalPurpose, LimbUse, RefExpr, Script,
    ScriptKind, SimId, SimKind, Stmt, VarTy, global_name,
};
use crate::obscript::{self, ScriptInput};
use crate::texts::TextTable;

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

/// The watcher's procedure on [`TREAT_HOOK`]: what a used item mends of its
/// target's crippled limbs (contracts 14.158). Emitted when the layer has
/// such an item.
pub const LIMB_USED: &str = "limb_used";

/// The hook point of a drug's use, by the player or by a critter, on
/// itself or on another critter: target, user, item (SPEC-024b 6.15).
pub const TREAT_HOOK: &str = "HOOK_USEOBJON";

/// The watcher's procedure on [`REST_HOOK`]: a rest makes the player's
/// limbs whole.
pub const RESTED: &str = "rested";

/// The hook point of the player's own rest on the Pip-Boy: time, how it
/// stands (1: it ended by itself), hours, minutes (SPEC-024b 6.19).
/// Travel and time that scripts let pass do not run it.
pub const REST_HOOK: &str = "HOOK_RESTTIMER";

/// The shortest rest that counts as sleep: the source sleeps by whole
/// hours. No record says so; it is our reading.
pub const SLEEP_HOURS: i32 = 1;

/// The bits of a critter's crippled limbs, in the order one use of an item
/// mends one of them: legs, arms, eyes. The order is ours.
pub const LIMBS: [i32; 5] = [0x04, 0x08, 0x10, 0x20, 0x40];

/// The block a weapon's shot runs, as the front end keeps it: by name, in
/// [`Event::Other`].
const ON_FIRE: &str = "OnFire";

/// Whether an event is a weapon's `OnFire` block.
pub fn is_fire_event(event: &Event) -> bool {
    matches!(event, Event::Other(name) if name.eq_ignore_ascii_case(ON_FIRE))
}

/// The watcher's procedure on [`HIT_HOOK`]: the player's hits do more
/// damage while a drug or a food works (contracts 14.175). Emitted when the
/// layer has such an item.
pub const AIDED_HIT: &str = "aided_hit";

/// The hook point of a hit, before anything is debited: once a victim, with
/// the target, the attacker and the damage to the target; return 0 is that
/// damage (SPEC-024b 6.11).
pub const HIT_HOOK: &str = "HOOK_COMBATDAMAGE";

/// Subrecord numbers of the watcher's globals, under the item base's
/// [`SimKind::Global`] id.
pub mod sub {
    /// The item is on the player (worn or in the active hand): 0 or 1.
    pub const EQUIPPED: u32 = 0x0002_0100;
    /// The count of the item the player carried at the last poll.
    pub const COUNT: u32 = 0x0002_0200;
    /// Under a perk: the game time at which what it does to damage ends.
    pub const DAMAGE: u32 = 0x0002_0300;
}

/// The end of what a lent perk does to the player's damage.
pub fn damage_global(perk: &FormKey) -> SimId {
    SimId::new(SimKind::Global, perk.clone(), sub::DAMAGE)
}

/// The equipped flag of a watched item.
pub fn equipped_global(base: &FormKey) -> SimId {
    SimId::new(SimKind::Global, base.clone(), sub::EQUIPPED)
}

/// The last count of a watched item.
pub fn count_global(base: &FormKey) -> SimId {
    SimId::new(SimKind::Global, base.clone(), sub::COUNT)
}

/// The layer's skills, numbered from 0.
pub const SKILLS: u32 = 18;

/// What a book's raise of one of the layer's skills overshot by (a tagged
/// skill gains two points for one), taken from the next one.
pub fn carry_global(skill: u32) -> SimId {
    SimId::new(SimKind::Global, FormKey::converter(), 0x0B00_0000 + skill)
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

/// The name of the call that gives an item.
const GIVES: &str = "AddItem";

/// Whether a script's text may give something, without compiling it.
pub fn text_gives(source: &str) -> bool {
    source.to_ascii_lowercase().contains("additem")
}

/// Whether a script gives something when its effect begins. One with
/// variables of its own does not count: nothing would keep them.
pub fn gives(script: &Script) -> bool {
    script.vars.is_empty()
        && (script.blocks.iter())
            .filter(|b| b.event == Event::ScriptEffectStart)
            .flat_map(|b| crate::ir::visit::calls_in_stmts(&b.body))
            .any(is_gift)
}

fn is_gift(call: &Call) -> bool {
    matches!(&call.func, Func::Known(id) if id.name() == GIVES)
}

/// Whether a statement gives one of `item` itself, whatever else holds.
fn gives_back(stmt: &Stmt, item: &FormKey) -> bool {
    matches!(stmt, Stmt::Call(call) if is_gift(call)
        && matches!(call.on, None | Some(RefExpr::Player))
        && matches!(call.args.first(), Some(Expr::Form(f)) if f == item)
        && matches!(call.args.get(1), None | Some(Expr::Int(1))))
}

/// Whether one of the scripts gives `item` itself back.
pub fn returns(script: &Script, item: &FormKey) -> bool {
    (script.blocks.iter())
        .filter(|b| b.event == Event::ScriptEffectStart)
        .flat_map(|b| &b.body)
        .any(|stmt| gives_back(stmt, item))
}

/// What a use of `item` by the player on himself runs of a script: its
/// `ScriptEffectStart` blocks, what they give to nobody named given to the
/// player, whom the effect works on. `kept`: without the item itself.
pub fn gift_blocks(script: &Script, item: &FormKey, kept: bool) -> Vec<Vec<Stmt>> {
    fn to_player(stmts: &mut [Stmt]) {
        for stmt in stmts {
            match stmt {
                Stmt::Call(call) if is_gift(call) && call.on.is_none() => {
                    call.on = Some(RefExpr::Player);
                }
                Stmt::If { arms, otherwise } => {
                    arms.iter_mut().for_each(|(_, body)| to_player(body));
                    to_player(otherwise);
                }
                _ => {}
            }
        }
    }
    (script.blocks.iter())
        .filter(|b| b.event == Event::ScriptEffectStart)
        .map(|b| {
            let mut body = b.body.clone();
            body.retain(|stmt| !(kept && gives_back(stmt, item)));
            to_player(&mut body);
            body
        })
        .collect()
}

/// The limbs a script makes whole when its effect begins: each body part
/// whose condition the block restores in full (100), on the one it works on
/// and whatever else holds.
fn restored_limbs(script: &Script) -> i32 {
    let mut limbs = 0;
    for stmt in (script.blocks.iter())
        .filter(|b| b.event == Event::ScriptEffectStart)
        .flat_map(|b| &b.body)
    {
        if let Stmt::Call(Call {
            func: Func::Known(id),
            on: None,
            args,
        }) = stmt
            && id.name() == "RestoreActorValue"
            && let [Expr::Int(part), Expr::Int(points), ..] = args.as_slice()
            && *points >= 100
        {
            limbs |= crippled_bit(*part as u32).unwrap_or(0);
        }
    }
    limbs
}

/// The script of an effect, read only: nothing of it joins the layer.
fn effect_script(pass: &Pass<'_>, form: &FormKey) -> Option<Script> {
    let script = pass.source.scripts.get(form)?;
    let input = ScriptInput {
        id: SimId::of(SimKind::Script, form),
        editor_id: script.editor_id.clone().unwrap_or_default(),
        kind: ScriptKind::Effect,
        source: &script.body.source,
        declared: &script.body.vars,
        references: &script.body.references,
        quest: None,
        implicit: None,
    };
    Some(obscript::compile(&input, pass.names, &mut TextTable::default()).script)
}

/// The perks of [`crate::source::SimSource::damage_perks`] that an effect's
/// script gives the player when the effect begins and takes away when it
/// ends, each as a call of its own.
fn lent_perks(pass: &Pass<'_>, script: &Script) -> Vec<FormKey> {
    let named = |event: &Event, name: &str| -> Vec<FormKey> {
        (script.blocks.iter())
            .filter(|b| b.event == *event)
            .flat_map(|b| &b.body)
            .filter_map(|stmt| match stmt {
                Stmt::Call(Call {
                    func: Func::Known(id),
                    on: None | Some(RefExpr::Player),
                    args,
                }) if id.name() == name => match args.first() {
                    Some(Expr::Form(perk)) => Some(perk.clone()),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    };
    let taken = named(&Event::ScriptEffectFinish, "RemovePerk");
    let mut lent = named(&Event::ScriptEffectStart, "AddPerk");
    lent.retain(|p| taken.contains(p) && pass.source.damage_perks.contains_key(p));
    lent
}

/// What each item does for a time to the damage of the player's hits.
fn damage_aids(pass: &Pass<'_>) -> BTreeMap<FormKey, Vec<DamageAid>> {
    let mut aids = BTreeMap::new();
    if pass.source.damage_perks.is_empty() {
        return aids;
    }
    for (item, aid) in &pass.source.limb_aids {
        let mut does = Vec::new();
        for (form, &seconds) in aid.scripts.iter().filter(|(_, s)| **s > 0) {
            let Some(script) = effect_script(pass, form) else {
                continue;
            };
            does.extend(lent_perks(pass, &script).into_iter().map(|perk| DamageAid {
                percent: pass.source.damage_perks[&perk],
                perk,
                seconds,
            }));
        }
        if !does.is_empty() {
            aids.insert(item.clone(), does);
        }
    }
    aids
}

/// What each item of [`crate::source::SimSource::limb_aids`] does; one whose
/// scripts restore no limb is none.
fn limb_uses(pass: &Pass<'_>) -> BTreeMap<FormKey, LimbUse> {
    let mut uses = BTreeMap::new();
    for (item, aid) in &pass.source.limb_aids {
        let mut limbs = if aid.all { LIMBS.iter().sum() } else { 0 };
        let mut only = !aid.one && !aid.other;
        for form in aid.scripts.keys() {
            let restored = effect_script(pass, form).map_or(0, |s| restored_limbs(&s));
            limbs |= restored;
            only &= restored != 0;
        }
        if aid.one || limbs != 0 {
            uses.insert(item.clone(), LimbUse { limbs, only });
        }
    }
    uses
}

/// The watched items' globals (the build put the items in
/// [`crate::ir::Module::item_scripts`]).
pub fn compile(pass: &mut Pass<'_>) {
    pass.module.skill_books = pass.source.skill_books.clone();
    pass.module.book_perks = pass.source.book_perks.clone();
    pass.module.limb_aids = limb_uses(pass);
    pass.module.damage_aids = damage_aids(pass);
    let lent: Vec<FormKey> = (pass.module.damage_aids.values().flatten())
        .map(|aid| aid.perk.clone())
        .collect();
    for perk in &lent {
        let name = format!("DAMAGE_UNTIL_{}", editor_id(pass, perk));
        add(pass.module, damage_global(perk), name, VarTy::Int);
    }
    if !pass.module.skill_books.is_empty() {
        for perk in pass.source.book_perks.keys() {
            let name = editor_id(pass, perk);
            add(
                pass.module,
                crate::runtime_state::perk_global(perk),
                format!("PERK_{name}"),
                VarTy::Int,
            );
        }
    }
    if !pass.module.skill_books.is_empty() {
        for skill in 0..SKILLS {
            add(
                pass.module,
                carry_global(skill),
                format!("BOOK_CARRY_{skill}"),
                VarTy::Int,
            );
        }
    }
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
