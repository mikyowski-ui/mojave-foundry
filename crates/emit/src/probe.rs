//! The state probe of a scripted test run (`mojave-convert test-story`): a
//! manifest-scripting program (SPEC-024a) on the key-press hook that, on
//! each press of [`PROBE_KEY`], first applies that press's group of skill
//! settings (each skill below its value raised to it) and marks that
//! press's world map areas known, then writes what a
//! test asserts on to the mod log, one line
//! per value:
//!
//! ```text
//! probe <n> begin
//! set <n> <skill> <value before> <value after>
//! map <n> <map number> <elevation> <hex>
//! g <n> <global index> <value>
//! p <n> <item PID> <count carried>
//! s <n> <skill> <value>
//! a <n> <area> <known: 0 or 1>
//! w <n> <area of the current map>
//! o <n> <object id> <found: 0 or 1> <PID> <flags> <elevation> <hex>
//! eq <n> <item PID> <on: 0 or 1> <slot before> <slot after>
//! e <n> <item PID> <slot>
//! k <n> <object id> <found: 0 or 1>
//! probe <n> end
//! ```
//!
//! `n` counts the presses from 1. The engine sends every mod log line to
//! its debug log (`RUST_LOG=vault_debug=debug`), prefixed with the layer's
//! id. The program reads only the player, the campaign globals, the world
//! map's areas and the placed objects it is asked about, and changes
//! nothing but the skills it is told to set and the areas it is told to
//! mark known; it hands the key on unchanged.
//!
//! An area's known state is `metarule(17, area)` (what `mark_area_known`
//! sets: known at all), the current map's area `metarule3(111, ...)`. An
//! object is looked up by its map object id among the world's placed
//! objects (sfall's `list_begin(9)` / `list_next` / `list_end`, the id and
//! fields through `get_object_data`: id at 0x00, hex 0x04, flags 0x24,
//! elevation 0x28, PID 0x64): only a program with objects to read uses
//! those words, and it needs the engine's sfall mode (`--sfall`), whose
//! word set holds them ([`ProbeSpec::needs_sfall`]). The world holds the
//! current map's objects only, so an object found is on the player's map.
//!
//! An item's **slot** is where the player has it: 0 worn (armour), 1 or 2
//! the hand `critter_inven_obj(dude_obj, 1 or 2)` gives (the engine gives
//! the player's active hand only), -1 neither, by the item's PID
//! (`obj_pid`). A press that **puts an item on** takes the carried object
//! of its PID (`obj_carrying_pid_obj`) and has the player wield it
//! (`wield_obj_critter`: armour is worn, anything else goes to the active
//! hand), unless it is on already; one that **takes it off** empties the
//! item's slot with sfall's `unwield_slot` (the item stays carried, art and
//! stats repaired as `inven_unwield` does), so it needs the engine's sfall
//! mode too. Both are what a script can do, and both run the engine's
//! `HOOK_INVENWIELD` as a script's wield does.
//!
//! A press that **kills** looks each object id it is given up among the
//! world's placed objects as a read does and has it die at once
//! (`kill_critter(obj, 0)`, what a script's kill does), before it reads,
//! then writes `k <n> <id> <found>`: a test's stand-in for a fight the
//! converted layer cannot yet stage (creatures with no rigged art). It needs
//! the engine's sfall mode, as every object lookup does.

use std::fmt::Write as _;

use crate::int::{AsmError, Words, assemble};

/// The physical key a test presses for a probe (its DirectX scan code is
/// [`PROBE_SCAN`]): F8, which no game action takes.
pub const PROBE_KEY: &str = "F8";
/// F8's scan code, as the key-press hook gets it.
pub const PROBE_SCAN: i32 = 66;
/// The procedure the manifest's `[[hooks]]` row names.
pub const PROCEDURE: &str = "on_key";
/// The hook point it joins.
pub const HOOK_POINT: &str = "HOOK_KEYPRESS";
/// The most values one probe may read (a bound on the program's size).
pub const MAX_VALUES: usize = 4096;
/// The object flag the engine's `set_obj_visibility` sets on a hidden
/// object, which neither the renderer nor the pointer's pick takes.
pub const FLAG_HIDDEN: i32 = 0x01;
/// sfall's `list_begin`, `list_next` and `list_end` (one operand each).
const LIST_BEGIN: u16 = 0x820d;
const LIST_NEXT: u16 = 0x820e;
const LIST_END: u16 = 0x820f;
/// sfall's `sfall_func2` (a function name and two operands).
const SFALL_FUNC2: u16 = 0x8278;
/// The slot an item the player neither wears nor holds reads as.
pub const NO_SLOT: i32 = -1;
/// `list_begin`'s type for every placed object.
const LIST_ALL: i32 = 9;
/// `get_object_data` offsets.
const DATA_ID: i32 = 0x00;
const DATA_HEX: i32 = 0x04;
const DATA_FLAGS: i32 = 0x24;
const DATA_ELEVATION: i32 = 0x28;
const DATA_PID: i32 = 0x64;
/// `metarule` rule 17: whether an area is known.
const RULE_AREA_KNOWN: i32 = 17;
/// `metarule3` sub-function 111: the current map's area.
const SUB_CURRENT_AREA: i32 = 111;

/// One skill to raise before a probe reads: a skill below `value` is
/// raised to it; one at or above it is left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillSet {
    /// The Fallout 2 skill number, 0 to 17.
    pub skill: u32,
    /// The skill value wanted.
    pub value: i32,
}

/// One item to put on or take off before a probe reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EquipSet {
    /// The item's PID; the player must carry one.
    pub pid: u32,
    /// Put on (`true`) or take off.
    pub on: bool,
}

/// What every probe reads, and the skill settings per press.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProbeSpec {
    /// Campaign global indices.
    pub globals: Vec<u32>,
    /// Item PIDs counted in the player's inventory.
    pub items: Vec<u32>,
    /// Skill numbers read.
    pub skills: Vec<u32>,
    /// Per press (the first press is index 0), the skills set before it
    /// reads; presses past the list set nothing.
    pub sets: Vec<Vec<SkillSet>>,
    /// World map area numbers whose known state every press reads.
    pub areas: Vec<u32>,
    /// Every press also reads the current map's area.
    pub current_area: bool,
    /// Per press (the first press is index 0), the map object ids that
    /// press looks up; presses past the list look up nothing.
    pub objects: Vec<Vec<u32>>,
    /// Per press (the first press is index 0), the world map areas that
    /// press marks known before it reads (`mark_area_known(0, area, 1)`,
    /// as a `ShowMap` does); presses past the list mark nothing.
    pub marks: Vec<Vec<u32>>,
    /// Item PIDs whose slot every press reads (`e` lines).
    pub equipped: Vec<u32>,
    /// Per press (the first press is index 0), the items that press puts
    /// on or takes off after its skills and areas and before it reads;
    /// presses past the list change nothing.
    pub equips: Vec<Vec<EquipSet>>,
    /// Per press (the first press is index 0), the map object ids that
    /// press kills after its items and before it reads (`k` lines);
    /// presses past the list kill nothing.
    pub kills: Vec<Vec<u32>>,
}

impl ProbeSpec {
    /// Whether the program uses sfall's words (it looks up objects or
    /// takes an item off), so that it loads only under the engine's sfall
    /// mode.
    pub fn needs_sfall(&self) -> bool {
        self.objects.iter().any(|group| !group.is_empty())
            || self.kills.iter().any(|group| !group.is_empty())
            || self.equips.iter().flatten().any(|e| !e.on)
    }
    /// Whether the program needs its two scratch variables (1 and 2).
    fn scratch(&self) -> bool {
        self.needs_sfall()
            || !self.equipped.is_empty()
            || self.equips.iter().any(|group| !group.is_empty())
    }
}

/// The program's source text (the assembler format of [`crate::int`]).
pub fn probe_source(spec: &ProbeSpec) -> Result<String, AsmError> {
    let values = spec.globals.len()
        + spec.items.len()
        + spec.skills.len()
        + spec.areas.len()
        + spec.sets.iter().map(Vec::len).sum::<usize>()
        + spec.objects.iter().map(Vec::len).sum::<usize>()
        + spec.marks.iter().map(Vec::len).sum::<usize>()
        + spec.equipped.len()
        + spec.equips.iter().map(Vec::len).sum::<usize>()
        + spec.kills.iter().map(Vec::len).sum::<usize>();
    if values > MAX_VALUES {
        return Err(AsmError {
            line: 0,
            message: format!("{values} probe values; at most {MAX_VALUES}"),
        });
    }
    if let Some(bad) = spec
        .skills
        .iter()
        .copied()
        .chain(spec.sets.iter().flatten().map(|s| s.skill))
        .find(|s| *s > 17)
    {
        return Err(AsmError {
            line: 0,
            message: format!("skill {bad} is not a Fallout 2 skill (0 to 17)"),
        });
    }
    let mut s = String::new();
    let _ = writeln!(s, "; test-story state probe");
    let _ = writeln!(s, ".procedure root body=start");
    let _ = writeln!(s, ".procedure start");
    let _ = writeln!(s, ".procedure {PROCEDURE}");
    for (label, text) in [
        ("l_probe", "probe "),
        ("l_begin", " begin"),
        ("l_end", " end"),
        ("l_map", "map "),
        ("l_g", "g "),
        ("l_p", "p "),
        ("l_s", "s "),
        ("l_set", "set "),
        ("l_sp", " "),
    ] {
        let _ = writeln!(s, ".literal {label} \"{text}\"");
    }
    let sfall = spec.needs_sfall();
    if !spec.areas.is_empty() {
        let _ = writeln!(s, ".literal l_a \"a \"");
    }
    if spec.current_area {
        let _ = writeln!(s, ".literal l_w \"w \"");
    }
    let scratch = spec.scratch();
    if !spec.equipped.is_empty() {
        let _ = writeln!(s, ".literal l_e \"e \"");
    }
    if spec.equips.iter().any(|group| !group.is_empty()) {
        let _ = writeln!(s, ".literal l_eq \"eq \"");
    }
    if spec.equips.iter().flatten().any(|e| !e.on) {
        let _ = writeln!(s, ".literal l_unwield \"unwield_slot\"");
    }
    if sfall {
        let _ = writeln!(s, ".literal l_o \"o \"");
        let _ = writeln!(s, ".literal l_missing \" 0 0 0 -1 -1\"");
        let _ = writeln!(s, ".literal l_found \" 1\"");
        let _ = writeln!(s, ".literal l_data \"get_object_data\"");
    }
    if spec.kills.iter().any(|group| !group.is_empty()) {
        let _ = writeln!(s, ".literal l_k \"k \"");
        let _ = writeln!(s, ".literal l_k0 \" 0\"");
    }
    // Static " <key> " literals so `value_line` associates right-to-left:
    // `("g " + n) + (" <key> " + val)` interns `" <key> <val>"` once across
    // all probes instead of interning three unique `(n, key)` strings per
    // press against the VM's 8 MiB dynamic string storage cap.
    let key_literals: std::collections::BTreeSet<u32> = spec
        .globals
        .iter()
        .chain(&spec.items)
        .chain(&spec.skills)
        .chain(&spec.areas)
        .copied()
        .collect();
    for key in key_literals {
        let _ = writeln!(s, ".literal l_k_{key} \" {key} \"");
    }
    let _ = writeln!(s, ".entry init");
    let _ = writeln!(s, "init:");
    let _ = writeln!(s, "    global_area");
    // Program variable 0: presses so far; with objects or items to read
    // or change, 1: the object list or an item's slot, 2: the object at
    // hand.
    let _ = writeln!(s, "    push.i 0");
    if scratch {
        let _ = writeln!(s, "    push.i 0");
        let _ = writeln!(s, "    push.i 0");
    }
    let _ = writeln!(s, "    push.i 0");
    let _ = writeln!(s, "    critical_off");
    let _ = writeln!(s, "    push.a start");
    let _ = writeln!(s, "    jmp");
    // start: nothing to do.
    let _ = writeln!(s, "start:");
    let _ = writeln!(s, "    frame");
    epilogue(&mut s);
    // on_key: the hook's arguments (pressed, scan code, virtual key) are
    // read with mod_get_hook_arg.
    let _ = writeln!(s, "{PROCEDURE}:");
    let _ = writeln!(s, "    frame");
    // Only a press of the probe key.
    let _ = writeln!(s, "    push.a done");
    let _ = writeln!(s, "    push.i 0");
    let _ = writeln!(s, "    mod_get_hook_arg");
    let _ = writeln!(s, "    push.i 1");
    let _ = writeln!(s, "    eq");
    let _ = writeln!(s, "    push.i 1");
    let _ = writeln!(s, "    mod_get_hook_arg");
    let _ = writeln!(s, "    push.i {PROBE_SCAN}");
    let _ = writeln!(s, "    eq");
    let _ = writeln!(s, "    and");
    let _ = writeln!(s, "    bz");
    // presses += 1
    let _ = writeln!(s, "    push.i 0");
    let _ = writeln!(s, "    fetch_global");
    let _ = writeln!(s, "    push.i 1");
    let _ = writeln!(s, "    add");
    let _ = writeln!(s, "    push.i 0");
    let _ = writeln!(s, "    store_global");
    // "probe <n> begin"
    log_line(&mut s, &["l_probe"], &["n"], Some("l_begin"));
    // The skill settings of this press.
    for (k, group) in spec.sets.iter().enumerate() {
        if group.is_empty() {
            continue;
        }
        let skip = format!("skip_set_{k}");
        let _ = writeln!(s, "    push.a {skip}");
        let _ = writeln!(s, "    push.i 0");
        let _ = writeln!(s, "    fetch_global");
        let _ = writeln!(s, "    push.i {}", k + 1);
        let _ = writeln!(s, "    eq");
        let _ = writeln!(s, "    bz");
        for (j, set) in group.iter().enumerate() {
            // set <n> <skill> <before> <after>, with the change between.
            let _ = writeln!(s, "    push.s l_set");
            push_n(&mut s);
            let _ = writeln!(s, "    add");
            sep_int(&mut s, &format!("    push.i {}", set.skill));
            sep_int(&mut s, &skill_of(set.skill));
            // Only a skill below the value is raised (critter_mod_skill
            // does not lower one): critter_mod_skill(dude, skill, value -
            // has_skill(dude, skill)).
            let kept = format!("kept_{k}_{j}");
            let _ = writeln!(s, "    push.a {kept}");
            let _ = writeln!(s, "{}", skill_of(set.skill));
            let _ = writeln!(s, "    push.i {}", set.value);
            let _ = writeln!(s, "    lt");
            let _ = writeln!(s, "    bz");
            let _ = writeln!(s, "    dude_obj");
            let _ = writeln!(s, "    push.i {}", set.skill);
            let _ = writeln!(s, "    push.i {}", set.value);
            let _ = writeln!(s, "{}", skill_of(set.skill));
            let _ = writeln!(s, "    sub");
            let _ = writeln!(s, "    critter_mod_skill");
            let _ = writeln!(s, "    pop");
            let _ = writeln!(s, "{kept}:");
            sep_int(&mut s, &skill_of(set.skill));
            let _ = writeln!(s, "    mod_log");
        }
        let _ = writeln!(s, "{skip}:");
    }
    // The areas this press marks known.
    for (k, group) in spec.marks.iter().enumerate() {
        if group.is_empty() {
            continue;
        }
        let skip = format!("skip_mark_{k}");
        let _ = writeln!(s, "    push.a {skip}");
        push_n(&mut s);
        let _ = writeln!(s, "    push.i {}", k + 1);
        let _ = writeln!(s, "    eq");
        let _ = writeln!(s, "    bz");
        for area in group {
            let _ = writeln!(s, "    push.i 0");
            let _ = writeln!(s, "    push.i {area}");
            let _ = writeln!(s, "    push.i 1");
            let _ = writeln!(s, "    mark_area_known");
        }
        let _ = writeln!(s, "{skip}:");
    }
    // The items this press puts on or takes off.
    for (k, group) in spec.equips.iter().enumerate() {
        if group.is_empty() {
            continue;
        }
        let skip = format!("skip_eq_{k}");
        let _ = writeln!(s, "    push.a {skip}");
        push_n(&mut s);
        let _ = writeln!(s, "    push.i {}", k + 1);
        let _ = writeln!(s, "    eq");
        let _ = writeln!(s, "    bz");
        for (j, e) in group.iter().enumerate() {
            equip(&mut s, &format!("{k}_{j}"), *e);
        }
        let _ = writeln!(s, "{skip}:");
    }
    // The objects this press kills.
    for (k, group) in spec.kills.iter().enumerate() {
        if group.is_empty() {
            continue;
        }
        let skip = format!("skip_kill_{k}");
        let _ = writeln!(s, "    push.a {skip}");
        push_n(&mut s);
        let _ = writeln!(s, "    push.i {}", k + 1);
        let _ = writeln!(s, "    eq");
        let _ = writeln!(s, "    bz");
        for (j, id) in group.iter().enumerate() {
            kill(&mut s, &format!("{k}_{j}"), *id);
        }
        let _ = writeln!(s, "{skip}:");
    }
    // map <n> <map> <elevation> <hex>
    let _ = writeln!(s, "    push.s l_map");
    push_n(&mut s);
    let _ = writeln!(s, "    add");
    sep_int(&mut s, "    cur_map_index");
    sep_int(&mut s, "    dude_obj\n    elevation");
    sep_int(&mut s, "    dude_obj\n    tile_num");
    let _ = writeln!(s, "    mod_log");
    for g in &spec.globals {
        value_line(
            &mut s,
            "l_g",
            *g,
            &format!("    push.i {g}\n    global_var"),
        );
    }
    for pid in &spec.items {
        value_line(
            &mut s,
            "l_p",
            *pid,
            &format!("    dude_obj\n    push.i {pid}\n    obj_is_carrying_obj_pid"),
        );
    }
    for skill in &spec.skills {
        value_line(&mut s, "l_s", *skill, &skill_of(*skill));
    }
    for area in &spec.areas {
        value_line(
            &mut s,
            "l_a",
            *area,
            &format!("    push.i {RULE_AREA_KNOWN}\n    push.i {area}\n    metarule"),
        );
    }
    if spec.current_area {
        // w <n> <area>
        let _ = writeln!(s, "    push.s l_w");
        push_n(&mut s);
        let _ = writeln!(s, "    add");
        sep_int(
            &mut s,
            &format!(
                "    push.i {SUB_CURRENT_AREA}\n    push.i 0\n    push.i 0\n    push.i 0\n    metarule3"
            ),
        );
        let _ = writeln!(s, "    mod_log");
    }
    for (j, pid) in spec.equipped.iter().enumerate() {
        // e <n> <pid> <slot>
        let _ = writeln!(s, "    push.s l_e");
        push_n(&mut s);
        let _ = writeln!(s, "    add");
        sep_int(&mut s, &format!("    push.i {pid}"));
        slot_of(&mut s, &format!("rd_{j}"), *pid);
        sep_int(&mut s, "    push.i 1\n    fetch_global");
        let _ = writeln!(s, "    mod_log");
    }
    for (k, group) in spec.objects.iter().enumerate() {
        if group.is_empty() {
            continue;
        }
        let skip = format!("skip_obj_{k}");
        let _ = writeln!(s, "    push.a {skip}");
        push_n(&mut s);
        let _ = writeln!(s, "    push.i {}", k + 1);
        let _ = writeln!(s, "    eq");
        let _ = writeln!(s, "    bz");
        for (j, id) in group.iter().enumerate() {
            object_lookup(&mut s, &format!("{k}_{j}"), *id);
        }
        let _ = writeln!(s, "{skip}:");
    }
    log_line(&mut s, &["l_probe"], &["n"], Some("l_end"));
    let _ = writeln!(s, "done:");
    epilogue(&mut s);
    Ok(s)
}

/// Program variable 1 := the slot of the player's item of PID `pid` (0
/// worn, 1 or 2 the hand `critter_inven_obj` gives, [`NO_SLOT`] neither);
/// program variable 2 is used on the way. Leaves the stack as it found it.
fn slot_of(s: &mut String, tag: &str, pid: u32) {
    let done = format!("slot_{tag}_done");
    let _ = writeln!(s, "    push.i {NO_SLOT}");
    let _ = writeln!(s, "    push.i 1");
    let _ = writeln!(s, "    store_global");
    for slot in 0..=2 {
        let next = format!("slot_{tag}_{slot}");
        // The object in the slot (0: none).
        let _ = writeln!(s, "    push.a {next}");
        let _ = writeln!(s, "    dude_obj");
        let _ = writeln!(s, "    push.i {slot}");
        let _ = writeln!(s, "    critter_inven_obj");
        let _ = writeln!(s, "    push.i 2");
        let _ = writeln!(s, "    store_global");
        let _ = writeln!(s, "    push.i 2");
        let _ = writeln!(s, "    fetch_global");
        let _ = writeln!(s, "    push.i 0");
        let _ = writeln!(s, "    ne");
        let _ = writeln!(s, "    bz");
        // Of the item's PID.
        let _ = writeln!(s, "    push.a {next}");
        let _ = writeln!(s, "    push.i 2");
        let _ = writeln!(s, "    fetch_global");
        let _ = writeln!(s, "    obj_pid");
        let _ = writeln!(s, "    push.i {pid}");
        let _ = writeln!(s, "    eq");
        let _ = writeln!(s, "    bz");
        let _ = writeln!(s, "    push.i {slot}");
        let _ = writeln!(s, "    push.i 1");
        let _ = writeln!(s, "    store_global");
        let _ = writeln!(s, "    push.a {done}");
        let _ = writeln!(s, "    jmp");
        let _ = writeln!(s, "{next}:");
    }
    let _ = writeln!(s, "{done}:");
}

/// One item put on or taken off, and its line
/// `eq <n> <pid> <on> <slot before> <slot after>`.
fn equip(s: &mut String, tag: &str, e: EquipSet) {
    let skip = format!("eq_skip_{tag}");
    let _ = writeln!(s, "    push.s l_eq");
    push_n(s);
    let _ = writeln!(s, "    add");
    sep_int(s, &format!("    push.i {}", e.pid));
    sep_int(s, &format!("    push.i {}", i32::from(e.on)));
    slot_of(s, &format!("eqb_{tag}"), e.pid);
    sep_int(s, "    push.i 1\n    fetch_global");
    if e.on {
        // Not on yet: the carried object of the PID, wielded.
        let _ = writeln!(s, "    push.a {skip}");
        let _ = writeln!(s, "    push.i 1");
        let _ = writeln!(s, "    fetch_global");
        let _ = writeln!(s, "    push.i {NO_SLOT}");
        let _ = writeln!(s, "    eq");
        let _ = writeln!(s, "    bz");
        let _ = writeln!(s, "    push.a {skip}");
        let _ = writeln!(s, "    dude_obj");
        let _ = writeln!(s, "    push.i {}", e.pid);
        let _ = writeln!(s, "    obj_carrying_pid_obj");
        let _ = writeln!(s, "    push.i 2");
        let _ = writeln!(s, "    store_global");
        let _ = writeln!(s, "    push.i 2");
        let _ = writeln!(s, "    fetch_global");
        let _ = writeln!(s, "    push.i 0");
        let _ = writeln!(s, "    ne");
        let _ = writeln!(s, "    bz");
        let _ = writeln!(s, "    dude_obj");
        let _ = writeln!(s, "    push.i 2");
        let _ = writeln!(s, "    fetch_global");
        let _ = writeln!(s, "    wield_obj_critter");
    } else {
        // In a slot: unwield_slot(dude_obj, slot).
        let _ = writeln!(s, "    push.a {skip}");
        let _ = writeln!(s, "    push.i 1");
        let _ = writeln!(s, "    fetch_global");
        let _ = writeln!(s, "    push.i 0");
        let _ = writeln!(s, "    ge");
        let _ = writeln!(s, "    bz");
        let _ = writeln!(s, "    push.s l_unwield");
        let _ = writeln!(s, "    dude_obj");
        let _ = writeln!(s, "    push.i 1");
        let _ = writeln!(s, "    fetch_global");
        let _ = writeln!(s, "    op {SFALL_FUNC2:#06x}");
        let _ = writeln!(s, "    pop");
    }
    let _ = writeln!(s, "{skip}:");
    slot_of(s, &format!("eqa_{tag}"), e.pid);
    sep_int(s, "    push.i 1\n    fetch_global");
    let _ = writeln!(s, "    mod_log");
}

/// `get_object_data(<program variable 2>, offset)`, as lines.
fn object_data(offset: i32) -> String {
    format!(
        "    push.s l_data\n    push.i 2\n    fetch_global\n    push.i {offset}\n    op {SFALL_FUNC2:#06x}"
    )
}

/// One object's line: the world's placed objects scanned for map object
/// id `id` (program variable 1 the list, 2 the object), then
/// `o <n> <id> 1 <pid> <flags> <elevation> <hex>`, or
/// `o <n> <id> 0 0 0 -1 -1` when no placed object holds the id.
fn object_lookup(s: &mut String, tag: &str, id: u32) {
    let scan = format!("scan_{tag}");
    let missing = format!("missing_{tag}");
    let after = format!("after_{tag}");
    let _ = writeln!(s, "    push.i {LIST_ALL}");
    let _ = writeln!(s, "    op {LIST_BEGIN:#06x}");
    let _ = writeln!(s, "    push.i 1");
    let _ = writeln!(s, "    store_global");
    let _ = writeln!(s, "{scan}:");
    let _ = writeln!(s, "    push.i 1");
    let _ = writeln!(s, "    fetch_global");
    let _ = writeln!(s, "    op {LIST_NEXT:#06x}");
    let _ = writeln!(s, "    push.i 2");
    let _ = writeln!(s, "    store_global");
    // The list's end (0): not found.
    let _ = writeln!(s, "    push.a {missing}");
    let _ = writeln!(s, "    push.i 2");
    let _ = writeln!(s, "    fetch_global");
    let _ = writeln!(s, "    push.i 0");
    let _ = writeln!(s, "    ne");
    let _ = writeln!(s, "    bz");
    // Another id: the next object.
    let _ = writeln!(s, "    push.a {scan}");
    let _ = writeln!(s, "{}", object_data(DATA_ID));
    let _ = writeln!(s, "    push.i {id}");
    let _ = writeln!(s, "    eq");
    let _ = writeln!(s, "    bz");
    let _ = writeln!(s, "    push.s l_o");
    push_n(s);
    let _ = writeln!(s, "    add");
    sep_int(s, &format!("    push.i {id}"));
    let _ = writeln!(s, "    push.s l_found");
    let _ = writeln!(s, "    add");
    for offset in [DATA_PID, DATA_FLAGS, DATA_ELEVATION, DATA_HEX] {
        sep_int(s, &object_data(offset));
    }
    let _ = writeln!(s, "    mod_log");
    let _ = writeln!(s, "    push.a {after}");
    let _ = writeln!(s, "    jmp");
    let _ = writeln!(s, "{missing}:");
    let _ = writeln!(s, "    push.s l_o");
    push_n(s);
    let _ = writeln!(s, "    add");
    sep_int(s, &format!("    push.i {id}"));
    let _ = writeln!(s, "    push.s l_missing");
    let _ = writeln!(s, "    add");
    let _ = writeln!(s, "    mod_log");
    let _ = writeln!(s, "{after}:");
    let _ = writeln!(s, "    push.i 1");
    let _ = writeln!(s, "    fetch_global");
    let _ = writeln!(s, "    op {LIST_END:#06x}");
}

/// One object killed: the world's placed objects scanned for map object
/// id `id` as [`object_lookup`] does, `kill_critter(obj, 0)` on it, then
/// `k <n> <id> 1`, or `k <n> <id> 0` when no placed object holds the id.
fn kill(s: &mut String, tag: &str, id: u32) {
    let scan = format!("kscan_{tag}");
    let missing = format!("kmissing_{tag}");
    let after = format!("kafter_{tag}");
    let _ = writeln!(s, "    push.i {LIST_ALL}");
    let _ = writeln!(s, "    op {LIST_BEGIN:#06x}");
    let _ = writeln!(s, "    push.i 1");
    let _ = writeln!(s, "    store_global");
    let _ = writeln!(s, "{scan}:");
    let _ = writeln!(s, "    push.i 1");
    let _ = writeln!(s, "    fetch_global");
    let _ = writeln!(s, "    op {LIST_NEXT:#06x}");
    let _ = writeln!(s, "    push.i 2");
    let _ = writeln!(s, "    store_global");
    let _ = writeln!(s, "    push.a {missing}");
    let _ = writeln!(s, "    push.i 2");
    let _ = writeln!(s, "    fetch_global");
    let _ = writeln!(s, "    push.i 0");
    let _ = writeln!(s, "    ne");
    let _ = writeln!(s, "    bz");
    let _ = writeln!(s, "    push.a {scan}");
    let _ = writeln!(s, "{}", object_data(DATA_ID));
    let _ = writeln!(s, "    push.i {id}");
    let _ = writeln!(s, "    eq");
    let _ = writeln!(s, "    bz");
    let _ = writeln!(s, "    push.i 2");
    let _ = writeln!(s, "    fetch_global");
    let _ = writeln!(s, "    push.i 0");
    let _ = writeln!(s, "    kill_critter");
    let _ = writeln!(s, "    push.s l_k");
    push_n(s);
    let _ = writeln!(s, "    add");
    sep_int(s, &format!("    push.i {id}"));
    let _ = writeln!(s, "    push.s l_found");
    let _ = writeln!(s, "    add");
    let _ = writeln!(s, "    mod_log");
    let _ = writeln!(s, "    push.a {after}");
    let _ = writeln!(s, "    jmp");
    let _ = writeln!(s, "{missing}:");
    let _ = writeln!(s, "    push.s l_k");
    push_n(s);
    let _ = writeln!(s, "    add");
    sep_int(s, &format!("    push.i {id}"));
    let _ = writeln!(s, "    push.s l_k0");
    let _ = writeln!(s, "    add");
    let _ = writeln!(s, "    mod_log");
    let _ = writeln!(s, "{after}:");
    let _ = writeln!(s, "    push.i 1");
    let _ = writeln!(s, "    fetch_global");
    let _ = writeln!(s, "    op {LIST_END:#06x}");
}

/// `has_skill(dude_obj, skill)`, as lines.
fn skill_of(skill: u32) -> String {
    format!("    dude_obj\n    push.i {skill}\n    has_skill")
}

/// Pushes the press count.
fn push_n(s: &mut String) {
    let _ = writeln!(s, "    push.i 0");
    let _ = writeln!(s, "    fetch_global");
}

/// Appends `" " + <value>` to the text on top; `value` pushes one integer.
fn sep_int(s: &mut String, value: &str) {
    let _ = writeln!(s, "    push.s l_sp");
    let _ = writeln!(s, "    add");
    let _ = writeln!(s, "{value}");
    let _ = writeln!(s, "    add");
}

/// `<prefix><n> <key> <value>` to the log.
///
/// Associates right-to-left as `(<prefix> + n) + (" <key> " + value)` so the
/// key+value suffix is independent of `n` and interned once across presses.
fn value_line(s: &mut String, prefix: &str, key: u32, value: &str) {
    let _ = writeln!(s, "    push.s {prefix}");
    push_n(s);
    let _ = writeln!(s, "    add");
    let _ = writeln!(s, "    push.s l_k_{key}");
    let _ = writeln!(s, "{value}");
    let _ = writeln!(s, "    add");
    let _ = writeln!(s, "    add");
    let _ = writeln!(s, "    mod_log");
}

/// `<literal>n<suffix>` to the log.
fn log_line(s: &mut String, literals: &[&str], _values: &[&str], suffix: Option<&str>) {
    for (k, l) in literals.iter().enumerate() {
        let _ = writeln!(s, "    push.s {l}");
        if k > 0 {
            let _ = writeln!(s, "    add");
        }
    }
    push_n(s);
    let _ = writeln!(s, "    add");
    if let Some(suffix) = suffix {
        let _ = writeln!(s, "    push.s {suffix}");
        let _ = writeln!(s, "    add");
    }
    let _ = writeln!(s, "    mod_log");
}

/// The one epilogue: a placeholder result, then the frame unwound.
fn epilogue(s: &mut String) {
    for word in [
        "push.i 0",
        "v_to_r",
        "drop_frame",
        "r_to_v",
        "restore_base",
        "ret",
    ] {
        let _ = writeln!(s, "    {word}");
    }
}

/// The program's bytes, for the Fallout 2 words with manifest scripting
/// (and, for a program that reads objects or takes an item off, the range
/// `0x8200..=0x82FF`
/// where sfall's words stand: [`ProbeSpec::needs_sfall`]).
pub fn probe_program(spec: &ProbeSpec) -> Result<Vec<u8>, AsmError> {
    assemble(
        &probe_source(spec)?,
        &Words::FALLOUT2
            .with_mods(true)
            .with_enhanced(spec.needs_sfall()),
    )
}

/// One parsed probe log line (the text after the layer id and `: `).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeLine {
    Begin(u32),
    End(u32),
    Set {
        press: u32,
        skill: u32,
        before: i32,
        after: i32,
    },
    Map {
        press: u32,
        map: i32,
        elevation: i32,
        hex: i32,
    },
    Global {
        press: u32,
        index: u32,
        value: i32,
    },
    Item {
        press: u32,
        pid: u32,
        count: i32,
    },
    Skill {
        press: u32,
        skill: u32,
        value: i32,
    },
    /// An area's known state (0 or 1).
    Area {
        press: u32,
        area: u32,
        known: i32,
    },
    /// The current map's area (-1: none).
    CurrentArea {
        press: u32,
        area: i32,
    },
    /// An item put on or taken off: its slot before and after
    /// ([`NO_SLOT`]: neither worn nor held).
    Equip {
        press: u32,
        pid: u32,
        on: bool,
        before: i32,
        after: i32,
    },
    /// The slot of an item ([`NO_SLOT`]: neither worn nor held).
    Equipped {
        press: u32,
        pid: u32,
        slot: i32,
    },
    /// A placed object killed by its map object id (`found` false: no
    /// placed object holds it).
    Kill {
        press: u32,
        id: u32,
        found: bool,
    },
    /// A placed object looked up by its map object id.
    Object {
        press: u32,
        id: u32,
        found: bool,
        pid: i32,
        flags: i32,
        elevation: i32,
        hex: i32,
    },
}

impl ProbeLine {
    /// The press a value line belongs to (`None` for `begin` and `end`).
    pub fn press(&self) -> Option<u32> {
        match self {
            Self::Begin(_) | Self::End(_) => None,
            Self::Set { press, .. }
            | Self::Map { press, .. }
            | Self::Global { press, .. }
            | Self::Item { press, .. }
            | Self::Skill { press, .. }
            | Self::Area { press, .. }
            | Self::CurrentArea { press, .. }
            | Self::Equip { press, .. }
            | Self::Equipped { press, .. }
            | Self::Kill { press, .. }
            | Self::Object { press, .. } => Some(*press),
        }
    }
}

/// Reads one probe log line; `None` for any other text.
pub fn parse_line(text: &str) -> Option<ProbeLine> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let int = |k: usize| words.get(k)?.parse::<i64>().ok();
    let i32_at = |k: usize| int(k).and_then(|v| i32::try_from(v).ok());
    let u32_at = |k: usize| int(k).and_then(|v| u32::try_from(v).ok());
    match (words.first().copied(), words.len()) {
        (Some("probe"), 3) if words[2] == "begin" => Some(ProbeLine::Begin(u32_at(1)?)),
        (Some("probe"), 3) if words[2] == "end" => Some(ProbeLine::End(u32_at(1)?)),
        (Some("set"), 5) => Some(ProbeLine::Set {
            press: u32_at(1)?,
            skill: u32_at(2)?,
            before: i32_at(3)?,
            after: i32_at(4)?,
        }),
        (Some("map"), 5) => Some(ProbeLine::Map {
            press: u32_at(1)?,
            map: i32_at(2)?,
            elevation: i32_at(3)?,
            hex: i32_at(4)?,
        }),
        (Some("g"), 4) => Some(ProbeLine::Global {
            press: u32_at(1)?,
            index: u32_at(2)?,
            value: i32_at(3)?,
        }),
        (Some("p"), 4) => Some(ProbeLine::Item {
            press: u32_at(1)?,
            pid: u32_at(2)?,
            count: i32_at(3)?,
        }),
        (Some("s"), 4) => Some(ProbeLine::Skill {
            press: u32_at(1)?,
            skill: u32_at(2)?,
            value: i32_at(3)?,
        }),
        (Some("a"), 4) => Some(ProbeLine::Area {
            press: u32_at(1)?,
            area: u32_at(2)?,
            known: i32_at(3)?,
        }),
        (Some("w"), 3) => Some(ProbeLine::CurrentArea {
            press: u32_at(1)?,
            area: i32_at(2)?,
        }),
        (Some("eq"), 6) => Some(ProbeLine::Equip {
            press: u32_at(1)?,
            pid: u32_at(2)?,
            on: match int(3)? {
                0 => false,
                1 => true,
                _ => return None,
            },
            before: i32_at(4)?,
            after: i32_at(5)?,
        }),
        (Some("e"), 4) => Some(ProbeLine::Equipped {
            press: u32_at(1)?,
            pid: u32_at(2)?,
            slot: i32_at(3)?,
        }),
        (Some("k"), 4) => Some(ProbeLine::Kill {
            press: u32_at(1)?,
            id: u32_at(2)?,
            found: match int(3)? {
                0 => false,
                1 => true,
                _ => return None,
            },
        }),
        (Some("o"), 8) => Some(ProbeLine::Object {
            press: u32_at(1)?,
            id: u32_at(2)?,
            found: match int(3)? {
                0 => false,
                1 => true,
                _ => return None,
            },
            pid: i32_at(4)?,
            flags: i32_at(5)?,
            elevation: i32_at(6)?,
            hex: i32_at(7)?,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kill_press_assembles_with_sfall_and_its_line_parses() {
        let spec = ProbeSpec {
            kills: vec![Vec::new(), vec![1_048_577, 1_048_580]],
            ..ProbeSpec::default()
        };
        assert!(spec.needs_sfall(), "it looks objects up");
        let source = probe_source(&spec).unwrap();
        assert_eq!(source.matches("kill_critter").count(), 2);
        assert!(
            source.contains("push.i 2\n    eq\n    bz"),
            "on press 2 only"
        );
        let bytes = probe_program(&spec).unwrap();
        assert_eq!(bytes, probe_program(&spec).unwrap());
        assert_eq!(
            parse_line("k 2 1048577 1"),
            Some(ProbeLine::Kill {
                press: 2,
                id: 1_048_577,
                found: true
            })
        );
        assert_eq!(parse_line("k 2 7 3"), None);
    }

    #[test]
    fn the_probe_assembles_and_its_lines_parse() {
        let spec = ProbeSpec {
            globals: vec![3, 700],
            items: vec![41],
            skills: vec![12],
            sets: vec![vec![SkillSet {
                skill: 12,
                value: 100,
            }]],
            ..ProbeSpec::default()
        };
        assert!(!spec.needs_sfall());
        let bytes = probe_program(&spec).unwrap();
        assert!(bytes.len() > 100);
        assert_eq!(bytes, probe_program(&spec).unwrap());
        assert_eq!(parse_line("probe 2 begin"), Some(ProbeLine::Begin(2)));
        assert_eq!(
            parse_line("g 1 700 -5"),
            Some(ProbeLine::Global {
                press: 1,
                index: 700,
                value: -5
            })
        );
        assert_eq!(parse_line("probe x begin"), None);
        assert_eq!(parse_line("hello"), None);
        assert_eq!(
            parse_line("o 3 1048577 1 16777217 1 0 20100"),
            Some(ProbeLine::Object {
                press: 3,
                id: 1_048_577,
                found: true,
                pid: 16_777_217,
                flags: 1,
                elevation: 0,
                hex: 20100
            })
        );
        assert_eq!(parse_line("o 3 7 2 0 0 -1 -1"), None);
        assert_eq!(
            parse_line("a 1 49 1"),
            Some(ProbeLine::Area {
                press: 1,
                area: 49,
                known: 1
            })
        );
        assert_eq!(
            parse_line("w 2 -1"),
            Some(ProbeLine::CurrentArea { press: 2, area: -1 })
        );
        // Objects need sfall's words, assembled from the range they hold.
        let spec = ProbeSpec {
            areas: vec![0, 49],
            current_area: true,
            objects: vec![Vec::new(), vec![7, 1 << 20]],
            ..ProbeSpec::default()
        };
        assert!(spec.needs_sfall());
        let source = probe_source(&spec).unwrap();
        assert!(source.contains("op 0x820d") && source.contains("op 0x8278"));
        assert!(probe_program(&spec).is_ok());
        assert!(
            assemble(&source, &Words::FALLOUT2.with_mods(true)).is_err(),
            "the sfall words are outside the plain set"
        );
    }

    #[test]
    fn a_press_marks_its_areas_known_before_it_reads() {
        let spec = ProbeSpec {
            areas: vec![51],
            marks: vec![Vec::new(), vec![51, 55]],
            ..ProbeSpec::default()
        };
        assert!(!spec.needs_sfall(), "mark_area_known is a Fallout 2 word");
        let source = probe_source(&spec).unwrap();
        let mark = source.find("mark_area_known").expect("a mark");
        assert!(
            mark < source.find("push.s l_map").unwrap(),
            "marked before the reads"
        );
        assert_eq!(source.matches("mark_area_known").count(), 2);
        assert!(
            source.contains("push.i 2\n    eq"),
            "only on the second press"
        );
        assert!(probe_program(&spec).is_ok());
    }

    #[test]
    fn a_press_puts_items_on_and_takes_them_off_before_it_reads() {
        let on = ProbeSpec {
            equipped: vec![890],
            equips: vec![vec![EquipSet { pid: 890, on: true }]],
            ..ProbeSpec::default()
        };
        assert!(!on.needs_sfall(), "wield_obj_critter is a Fallout 2 word");
        let source = probe_source(&on).unwrap();
        assert!(source.contains("wield_obj_critter") && source.contains("obj_carrying_pid_obj"));
        assert!(!source.contains("unwield_slot"));
        let wield = source.find("wield_obj_critter").unwrap();
        assert!(
            wield < source.find("push.s l_map").unwrap(),
            "before the reads"
        );
        assert!(probe_program(&on).is_ok());
        // Taking off uses sfall's unwield_slot.
        let off = ProbeSpec {
            equips: vec![
                Vec::new(),
                vec![EquipSet {
                    pid: 890,
                    on: false,
                }],
            ],
            ..ProbeSpec::default()
        };
        assert!(off.needs_sfall());
        let source = probe_source(&off).unwrap();
        assert!(source.contains("\"unwield_slot\"") && source.contains("op 0x8278"));
        assert!(probe_program(&off).is_ok());
        assert!(assemble(&source, &Words::FALLOUT2.with_mods(true)).is_err());
        assert_eq!(
            parse_line("eq 3 890 1 -1 0"),
            Some(ProbeLine::Equip {
                press: 3,
                pid: 890,
                on: true,
                before: NO_SLOT,
                after: 0
            })
        );
        assert_eq!(
            parse_line("e 2 890 -1"),
            Some(ProbeLine::Equipped {
                press: 2,
                pid: 890,
                slot: NO_SLOT
            })
        );
        assert_eq!(parse_line("eq 3 890 2 -1 0"), None);
    }

    #[test]
    fn bad_skills_are_refused() {
        let spec = ProbeSpec {
            skills: vec![18],
            ..ProbeSpec::default()
        };
        assert!(probe_source(&spec).is_err());
    }

    #[test]
    fn value_lines_associate_right_to_left_with_static_key_literals() {
        let spec = ProbeSpec {
            globals: vec![700, 1042],
            items: vec![700],
            skills: vec![12],
            areas: vec![54],
            ..ProbeSpec::default()
        };
        let source = probe_source(&spec).unwrap();
        assert_eq!(
            source.matches(".literal l_k_700 \" 700 \"").count(),
            1,
            "shared key literals are emitted once"
        );
        assert!(source.contains(
            "push.s l_k_1042\n    push.i 1042\n    global_var\n    add\n    add\n    mod_log"
        ));
        assert!(probe_program(&spec).is_ok());
    }
}
