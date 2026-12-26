//! What a player sees of the screen in front, for a scripted test run that
//! plays the inventory, loot and barter screens (`mojave-convert
//! test-story`, contracts 13.8): a manifest-scripting program (SPEC-024a)
//! that writes what the played step needs to know to the mod log, so that
//! the run can put the pointer where a player would. It changes nothing.
//!
//! Two keys drive it, both of which the engine gives no action
//! (a lock key on its own "translates to no key code"):
//! [`CUE_KEY`] starts the next step's group of objects, globals and items,
//! and [`LOOK_KEY`] writes one look:
//!
//! ```text
//! look <n> begin <game mode bits> <active hand> <interface disabled> <game time>
//! x <n> <object id> <found> <PID> <locked> <open> <type> <critter state>
//! v <n> <global index> <value>
//! i <n> <PID> <item type> <extended flags>
//! w <n> <slot> <PID>
//! b <n> <asking price> <value of the player's offer>
//! c <n> <list> <PID> <count>
//! look <n> end
//! ```
//!
//! `n` counts the looks from 1. The **lists** are the player's inventory
//! ([`PLAYER`]), those of the step's objects ([`OBJECTS`] plus the place in
//! the group) and, while the barter screen is open, [`MERCHANT`],
//! [`MERCHANT_TABLE`] and [`PLAYER_TABLE`]; `c` counts the step's items in
//! each. `w` is written for the player's filled slots ([`SLOTS`]).
//!
//! **Which row an item stands on** no word of the engine's sfall mode says
//! (`inven_cmds` is not in it). A player finds an item by examining the
//! rows, and so does the run: the engine runs `HOOK_DESCRIPTIONOBJ` for an
//! examined item, where the program writes
//!
//! ```text
//! d <object> <PID> <flags>
//! ```
//!
//! which the next look carries ([`Look::examined`]). The barter screen's
//! tables, merchant and price come from `HOOK_BARTERPRICE`'s arguments,
//! which the engine runs whenever a table changes. Neither procedure
//! returns anything, so the text and the price stay.
//!
//! A run with a fight the player heals himself in ([`LookSpec::fight`])
//! also reads the fight as he sees it:
//!
//! ```text
//! p <n> <hit points> <most> <action points> <turns> <map> <hex> <elevation> <team> <object id>
//! h <n> <slot> <object id> <rounds in it>
//! f <n> <object id> <hex> <hit points> <team> <opponent's object id> <state> <flags>
//! g <object> <item type> <rounds in it>
//! s <target's object id> <body part> <chance> <result>
//! ```
//!
//! `f` is a critter on his elevation, not written while others have their
//! turn; `g` follows a `d`; `s` is a shot or blow of his own, from
//! `HOOK_AFTERHITROLL`, and goes to the next look like a `d`.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::int::{AsmError, Words, assemble};

/// The physical key that writes a look.
pub const LOOK_KEY: &str = "ScrollLock";
/// Its scan code.
pub const LOOK_SCAN: i32 = 70;
/// The physical key that cues the next step's group.
pub const CUE_KEY: &str = "NumLock";
/// Its scan code.
pub const CUE_SCAN: i32 = 69;
/// The procedure of the key-press hook ([`crate::probe::HOOK_POINT`]).
pub const PROCEDURE: &str = "on_key";
/// The procedure of the barter price hook.
pub const BARTER_PROCEDURE: &str = "on_barter";
/// The barter price hook point.
pub const BARTER_POINT: &str = "HOOK_BARTERPRICE";
/// The procedure of the examine hook.
pub const EXAMINE_PROCEDURE: &str = "on_examine";
/// The examine hook point.
pub const EXAMINE_POINT: &str = "HOOK_DESCRIPTIONOBJ";

/// The procedure that counts the player's turns, for a look that reads his
/// points, and its hook point.
pub const TURN_PROCEDURE: &str = "on_turn";
pub const TURN_POINT: &str = crate::probe::TURN_POINT;
/// The procedure that writes his shots, and its hook point.
pub const ROLL_PROCEDURE: &str = "on_roll";
pub const ROLL_POINT: &str = "HOOK_AFTERHITROLL";

/// The player's inventory.
pub const PLAYER: u32 = 0;
/// The merchant's inventory, as the barter screen shows it.
pub const MERCHANT: u32 = 1;
/// The merchant's table (what the player asks for).
pub const MERCHANT_TABLE: u32 = 2;
/// The player's table (what the player offers).
pub const PLAYER_TABLE: u32 = 3;
/// The cued step's first object's inventory.
pub const OBJECTS: u32 = 10;

/// `get_game_mode` bits of the screens a step plays.
pub mod mode {
    pub const WORLD_MAP: i32 = 0x1;
    /// A map of the game, whatever lies over it.
    pub const MAP: i32 = 0x2;
    pub const DIALOGUE: i32 = 0x4;
    /// The game menu: the engine opens its options screen (0x80) on Escape
    /// over the map; 0x8 is sfall's own bit for an escape menu.
    pub const MENU: i32 = 0x8 | 0x80;
    pub const COMBAT: i32 = 0x40;
    /// The player's own turn of a fight.
    pub const TURN: i32 = 0x800;
    pub const INVENTORY: i32 = 0x1000;
    pub const LOOT: i32 = 0x10000;
    pub const BARTER: i32 = 0x20000;
}
/// Object flags of an item in a slot: the left hand (the inventory
/// screen's item 1), the right hand (item 2) and worn.
pub const LEFT_HAND: i32 = 0x0100_0000;
pub const RIGHT_HAND: i32 = 0x0200_0000;
pub const WORN: i32 = 0x0400_0000;
/// The player's slots: `critter_inven_obj2`'s selector and the flag of an
/// item in it.
pub const SLOTS: [(u32, i32); 3] = [(0, WORN), (1, RIGHT_HAND), (2, LEFT_HAND)];
/// Item prototype types.
pub const TYPE_ARMOUR: i32 = 0;
pub const TYPE_DRUG: i32 = 2;
pub const TYPE_WEAPON: i32 = 3;
pub const TYPE_AMMO: i32 = 4;
/// Extended prototype flags: use, and use on an object.
pub const EXT_USE: i32 = 0x800;
pub const EXT_USE_ON: i32 = 0x1000;

/// sfall words (the engine's sfall mode).
const ACTIVE_HAND: u16 = 0x8193;
const LIST_BEGIN: u16 = 0x820d;
const LIST_NEXT: u16 = 0x820e;
const LIST_END: u16 = 0x820f;
const AMMO_COUNT: u16 = 0x8219;
/// `get_last_attacker`: the engine gives the one the critter fights.
const ATTACK_TARGET: u16 = 0x8249;
const SFALL_FUNC2: u16 = 0x8278;
/// `list_begin`'s type for every placed object.
const LIST_ALL: i32 = 9;
/// `get_proto_data`, and the offsets of the item type and extended flags.
const PROTO_DATA: u16 = 0x8204;
const PROTO_TYPE: i32 = 32;
const PROTO_EXT: i32 = 24;
/// `get_object_data`'s offset of the flags.
const FLAGS: i32 = 0x24;
/// And of a critter's action points and the hit points it has left
/// (`get_critter_stat` reads 0 for those, stat 35).
const ACTION_POINTS: i32 = 0x40;
const HIT_POINTS: i32 = 0x58;
const ELEVATION: i32 = 0x28;
/// `has_trait`'s object kind and its team selector.
const TRAIT_OBJECT: i32 = 1;
const TRAIT_TEAM: i32 = 6;
/// `get_critter_stat`'s most hit points.
const STAT_MAX_HP: i32 = 7;
/// The most objects, globals and items one step's group may hold.
pub const MAX_GROUP: usize = 64;

/// Program variables.
mod var {
    pub const LOOKS: u32 = 0;
    pub const CUE: u32 = 1;
    pub const LIST: u32 = 2;
    pub const OWNER: u32 = 3;
    pub const PRICE: u32 = 4;
    pub const MERCHANT: u32 = 5;
    pub const TABLE: u32 = 6;
    pub const OFFER: u32 = 7;
    pub const VALUE: u32 = 8;
    pub const COUNT: u32 = 9;
    /// Only with [`super::LookSpec::fight`]: the player's turns so far.
    pub const TURNS: u32 = COUNT;
}

/// What a step's looks read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LookGroup {
    /// Map object ids: their lock and state, and the items they hold.
    pub objects: Vec<u32>,
    /// Campaign globals.
    pub globals: Vec<u32>,
    /// PIDs of the items the step moves or uses.
    pub items: Vec<u32>,
    /// The critters around him (`f`); only with [`LookSpec::fight`].
    pub critters: bool,
}

impl LookGroup {
    fn len(&self) -> usize {
        self.objects.len() + self.globals.len() + self.items.len()
    }
}

/// What the looks of a run read: one group per step that looks, in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LookSpec {
    pub steps: Vec<LookGroup>,
    /// Whether a step barters: the program then joins the price hook.
    pub barter: bool,
    /// Whether a look reads the player's hit points (`p`); a program that
    /// does not ask is byte for byte what it was.
    pub vitals: bool,
    /// Whether a step plays the player's turns of a fight: `p` then says also
    /// where he stands and his action points, the critters around him are
    /// read, and the program joins the turn and the roll hook.
    pub fight: bool,
}

fn fetch(v: u32) -> String {
    format!("    push.i {v}\n    fetch_global\n")
}

fn store(s: &mut String, v: u32) {
    let _ = write!(s, "    push.i {v}\n    store_global\n");
}

/// Appends `" " + <value>` to the text on top.
fn sep(s: &mut String, value: &str) {
    let _ = write!(s, "    push.s l_sp\n    add\n{value}    add\n");
}

/// The text `<prefix><looks>`; what follows is added to it by [`finish`], so
/// that the rest of a line is the same text at every look.
fn begin(s: &mut String, prefix: &str) {
    let _ = write!(s, "    push.s {prefix}\n{}    add\n", fetch(var::LOOKS));
}

fn finish(s: &mut String) {
    s.push_str("    add\n    mod_log\n");
}

/// Runs what follows only when `value` equals `want`, else jumps to `label`.
fn unless_eq(s: &mut String, value: &str, want: i32, label: &str) {
    let _ = write!(
        s,
        "    push.a {label}\n{value}    push.i {want}\n    eq\n    bz\n"
    );
}

fn unless_nonzero(s: &mut String, value: &str, label: &str) {
    let _ = write!(
        s,
        "    push.a {label}\n{value}    push.i 0\n    ne\n    bz\n"
    );
}

/// `get_object_data(<object>, <offset>)`.
fn data(object: &str, offset: i32) -> String {
    format!("    push.s l_data\n{object}    push.i {offset}\n    op {SFALL_FUNC2:#06x}\n")
}

/// How many of each item the object in [`var::OWNER`] holds, as `list`.
fn counts(s: &mut String, list: u32, items: &[u32]) {
    if items.is_empty() {
        return;
    }
    let end = format!("list_{list}_{}", s.len());
    unless_nonzero(s, &fetch(var::OWNER), &end);
    for pid in items {
        begin(s, "l_c");
        let _ = writeln!(s, "    push.s l_none");
        sep(s, &format!("    push.i {list}\n"));
        sep(s, &format!("    push.i {pid}\n"));
        sep(
            s,
            &format!(
                "{}    push.i {pid}\n    obj_is_carrying_obj_pid\n",
                fetch(var::OWNER)
            ),
        );
        finish(s);
    }
    let _ = writeln!(s, "{end}:");
}

/// The state of the group's objects and what they hold, each at its place
/// in the group, in one pass over the world's placed objects.
fn objects(s: &mut String, group: usize, of: &LookGroup) {
    let scan = format!("scan_{group}");
    let end = format!("scan_{group}_end");
    let _ = write!(s, "    push.i {LIST_ALL}\n    op {LIST_BEGIN:#06x}\n");
    store(s, var::LIST);
    let _ = writeln!(s, "{scan}:");
    let _ = writeln!(s, "{}    op {LIST_NEXT:#06x}", fetch(var::LIST));
    store(s, var::OWNER);
    unless_nonzero(s, &fetch(var::OWNER), &end);
    for (k, id) in of.objects.iter().enumerate() {
        let next = format!("scan_{group}_{k}");
        let own = fetch(var::OWNER);
        unless_eq(s, &data(&own, 0), *id as i32, &next);
        begin(s, "l_x");
        let _ = writeln!(s, "    push.s l_id_{id}");
        for word in ["obj_pid", "obj_is_locked", "obj_is_open", "obj_type"] {
            sep(s, &format!("{own}    {word}\n"));
        }
        sep(s, &format!("{own}    critter_state\n"));
        finish(s);
        counts(s, OBJECTS + k as u32, &of.items);
        let _ = write!(s, "    push.a {scan}\n    jmp\n");
        let _ = writeln!(s, "{next}:");
    }
    let _ = write!(s, "    push.a {scan}\n    jmp\n{end}:\n");
    let _ = writeln!(s, "{}    op {LIST_END:#06x}", fetch(var::LIST));
}

fn team(object: &str) -> String {
    format!("    push.i {TRAIT_OBJECT}\n{object}    push.i {TRAIT_TEAM}\n    has_trait\n")
}

/// The other critters on the player's elevation, one pass over the world's
/// placed objects; none while others have their turn of a fight.
fn critters(s: &mut String, group: usize) {
    let (scan, end) = (format!("critters_{group}"), format!("critters_{group}_end"));
    let done = format!("critters_{group}_done");
    let others = format!(
        "    mod_game_mode\n    push.i {}\n    band\n    push.i {}\n    ne\n",
        mode::COMBAT | mode::TURN,
        mode::COMBAT
    );
    unless_nonzero(s, &others, &done);
    let _ = write!(s, "    push.i {LIST_ALL}\n    op {LIST_BEGIN:#06x}\n");
    store(s, var::LIST);
    let _ = writeln!(s, "{scan}:");
    let _ = writeln!(s, "{}    op {LIST_NEXT:#06x}", fetch(var::LIST));
    store(s, var::OWNER);
    let own = fetch(var::OWNER);
    unless_nonzero(s, &own, &end);
    unless_eq(s, &format!("{own}    obj_type\n"), 1, &scan);
    unless_nonzero(s, &format!("{own}    dude_obj\n    ne\n"), &scan);
    unless_nonzero(
        s,
        &format!(
            "{}{}    eq\n",
            data(&own, ELEVATION),
            data("    dude_obj\n", ELEVATION)
        ),
        &scan,
    );
    begin(s, "l_f");
    s.push_str("    push.s l_none\n");
    sep(s, &data(&own, 0));
    sep(s, &format!("{own}    tile_num\n"));
    sep(s, &data(&own, HIT_POINTS));
    sep(s, &team(&own));
    sep(s, &data(&format!("{own}    op {ATTACK_TARGET:#06x}\n"), 0));
    sep(s, &format!("{own}    critter_state\n"));
    sep(s, &data(&own, FLAGS));
    finish(s);
    let _ = write!(s, "    push.a {scan}\n    jmp\n{end}:\n");
    let _ = writeln!(s, "{}    op {LIST_END:#06x}\n{done}:", fetch(var::LIST));
}

/// The one epilogue: a placeholder result, then the frame unwound.
fn epilogue(s: &mut String) {
    s.push_str("    push.i 0\n    v_to_r\n    drop_frame\n    r_to_v\n    restore_base\n    ret\n");
}

/// The program's source text (the assembler format of [`crate::int`]).
pub fn look_source(spec: &LookSpec) -> Result<String, AsmError> {
    if let Some(bad) = spec.steps.iter().find(|g| g.len() > MAX_GROUP) {
        return Err(AsmError {
            line: 0,
            message: format!(
                "{} objects, globals and items in one look; at most {MAX_GROUP}",
                bad.len()
            ),
        });
    }
    let mut s = String::new();
    s.push_str("; test-story look\n");
    s.push_str(".procedure root body=start\n.procedure start\n");
    let _ = writeln!(s, ".procedure {PROCEDURE}");
    let _ = writeln!(s, ".procedure {BARTER_PROCEDURE}");
    let _ = writeln!(s, ".procedure {EXAMINE_PROCEDURE}");
    for (label, text) in [
        ("l_look", "look "),
        ("l_begin", " begin"),
        ("l_end", " end"),
        ("l_x", "x "),
        ("l_v", "v "),
        ("l_b", "b "),
        ("l_i", "i "),
        ("l_w", "w "),
        ("l_c", "c "),
        ("l_d", "d"),
        ("l_sp", " "),
        ("l_none", ""),
        ("l_data", "get_object_data"),
        ("l_slot", "critter_inven_obj2"),
    ] {
        let _ = writeln!(s, ".literal {label} \"{text}\"");
    }
    let ids: std::collections::BTreeSet<u32> = spec
        .steps
        .iter()
        .flat_map(|g| g.objects.iter().copied())
        .collect();
    for id in ids {
        let _ = writeln!(s, ".literal l_id_{id} \" {id} 1\"");
    }
    if spec.vitals || spec.fight {
        s.push_str(".literal l_p \"p \"\n");
    }
    if spec.fight {
        for (label, text) in [("l_h", "h "), ("l_f", "f "), ("l_g", "g"), ("l_s", "s")] {
            let _ = writeln!(s, ".literal {label} \"{text}\"");
        }
        let _ = writeln!(
            s,
            ".procedure {TURN_PROCEDURE}\n.procedure {ROLL_PROCEDURE}"
        );
    }
    s.push_str(".entry init\ninit:\n    global_area\n");
    for _ in 0..var::COUNT {
        s.push_str("    push.i 0\n");
    }
    if spec.fight {
        s.push_str("    push.i 0\n");
    }
    s.push_str("    push.i 0\n    critical_off\n    push.a start\n    jmp\n");
    s.push_str("start:\n    frame\n");
    epilogue(&mut s);
    // on_key: presses only, of the two keys.
    let _ = write!(s, "{PROCEDURE}:\n    frame\n");
    let arg = |k: i32| format!("    push.i {k}\n    mod_get_hook_arg\n");
    unless_eq(&mut s, &arg(0), 1, "done");
    unless_eq(&mut s, &arg(1), CUE_SCAN, "not_cue");
    let _ = write!(s, "{}    push.i 1\n    add\n", fetch(var::CUE));
    store(&mut s, var::CUE);
    s.push_str("    push.a done\n    jmp\nnot_cue:\n");
    unless_eq(&mut s, &arg(1), LOOK_SCAN, "done");
    let _ = write!(s, "{}    push.i 1\n    add\n", fetch(var::LOOKS));
    store(&mut s, var::LOOKS);
    begin(&mut s, "l_look");
    s.push_str("    push.s l_begin\n");
    sep(&mut s, "    mod_game_mode\n");
    sep(&mut s, &format!("    op {ACTIVE_HAND:#06x}\n"));
    sep(&mut s, "    game_ui_is_disabled\n");
    sep(&mut s, "    game_time\n");
    finish(&mut s);
    for (slot, _) in SLOTS {
        let none = format!("slot_{slot}_end");
        let item = format!(
            "    push.s l_slot\n    dude_obj\n    push.i {slot}\n    op {SFALL_FUNC2:#06x}\n"
        );
        unless_nonzero(&mut s, &item, &none);
        begin(&mut s, "l_w");
        s.push_str("    push.s l_none\n");
        sep(&mut s, &format!("    push.i {slot}\n"));
        sep(&mut s, &format!("{item}    obj_pid\n"));
        finish(&mut s);
        if spec.fight {
            begin(&mut s, "l_h");
            s.push_str("    push.s l_none\n");
            sep(&mut s, &format!("    push.i {slot}\n"));
            sep(&mut s, &data(&item, 0));
            sep(&mut s, &format!("{item}    op {AMMO_COUNT:#06x}\n"));
            finish(&mut s);
        }
        let _ = writeln!(s, "{none}:");
    }
    if spec.vitals || spec.fight {
        begin(&mut s, "l_p");
        s.push_str("    push.s l_none\n");
        sep(&mut s, &data("    dude_obj\n", HIT_POINTS));
        sep(
            &mut s,
            &format!("    dude_obj\n    push.i {STAT_MAX_HP}\n    get_critter_stat\n"),
        );
        sep(&mut s, "    dude_obj\n    critter_state\n");
        if spec.fight {
            sep(&mut s, &data("    dude_obj\n", ACTION_POINTS));
            sep(&mut s, &fetch(var::TURNS));
            sep(&mut s, "    cur_map_index\n");
            sep(&mut s, "    dude_obj\n    tile_num\n");
            sep(&mut s, &data("    dude_obj\n", ELEVATION));
            sep(&mut s, &team("    dude_obj\n"));
            sep(&mut s, &data("    dude_obj\n", 0));
        }
        finish(&mut s);
    }
    if spec.barter {
        // While the barter screen is open: its tables are gone after it.
        let bartering = format!("    mod_game_mode\n    push.i {}\n    band\n", mode::BARTER);
        unless_nonzero(&mut s, &bartering, "no_price");
        begin(&mut s, "l_b");
        s.push_str("    push.s l_none\n");
        sep(&mut s, &fetch(var::PRICE));
        sep(&mut s, &fetch(var::VALUE));
        finish(&mut s);
        s.push_str("no_price:\n");
    }
    for (k, group) in spec.steps.iter().enumerate() {
        // A fight without an item to heal with still looks for its people.
        if group.len() == 0 && !(spec.fight && group.critters) {
            continue;
        }
        let skip = format!("group_{k}_end");
        unless_eq(&mut s, &fetch(var::CUE), k as i32 + 1, &skip);
        for g in &group.globals {
            begin(&mut s, "l_v");
            s.push_str("    push.s l_none\n");
            sep(&mut s, &format!("    push.i {g}\n"));
            sep(&mut s, &format!("    push.i {g}\n    global_var\n"));
            finish(&mut s);
        }
        for pid in &group.items {
            begin(&mut s, "l_i");
            s.push_str("    push.s l_none\n");
            sep(&mut s, &format!("    push.i {pid}\n"));
            for offset in [PROTO_TYPE, PROTO_EXT] {
                sep(
                    &mut s,
                    &format!("    push.i {pid}\n    push.i {offset}\n    op {PROTO_DATA:#06x}\n"),
                );
            }
            finish(&mut s);
        }
        if !group.objects.is_empty() {
            objects(&mut s, k, group);
        }
        if spec.fight && group.critters {
            critters(&mut s, k);
        }
        s.push_str("    dude_obj\n");
        store(&mut s, var::OWNER);
        counts(&mut s, PLAYER, &group.items);
        if spec.barter && !group.items.is_empty() {
            let bartering = format!("    mod_game_mode\n    push.i {}\n    band\n", mode::BARTER);
            unless_nonzero(&mut s, &bartering, &skip);
            for (v, n) in [
                (var::MERCHANT, MERCHANT),
                (var::TABLE, MERCHANT_TABLE),
                (var::OFFER, PLAYER_TABLE),
            ] {
                s.push_str(&fetch(v));
                store(&mut s, var::OWNER);
                counts(&mut s, n, &group.items);
            }
        }
        let _ = writeln!(s, "{skip}:");
    }
    begin(&mut s, "l_look");
    s.push_str("    push.s l_end\n");
    finish(&mut s);
    s.push_str("done:\n");
    epilogue(&mut s);
    // on_turn: a turn begins (1) and it is the player's.
    if spec.fight {
        let _ = write!(s, "{TURN_PROCEDURE}:\n    frame\n");
        unless_eq(&mut s, &arg(0), 1, "no_turn");
        unless_nonzero(
            &mut s,
            &format!("{}    dude_obj\n    eq\n", arg(1)),
            "no_turn",
        );
        let _ = write!(s, "{}    push.i 1\n    add\n", fetch(var::TURNS));
        store(&mut s, var::TURNS);
        s.push_str("no_turn:\n");
        epilogue(&mut s);
        // on_roll: his own attack, once the dice have fallen.
        let _ = write!(s, "{ROLL_PROCEDURE}:\n    frame\n");
        unless_nonzero(
            &mut s,
            &format!("{}    dude_obj\n    eq\n", arg(1)),
            "no_roll",
        );
        s.push_str("    push.s l_s\n    push.s l_none\n");
        sep(&mut s, &data(&arg(2), 0));
        for k in [3, 4, 0] {
            sep(&mut s, &arg(k));
        }
        finish(&mut s);
        s.push_str("no_roll:\n");
        epilogue(&mut s);
    }
    // on_barter: the trade as the engine is about to price it.
    let _ = write!(s, "{BARTER_PROCEDURE}:\n    frame\n");
    for (k, v) in [
        (1, var::MERCHANT),
        (2, var::PRICE),
        (3, var::TABLE),
        (6, var::OFFER),
        (7, var::VALUE),
    ] {
        s.push_str(&arg(k));
        store(&mut s, v);
    }
    epilogue(&mut s);
    // on_examine: the item (type 0) whose text the engine is about to show.
    let _ = write!(s, "{EXAMINE_PROCEDURE}:\n    frame\n");
    let seen = arg(0);
    unless_nonzero(&mut s, &seen, "no_item");
    unless_eq(&mut s, &format!("{seen}    obj_type\n"), 0, "no_item");
    s.push_str("    push.s l_d\n    push.s l_none\n");
    sep(&mut s, &seen);
    sep(&mut s, &format!("{seen}    obj_pid\n"));
    sep(&mut s, &data(&seen, FLAGS));
    finish(&mut s);
    if spec.fight {
        s.push_str("    push.s l_g\n    push.s l_none\n");
        sep(&mut s, &seen);
        sep(
            &mut s,
            &format!("{seen}    obj_pid\n    push.i {PROTO_TYPE}\n    op {PROTO_DATA:#06x}\n"),
        );
        sep(&mut s, &format!("{seen}    op {AMMO_COUNT:#06x}\n"));
        finish(&mut s);
    }
    s.push_str("no_item:\n");
    epilogue(&mut s);
    Ok(s)
}

/// The program's bytes: Fallout 2's words with manifest scripting and the
/// engine's sfall mode.
pub fn look_program(spec: &LookSpec) -> Result<Vec<u8>, AsmError> {
    assemble(
        &look_source(spec)?,
        &Words::FALLOUT2
            .with_mods(true)
            .with_enhanced(true)
            .with_sfall(true),
    )
}

/// An item the player examined.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Examined {
    /// The engine's handle of the inventory entry.
    pub object: i64,
    pub pid: u32,
    pub flags: i32,
    /// Whether it is a weapon, and the rounds in it: only with
    /// [`LookSpec::fight`].
    pub weapon: bool,
    pub rounds: i32,
}

impl Examined {
    /// Whether the item is in a hand or worn.
    pub fn equipped(&self) -> bool {
        self.flags & (LEFT_HAND | RIGHT_HAND | WORN) != 0
    }
}

/// What an item's prototype says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ItemKind {
    /// [`TYPE_ARMOUR`] and the like.
    pub kind: i32,
    pub extended: i32,
}

/// A placed object of the cued step.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LookObject {
    pub pid: i32,
    pub locked: bool,
    pub open: bool,
    /// `obj_type`: 0 an item, 1 a critter, 2 scenery.
    pub kind: i32,
    /// `critter_state`: bit 0 dead, bit 1 prone (1 for no critter).
    pub state: i32,
}

/// One look.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Look {
    pub number: u32,
    pub mode: i32,
    /// The active hand: 0 the left (item 1), 1 the right (item 2).
    pub hand: i32,
    /// A script disabled the interface (`game_ui_disable`): no key or button
    /// of the game does anything.
    pub disabled: bool,
    /// `game_time`: the world's clock in ticks.
    pub time: i64,
    /// The barter screen's asking price and the value of the offer.
    pub price: Option<(i32, i32)>,
    pub objects: BTreeMap<u32, LookObject>,
    pub globals: BTreeMap<u32, i32>,
    /// By PID.
    pub kinds: BTreeMap<u32, ItemKind>,
    /// By list and PID.
    pub counts: BTreeMap<(u32, u32), i32>,
    /// The PID in each filled slot of the player, by the slot's flag.
    pub slots: BTreeMap<i32, u32>,
    /// The item examined since the last look (the last one).
    pub examined: Option<Examined>,
    /// The player's points: only with [`LookSpec::vitals`] or
    /// [`LookSpec::fight`].
    pub vitals: Option<Vitals>,
    /// Where he stands and who he is, read with it.
    pub place: Place,
    /// The object id and the rounds of what each filled slot holds, by the
    /// slot's flag.
    pub held: BTreeMap<i32, (u32, i32)>,
    pub critters: Vec<Critter>,
    /// His shots and blows since the last look.
    pub shots: Vec<Shot>,
}

/// Where the player stands, and his team and object id.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Place {
    pub map: i32,
    pub hex: i32,
    pub elevation: i32,
    pub team: i32,
    pub id: u32,
}

/// A critter on the player's elevation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Critter {
    pub id: u32,
    pub hex: i32,
    pub hit_points: i32,
    pub team: i32,
    /// The object id of the one it fights, or 0.
    pub opponent: u32,
    pub dead: bool,
    pub hidden: bool,
}

/// An attack of the player's, as the dice fell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Shot {
    /// The target's object id.
    pub target: u32,
    /// 3 (the torso) or 8 when no part was called.
    pub part: i32,
    /// Percent.
    pub chance: i32,
    pub hit: bool,
}

/// The player's points: the hit points left and the most he can have; the
/// rest only with [`LookSpec::fight`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Vitals {
    pub hit_points: i32,
    pub most: i32,
    /// His crippled limbs ([`crate::probe::LIMBS`] bits).
    pub limbs: i32,
    pub action_points: i32,
    /// His turns of a fight since the program began.
    pub turns: i32,
}

impl Look {
    /// How many of `pid`, an item of the step, a list holds.
    pub fn count(&self, list: u32, pid: u32) -> i32 {
        self.counts.get(&(list, pid)).copied().unwrap_or(0)
    }
    /// Whether an item is in the slot of `flag`.
    pub fn in_slot(&self, flag: i32, pid: u32) -> bool {
        self.slots.get(&flag) == Some(&pid)
    }
    /// How many of the player's slots hold `pid`.
    pub fn equipped(&self, pid: u32) -> i32 {
        self.slots.values().filter(|p| **p == pid).count() as i32
    }
    pub fn kind(&self, pid: u32) -> ItemKind {
        self.kinds.get(&pid).copied().unwrap_or(ItemKind {
            kind: -1,
            extended: 0,
        })
    }
}

/// Reads a run's look lines (the text after the layer id and `: `), one at a
/// time; a finished look comes back at its `end` line.
#[derive(Debug, Default)]
pub struct LookReader {
    current: Option<Look>,
    examined: Option<Examined>,
    shots: Vec<Shot>,
}

impl LookReader {
    pub fn line(&mut self, text: &str) -> Option<Look> {
        let words: Vec<&str> = text.split_whitespace().collect();
        let int = |k: usize| words.get(k)?.parse::<i64>().ok();
        let i = |k: usize| int(k).and_then(|v| i32::try_from(v).ok());
        let u = |k: usize| int(k).and_then(|v| u32::try_from(v).ok());
        if words.first() == Some(&"d") && words.len() == 4 {
            self.examined = Some(Examined {
                object: int(1)?,
                pid: u(2)?,
                flags: i(3)?,
                ..Examined::default()
            });
            return None;
        }
        if words.first() == Some(&"g") && words.len() == 4 {
            let item = self.examined.as_mut()?;
            if int(1)? == item.object {
                (item.weapon, item.rounds) = (i(2)? == TYPE_WEAPON, i(3)?);
            }
            return None;
        }
        if words.first() == Some(&"s") && words.len() == 5 {
            self.shots.push(Shot {
                target: u(1)?,
                part: i(2)?,
                chance: i(3)?,
                // 0 a critical miss, 1 a miss, 2 a hit, 3 a critical one.
                hit: i(4)? >= 2,
            });
            return None;
        }
        let number = u(1)?;
        if words.first() == Some(&"look") && words.get(2) == Some(&"begin") {
            self.current = Some(Look {
                number,
                mode: i(3)?,
                hand: i(4)?,
                disabled: i(5)? != 0,
                time: int(6).unwrap_or(0),
                examined: self.examined.take(),
                shots: std::mem::take(&mut self.shots),
                ..Look::default()
            });
            return None;
        }
        let look = self.current.as_mut().filter(|l| l.number == number)?;
        match (words[0], words.len()) {
            ("look", 3) if words[2] == "end" => return self.current.take(),
            ("x", 9) => {
                look.objects.insert(
                    u(2)?,
                    LookObject {
                        pid: i(4)?,
                        locked: i(5)? != 0,
                        open: i(6)? != 0,
                        kind: i(7)?,
                        state: i(8)?,
                    },
                );
            }
            ("v", 4) => {
                look.globals.insert(u(2)?, i(3)?);
            }
            ("p", 5) => {
                look.vitals = Some(Vitals {
                    hit_points: i(2)?,
                    most: i(3)?,
                    limbs: crate::probe::limb_bits(i(4)?),
                    ..Vitals::default()
                });
            }
            ("p", 12) => {
                look.vitals = Some(Vitals {
                    hit_points: i(2)?,
                    most: i(3)?,
                    limbs: crate::probe::limb_bits(i(4)?),
                    action_points: i(5)?,
                    turns: i(6)?,
                });
                look.place = Place {
                    map: i(7)?,
                    hex: i(8)?,
                    elevation: i(9)?,
                    team: i(10)?,
                    id: u(11)?,
                };
            }
            ("h", 5) => {
                let slot = u(2)?;
                if let Some((_, flag)) = SLOTS.iter().find(|(s, _)| *s == slot) {
                    look.held.insert(*flag, (u(3)?, i(4)?));
                }
            }
            ("f", 9) => {
                let (state, flags) = (i(7)?, i(8)?);
                look.critters.push(Critter {
                    id: u(2)?,
                    hex: i(3)?,
                    hit_points: i(4)?,
                    team: i(5)?,
                    opponent: u(6)?,
                    dead: state & 1 != 0,
                    hidden: flags & 1 != 0,
                });
            }
            ("b", 4) => look.price = Some((i(2)?, i(3)?)),
            ("i", 5) => {
                look.kinds.insert(
                    u(2)?,
                    ItemKind {
                        kind: i(3)?,
                        extended: i(4)?,
                    },
                );
            }
            ("w", 4) => {
                let slot = u(2)?;
                if let Some((_, flag)) = SLOTS.iter().find(|(s, _)| *s == slot) {
                    look.slots.insert(*flag, u(3)?);
                }
            }
            ("c", 5) => {
                look.counts.insert((u(2)?, u(3)?), i(4)?);
            }
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_assembles_only_with_the_sfall_words() {
        let spec = LookSpec {
            steps: vec![
                LookGroup {
                    objects: vec![1_048_577, 7],
                    globals: vec![12_086],
                    items: vec![41],
                    ..LookGroup::default()
                },
                LookGroup::default(),
                LookGroup {
                    objects: vec![7],
                    ..LookGroup::default()
                },
            ],
            barter: true,
            vitals: true,
            fight: false,
        };
        let source = look_source(&spec).unwrap();
        let bytes = look_program(&spec).unwrap();
        assert_eq!(bytes, look_program(&spec).unwrap());
        assert_eq!(source.matches("op 0x820d").count(), 2, "one pass a group");
        assert!(source.contains("push.i 12086\n    global_var"));
        assert!(
            assemble(
                &source,
                &Words::FALLOUT2.with_mods(true).with_enhanced(true)
            )
            .is_err(),
            "active_hand is one of sfall's words"
        );
        // Without a barter step no table is read, and without a fight that
        // heals no points.
        let plain = look_source(&LookSpec::default()).unwrap();
        assert!(!plain.contains("no_price"));
        assert!(!plain.contains("l_p ") && !plain.contains("get_critter_stat"));
        assert!(!plain.contains("on_roll") && !plain.contains("op 0x8219"));
        // Nor who stands around, though a group should ask.
        let fight = LookGroup {
            items: vec![41],
            critters: true,
            ..LookGroup::default()
        };
        let mut spec = LookSpec {
            steps: vec![fight],
            ..LookSpec::default()
        };
        assert!(!look_source(&spec).unwrap().contains("op 0x8249"));
        // The hit points left come from the object: no stat gives them. To
        // ask for them alone joins no hook of a fight.
        spec.vitals = true;
        let source = look_source(&spec).unwrap();
        assert!(source.contains("push.i 88\n") && !source.contains("push.i 35\n"));
        for of_a_fight in ["on_roll", "on_turn", "op 0x8249", "op 0x8219", "l_h"] {
            assert!(!source.contains(of_a_fight), "{of_a_fight}");
        }
        spec.fight = true;
        let source = look_source(&spec).unwrap();
        assert!(source.contains("on_turn:") && source.contains("op 0x8249"));
        assert_eq!(source.matches("push.s l_p").count(), 1);
        assert!(look_program(&spec).is_ok());
        assert!(look_program(&LookSpec::default()).is_ok());
    }

    #[test]
    fn a_fight_that_names_no_item_still_reads_the_people() {
        let people = |critters, fight| {
            let spec = LookSpec {
                steps: vec![LookGroup {
                    critters,
                    ..LookGroup::default()
                }],
                barter: false,
                vitals: fight,
                fight,
            };
            look_program(&spec).expect("a program");
            look_source(&spec).unwrap().contains("critters_0:")
        };
        assert!(people(true, true));
        assert!(!people(false, true) && !people(true, false));
    }

    #[test]
    fn a_group_is_bounded() {
        let spec = LookSpec {
            steps: vec![LookGroup {
                objects: (0..MAX_GROUP as u32).collect(),
                globals: vec![1],
                items: Vec::new(),
                critters: true,
            }],
            barter: false,
            vitals: false,
            fight: false,
        };
        assert!(look_program(&spec).is_err());
    }

    #[test]
    fn look_lines_read_back() {
        let mut reader = LookReader::default();
        for line in [
            "c 1 0 41 5",
            "d 77 890 0",
            "d 78 41 67108864",
            "g 78 3 5",
            "g 77 3 9",
            "s 77 8 45 2",
            "s 77 8 41 1",
            "look 2 begin 65538 1 1 302400",
            "v 2 12086 1",
            "x 2 1048577 1 700 1 0 0 1",
            "b 2 120 40",
            "p 2 12 41 6 7 3 151 20100 1 0 18000",
            "h 2 1 900 5",
            "f 2 77 20104 30 44 18000 0 0",
            "f 2 78 20105 0 44 0 1 1",
            "i 2 41 5 2048",
            "w 2 0 890",
            "w 2 1 41",
            "w 2 2 41",
            "c 2 0 41 250",
            "c 2 10 40 3",
            "something else",
        ] {
            assert_eq!(reader.line(line), None, "{line}");
        }
        let look = reader.line("look 2 end").unwrap();
        assert_eq!((look.number, look.hand, look.disabled), (2, 1, true));
        assert!(look.mode & mode::LOOT != 0);
        assert_eq!(look.time, 302_400);
        assert_eq!(look.price, Some((120, 40)));
        let vitals = look.vitals.unwrap();
        assert_eq!((vitals.hit_points, vitals.most, vitals.limbs), (12, 41, 4));
        assert_eq!(look.globals[&12_086], 1);
        assert!(look.objects[&1_048_577].locked);
        assert!(!look.objects[&1_048_577].open);
        let seen = look.examined.unwrap();
        assert_eq!((seen.object, seen.pid), (78, 41), "the last one");
        assert!(seen.equipped());
        assert!(seen.weapon && seen.rounds == 5, "its own line only");
        assert_eq!(look.vitals.unwrap().turns, 3);
        assert_eq!((look.place.hex, look.place.id), (20_100, 18_000));
        assert_eq!(look.held[&RIGHT_HAND], (900, 5));
        let [enemy, body] = look.critters[..] else {
            panic!("{:?}", look.critters);
        };
        assert!((enemy.opponent, enemy.dead, enemy.hidden) == (18_000, false, false));
        assert!(body.dead && body.hidden);
        assert_eq!(
            look.shots
                .iter()
                .map(|s| (s.chance, s.hit))
                .collect::<Vec<_>>(),
            [(45, true), (41, false)]
        );
        // The short form, of a program that asks for the hit points alone.
        assert_eq!(reader.line("p 3 27 51"), None);
        assert!(look.in_slot(WORN, 890) && !look.in_slot(WORN, 41));
        assert_eq!((look.equipped(41), look.equipped(7)), (2, 0));
        assert_eq!(
            look.kind(41),
            ItemKind {
                kind: 5,
                extended: EXT_USE
            }
        );
        assert_eq!(look.kind(42).kind, -1);
        assert_eq!(look.count(PLAYER, 41), 250);
        assert_eq!(look.count(OBJECTS, 40), 3);
        assert_eq!(look.count(MERCHANT, 40), 0);
        assert_eq!(reader.line("look 2 end"), None);
        reader.line("look 3 begin 0 0 0");
        assert_eq!(reader.line("look 3 end").unwrap().examined, None);
    }
}
