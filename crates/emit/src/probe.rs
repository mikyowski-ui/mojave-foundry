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
//! ui <n> <interface disabled: 0 or 1> <game mode bits>
//! dlg <n> <object id of the open dialogue's other party, 0: none>
//! hand <n> <active hand: 1 right, 2 left> <PID in it, 0: empty> <rounds loaded>
//! probe <n> end
//! ```
//!
//! `n` counts the presses from 1. Only the `probe <n> begin` and `end`
//! lines carry it: the other lines of a press are written without it
//! (`g 700 12`, the `n` of the forms above left out) and belong to the press
//! of the last `begin` ([`parse_line_in`]). A line that holds the press
//! number is a new string in the VM's dynamic string storage, which is
//! never freed and holds 8 MiB for the program's whole life: a long run of
//! hundreds of presses used it up (`hook script: dynamic string storage
//! limit exceeded; unloaded`) and no later press was answered. The objects
//! of a press are scanned once for all their ids, since a press may run
//! 100 000 instructions at most (`instruction hard limit exceeded;
//! unloaded`, a map of thousands of objects with one scan an id). The engine sends every mod log line to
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
//! (`kill_critter(obj, 0)`, what a script's kill does: it removes a person
//! without his death script, so the quests do not see it), before it reads,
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
/// The key that only counts a press ([`ProbeSpec::counts_over`]), and its
/// scan code. The engine reads no lock key itself.
pub const COUNT_KEY: &str = "CapsLock";
pub const COUNT_SCAN: i32 = 58;
/// The procedure the manifest's `[[hooks]]` row names.
pub const PROCEDURE: &str = "on_key";
/// The hook point it joins.
pub const HOOK_POINT: &str = "HOOK_KEYPRESS";
/// The probe's second procedure and its hook: a line `hurt <name>` names who
/// hit the player, so that a death can say by whom.
pub const DAMAGE_PROCEDURE: &str = "on_damage";
pub const DAMAGE_POINT: &str = "HOOK_COMBATDAMAGE";
/// The hook and procedure of a probe with [`ProbeSpec::simulated_health`]
/// that count the hero's turns of a fight.
pub const TURN_PROCEDURE: &str = "on_turn";
pub const TURN_POINT: &str = "HOOK_COMBATTURN";
/// `get_critter_stat`'s maximum hit points. It gives nothing for the
/// current ones (a number past its 35), so those are read of the object
/// (`get_object_data`, sfall).
const STAT_MAX_HP: i32 = 7;
const DATA_HP: i32 = 0x58;
/// The special-effect flag of a death (`DAM_DEAD`).
const DAM_DEAD: i32 = 0x80;
/// The most values one probe may read (a bound on the program's size).
pub const MAX_VALUES: usize = 4096;
/// The object flag the engine's `set_obj_visibility` sets on a hidden
/// object, which neither the renderer nor the pointer's pick takes.
pub const FLAG_HIDDEN: i32 = 0x01;
/// sfall's `list_begin`, `list_next` and `list_end` (one operand each).
const LIST_BEGIN: u16 = 0x820d;
const LIST_NEXT: u16 = 0x820e;
const LIST_END: u16 = 0x820f;
/// sfall's `sfall_func0` (a function name alone).
const SFALL_FUNC0: u16 = 0x8276;
/// sfall's `sfall_func2` (a function name and two operands).
const SFALL_FUNC2: u16 = 0x8278;
/// The slot an item the player neither wears nor holds reads as.
pub const NO_SLOT: i32 = -1;
/// `list_begin`'s type for every placed object.
const LIST_ALL: i32 = 9;
/// `get_object_data` offsets.
const DATA_ID: i32 = 0x00;
/// sfall's `get_weapon_ammo_count`: the rounds a weapon has loaded.
const SFALL_FUNC_AMMO_COUNT: u16 = 0x8219;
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
    /// Per press (the first press is index 0), the experience points that
    /// press gives the player before it reads (`give_exp_points`: levels
    /// come by the engine's own rules; `xp` lines); presses past the list
    /// give nothing.
    pub experience: Vec<Vec<i32>>,
    /// World map area numbers whose known state every press reads.
    pub areas: Vec<u32>,
    /// Every press also reads the current map's area.
    pub current_area: bool,
    /// Every press also reads the time of day (`h` lines).
    pub hour: bool,
    /// Per press (the first press is index 0), the map object ids that
    /// press looks up; presses past the list look up nothing.
    pub objects: Vec<Vec<u32>>,
    /// Per press (the first press is index 0), the world map areas that
    /// press marks known before it reads (`mark_area_known(0, area, 1)`,
    /// as a `ShowMap` does); presses past the list mark nothing.
    pub marks: Vec<Vec<u32>>,
    /// Per press: (global, bits) the press adds to the global.
    pub or_bits: Vec<Vec<(u32, u32)>>,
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
    /// Every press also reads the player's crippled limbs (`inj` lines).
    pub injuries: bool,
    /// Per press (the first press is index 0), the limbs that press
    /// cripples before it reads ([`LIMBS`] bits; `critter_injure`); presses
    /// past the list cripple nothing.
    pub injures: Vec<i32>,
    /// Every press also reads whether a script switched the interface off
    /// (`game_ui_is_disabled`) and the game mode bits (`ui` lines).
    pub interface: bool,
    /// Every press also reads who the open dialogue is with (sfall's
    /// `dialog_obj`; `dlg` lines).
    pub dialogue: bool,
    /// Every press also reads the item in the player's active hand and the
    /// rounds loaded in it (sfall's `get_weapon_ammo_count`; `hand` lines).
    pub hand: bool,
    /// Simulated health (contracts 13.9): a blow that would kill the player
    /// leaves one hit point, the program then heals them to full and logs
    /// the place; every blow on them is logged. The program has `start` as
    /// its repeating global script then, and the hooks [`DAMAGE_POINT`] and
    /// [`TURN_POINT`]. Never part of a layer.
    pub simulated_health: bool,
    /// The scenario loads a game: the program's count begins at 0 again
    /// then, and [`COUNT_KEY`] brings it back to where it was without the
    /// deeds of those presses (experience, items, bodies): they are in the
    /// game that was loaded, or were lost with the state that was left.
    pub counts_over: bool,
}

/// Whether the key-press hook tells of the press of the key `scan`.
fn pressed(s: &mut String, scan: i32) {
    let _ = writeln!(s, "    push.i 0");
    let _ = writeln!(s, "    mod_get_hook_arg");
    let _ = writeln!(s, "    push.i 1");
    let _ = writeln!(s, "    eq");
    let _ = writeln!(s, "    push.i 1");
    let _ = writeln!(s, "    mod_get_hook_arg");
    let _ = writeln!(s, "    push.i {scan}");
    let _ = writeln!(s, "    eq");
    let _ = writeln!(s, "    and");
}

/// presses += 1
fn count(s: &mut String) {
    let _ = writeln!(s, "    push.i 0");
    let _ = writeln!(s, "    fetch_global");
    let _ = writeln!(s, "    push.i 1");
    let _ = writeln!(s, "    add");
    let _ = writeln!(s, "    push.i 0");
    let _ = writeln!(s, "    store_global");
}

/// The limbs a critter's state tells of (`critter_state`): the bit set when
/// it is crippled, and its name.
pub const LIMBS: [(i32, &str); 5] = [
    (0x04, "left leg"),
    (0x08, "right leg"),
    (0x10, "left arm"),
    (0x20, "right arm"),
    (0x40, "eyes"),
];

/// The names of the limbs crippled in `state`, `none` for none.
pub fn limbs(state: i32) -> String {
    let names: Vec<&str> = LIMBS
        .iter()
        .filter(|(bit, _)| state & bit != 0)
        .map(|(_, name)| *name)
        .collect();
    if names.is_empty() {
        "none".to_owned()
    } else {
        names.join(", ")
    }
}

/// The bits of [`LIMBS`] in `state`.
pub fn limb_bits(state: i32) -> i32 {
    LIMBS.iter().fold(0, |all, (bit, _)| all | state & bit)
}

impl ProbeSpec {
    /// Whether the program uses sfall's words (it looks up objects or
    /// takes an item off), so that it loads only under the engine's sfall
    /// mode.
    pub fn needs_sfall(&self) -> bool {
        self.dialogue
            || self.hand
            || self.simulated_health
            || self.objects.iter().any(|group| !group.is_empty())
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
        + spec.experience.iter().map(Vec::len).sum::<usize>()
        + spec.objects.iter().map(Vec::len).sum::<usize>()
        + spec.marks.iter().map(Vec::len).sum::<usize>()
        + spec.or_bits.iter().map(Vec::len).sum::<usize>()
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
    let _ = writeln!(s, ".procedure {DAMAGE_PROCEDURE}");
    if spec.simulated_health {
        let _ = writeln!(s, ".procedure {TURN_PROCEDURE}");
    }
    let _ = writeln!(s, ".literal l_hurt \"hurt \"");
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
    if spec.experience.iter().any(|group| !group.is_empty()) {
        let _ = writeln!(s, ".literal l_xp \"xp \"");
    }
    if spec.current_area {
        let _ = writeln!(s, ".literal l_w \"w \"");
    }
    if spec.hour {
        let _ = writeln!(s, ".literal l_h \"h \"");
    }
    if spec.interface {
        let _ = writeln!(s, ".literal l_ui \"ui \"");
    }
    if spec.hand {
        let _ = writeln!(s, ".literal l_hand \"hand \"");
    }
    if spec.injuries {
        let _ = writeln!(s, ".literal l_inj \"inj \"");
    }
    if spec.dialogue {
        let _ = writeln!(s, ".literal l_dlg \"dlg \"");
        let _ = writeln!(s, ".literal l_dialog_obj \"dialog_obj\"");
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
    if spec.simulated_health {
        for (name, text) in [
            ("l_hit", "hit|"),
            ("l_lethal", "lethal|"),
            ("l_down", "down|"),
            ("l_bar", "|"),
            ("l_bare", "bare"),
        ] {
            let _ = writeln!(s, ".literal {name} \"{text}\"");
        }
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
    // The objects' scan keeps the id at hand in 3 and, from 4, whether each
    // id of the press was found.
    let widest = spec.objects.iter().map(Vec::len).max().unwrap_or(0);
    if widest > 0 {
        for _ in 0..=widest {
            let _ = writeln!(s, "    push.i 0");
        }
    }
    // Simulated health: whether a blow was stopped and not yet healed, and
    // the hero's turns of this fight.
    let down = 1 + if scratch { 2 } else { 0 } + if widest > 0 { widest + 1 } else { 0 };
    let turns = down + 1;
    if spec.simulated_health {
        let _ = writeln!(s, "    push.i 0");
        let _ = writeln!(s, "    push.i 0");
    }
    let _ = writeln!(s, "    push.i 0");
    let _ = writeln!(s, "    critical_off");
    let _ = writeln!(s, "    push.a start");
    let _ = writeln!(s, "    jmp");
    // start: nothing to do, but with simulated health it repeats.
    let _ = writeln!(s, "start:");
    let _ = writeln!(s, "    frame");
    if spec.simulated_health {
        settle(&mut s, down, "start");
    }
    epilogue(&mut s);
    // on_damage: arguments 0 the target, 1 the attacker, 2 the damage. It
    // returns nothing, so the hit stays as it is.
    let _ = writeln!(s, "{DAMAGE_PROCEDURE}:");
    let _ = writeln!(s, "    frame");
    if spec.simulated_health {
        settle(&mut s, down, "damage");
        // The target (argument 0) and the attacker (argument 1), which a
        // failed blow of their own may hurt.
        guard(&mut s, down, turns, 0, 2, 4, 0, 2);
        guard(&mut s, down, turns, 1, 3, 5, 1, 3);
    }
    for test in [
        "    push.i 0\n    mod_get_hook_arg\n    dude_obj\n    eq\n",
        "    push.i 2\n    mod_get_hook_arg\n    push.i 0\n    ne\n",
        "    push.i 1\n    mod_get_hook_arg\n    push.i 0\n    ne\n",
    ] {
        let _ = write!(s, "    push.a hurt_end\n{test}    bz\n");
    }
    let _ = writeln!(s, "    push.s l_hurt");
    let _ = writeln!(s, "    push.i 1");
    let _ = writeln!(s, "    mod_get_hook_arg");
    let _ = writeln!(s, "    obj_name");
    let _ = writeln!(s, "    add");
    let _ = writeln!(s, "    mod_log");
    let _ = writeln!(s, "hurt_end:");
    epilogue(&mut s);
    if spec.simulated_health {
        turn_procedure(&mut s, down, turns);
    }
    // on_key: the hook's arguments (pressed, scan code, virtual key) are
    // read with mod_get_hook_arg.
    let _ = writeln!(s, "{PROCEDURE}:");
    let _ = writeln!(s, "    frame");
    if spec.counts_over {
        let _ = writeln!(s, "    push.a not_counted");
        pressed(&mut s, COUNT_SCAN);
        let _ = writeln!(s, "    bz");
        count(&mut s);
        let _ = writeln!(s, "    push.a done");
        let _ = writeln!(s, "    jmp");
        let _ = writeln!(s, "not_counted:");
    }
    // Only a press of the probe key.
    let _ = writeln!(s, "    push.a done");
    pressed(&mut s, PROBE_SCAN);
    let _ = writeln!(s, "    bz");
    if spec.simulated_health {
        settle(&mut s, down, "key");
    }
    count(&mut s);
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
    // The experience this press gives.
    for (k, group) in spec.experience.iter().enumerate() {
        if group.is_empty() {
            continue;
        }
        let skip = format!("skip_xp_{k}");
        let _ = writeln!(s, "    push.a {skip}");
        push_n(&mut s);
        let _ = writeln!(s, "    push.i {}", k + 1);
        let _ = writeln!(s, "    eq");
        let _ = writeln!(s, "    bz");
        for amount in group {
            // xp <n> <before> <after> <level> <maximum hit points>, with
            // the gift between.
            let _ = writeln!(s, "    push.s l_xp");
            let _ = writeln!(s, "    push.i 0");
            let _ = writeln!(s, "    fetch_global");
            let _ = writeln!(s, "    add");
            sep_int(&mut s, "    push.i 2\n    get_pc_stat");
            let _ = writeln!(s, "    push.i {amount}");
            let _ = writeln!(s, "    give_exp_points");
            sep_int(&mut s, "    push.i 2\n    get_pc_stat");
            sep_int(&mut s, "    push.i 1\n    get_pc_stat");
            sep_int(&mut s, "    dude_obj\n    push.i 7\n    get_critter_stat");
            let _ = writeln!(s, "    mod_log");
        }
        let _ = writeln!(s, "{skip}:");
    }
    // The bits this press adds to globals.
    for (k, group) in spec.or_bits.iter().enumerate() {
        if group.is_empty() {
            continue;
        }
        let skip = format!("skip_bits_{k}");
        let _ = writeln!(s, "    push.a {skip}");
        push_n(&mut s);
        let _ = writeln!(s, "    push.i {}", k + 1);
        let _ = writeln!(s, "    eq");
        let _ = writeln!(s, "    bz");
        for (g, bits) in group {
            let _ = writeln!(s, "    push.i {g}");
            let _ = writeln!(s, "    push.i {g}");
            let _ = writeln!(s, "    global_var");
            let _ = writeln!(s, "    push.i {}", *bits as i32);
            let _ = writeln!(s, "    bor");
            let _ = writeln!(s, "    set_global_var");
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
    // The limbs this press cripples.
    for (k, mask) in spec.injures.iter().enumerate().filter(|(_, m)| **m != 0) {
        let _ = writeln!(s, "    push.a skip_injure_{k}");
        push_n(&mut s);
        let _ = writeln!(s, "    push.i {}", k + 1);
        let _ = writeln!(s, "    eq");
        let _ = writeln!(s, "    bz");
        let _ = writeln!(s, "    dude_obj");
        let _ = writeln!(s, "    push.i {}", limb_bits(*mask));
        let _ = writeln!(s, "    critter_injure");
        let _ = writeln!(s, "skip_injure_{k}:");
    }
    // map <n> <map> <elevation> <hex>
    let _ = writeln!(s, "    push.s l_map");
    sep_int(&mut s, "    cur_map_index");
    sep_int(&mut s, "    dude_obj\n    elevation");
    sep_int(&mut s, "    dude_obj\n    tile_num");
    let _ = writeln!(s, "    mod_log");
    if spec.interface {
        // ui <n> <disabled> <game mode>
        let _ = writeln!(s, "    push.s l_ui");
        sep_int(&mut s, "    game_ui_is_disabled");
        sep_int(&mut s, "    mod_game_mode");
        let _ = writeln!(s, "    mod_log");
    }
    if spec.dialogue {
        // dlg <n> <map object id of the dialogue's other party, or 0>:
        // `dialog_obj` is the script's handle, the id is `get_object_data`
        // at 0x00 of it (program variable 2 holds the handle).
        let _ = writeln!(s, "    push.s l_dialog_obj");
        let _ = writeln!(s, "    op {SFALL_FUNC0:#06x}");
        let _ = writeln!(s, "    push.i 2");
        let _ = writeln!(s, "    store_global");
        let _ = writeln!(s, "    push.s l_dlg");
        let _ = writeln!(s, "    push.a dlg_none");
        let _ = writeln!(s, "    push.i 2");
        let _ = writeln!(s, "    fetch_global");
        let _ = writeln!(s, "    push.i 0");
        let _ = writeln!(s, "    ne");
        let _ = writeln!(s, "    bz");
        sep_int(&mut s, &object_data(DATA_ID));
        let _ = writeln!(s, "    push.a dlg_end");
        let _ = writeln!(s, "    jmp");
        let _ = writeln!(s, "dlg_none:");
        sep_int(&mut s, "    push.i 0");
        let _ = writeln!(s, "dlg_end:");
        let _ = writeln!(s, "    mod_log");
    }
    if spec.hand {
        // hand <n> <slot> <PID> <rounds loaded>: `critter_inven_obj` gives the
        // active hand's item only, in selector 1 (right) or 2 (left).
        let _ = writeln!(s, "    push.s l_hand");
        let _ = writeln!(s, "    push.i 1");
        let _ = writeln!(s, "    push.i 1");
        let _ = writeln!(s, "    store_global");
        let _ = writeln!(s, "    dude_obj");
        let _ = writeln!(s, "    push.i 1");
        let _ = writeln!(s, "    critter_inven_obj");
        let _ = writeln!(s, "    push.i 2");
        let _ = writeln!(s, "    store_global");
        let _ = writeln!(s, "    push.a hand_left");
        let _ = writeln!(s, "    push.i 2");
        let _ = writeln!(s, "    fetch_global");
        let _ = writeln!(s, "    push.i 0");
        let _ = writeln!(s, "    ne");
        let _ = writeln!(s, "    bz");
        let _ = writeln!(s, "    push.a hand_read");
        let _ = writeln!(s, "    jmp");
        let _ = writeln!(s, "hand_left:");
        let _ = writeln!(s, "    push.i 2");
        let _ = writeln!(s, "    push.i 1");
        let _ = writeln!(s, "    store_global");
        let _ = writeln!(s, "    dude_obj");
        let _ = writeln!(s, "    push.i 2");
        let _ = writeln!(s, "    critter_inven_obj");
        let _ = writeln!(s, "    push.i 2");
        let _ = writeln!(s, "    store_global");
        let _ = writeln!(s, "hand_read:");
        sep_int(&mut s, "    push.i 1\n    fetch_global");
        let _ = writeln!(s, "    push.a hand_none");
        let _ = writeln!(s, "    push.i 2");
        let _ = writeln!(s, "    fetch_global");
        let _ = writeln!(s, "    push.i 0");
        let _ = writeln!(s, "    ne");
        let _ = writeln!(s, "    bz");
        sep_int(&mut s, "    push.i 2\n    fetch_global\n    obj_pid");
        sep_int(
            &mut s,
            &format!("    push.i 2\n    fetch_global\n    op {SFALL_FUNC_AMMO_COUNT:#06x}"),
        );
        let _ = writeln!(s, "    push.a hand_end");
        let _ = writeln!(s, "    jmp");
        let _ = writeln!(s, "hand_none:");
        sep_int(&mut s, "    push.i 0");
        sep_int(&mut s, "    push.i 0");
        let _ = writeln!(s, "hand_end:");
        let _ = writeln!(s, "    mod_log");
    }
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
        sep_int(
            &mut s,
            &format!(
                "    push.i {SUB_CURRENT_AREA}\n    push.i 0\n    push.i 0\n    push.i 0\n    metarule3"
            ),
        );
        let _ = writeln!(s, "    mod_log");
    }
    if spec.injuries {
        // inj <n> <critter_state of the player>
        let _ = writeln!(s, "    push.s l_inj");
        sep_int(&mut s, "    dude_obj\n    critter_state");
        let _ = writeln!(s, "    mod_log");
    }
    if spec.hour {
        // h <n> <hhmm>
        let _ = writeln!(s, "    push.s l_h");
        sep_int(&mut s, "    game_time_hour");
        let _ = writeln!(s, "    mod_log");
    }
    for (j, pid) in spec.equipped.iter().enumerate() {
        // e <n> <pid> <slot>
        let _ = writeln!(s, "    push.s l_e");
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
        object_scan(&mut s, &k.to_string(), group);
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

/// The objects of one press: the world's placed objects scanned once for
/// all the map object ids of the press (every id its own scan took
/// instructions in proportion to the objects of a map, and a press that
/// takes more than the engine's hard limit of 100 000 instructions ends
/// the program for good). Program variable 1 is the list, 2 the object, 3
/// its id, 4 and on whether each id was found. For each id
/// `o <n> <id> 1 <pid> <flags> <elevation> <hex>` when a placed object
/// holds it, else `o <n> <id> 0 0 0 -1 -1`.
fn object_scan(s: &mut String, tag: &str, ids: &[u32]) {
    let scan = format!("oscan_{tag}");
    let end = format!("oend_{tag}");
    for j in 0..ids.len() {
        let _ = writeln!(s, "    push.i 0");
        let _ = writeln!(s, "    push.i {}", 4 + j);
        let _ = writeln!(s, "    store_global");
    }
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
    // The list's end (0).
    let _ = writeln!(s, "    push.a {end}");
    let _ = writeln!(s, "    push.i 2");
    let _ = writeln!(s, "    fetch_global");
    let _ = writeln!(s, "    push.i 0");
    let _ = writeln!(s, "    ne");
    let _ = writeln!(s, "    bz");
    let _ = writeln!(s, "{}", object_data(DATA_ID));
    let _ = writeln!(s, "    push.i 3");
    let _ = writeln!(s, "    store_global");
    for (j, id) in ids.iter().enumerate() {
        let next = format!("onext_{tag}_{j}");
        let _ = writeln!(s, "    push.a {next}");
        let _ = writeln!(s, "    push.i 3");
        let _ = writeln!(s, "    fetch_global");
        let _ = writeln!(s, "    push.i {id}");
        let _ = writeln!(s, "    eq");
        let _ = writeln!(s, "    bz");
        let _ = writeln!(s, "    push.i 1");
        let _ = writeln!(s, "    push.i {}", 4 + j);
        let _ = writeln!(s, "    store_global");
        let _ = writeln!(s, "    push.s l_o");
        sep_int(s, &format!("    push.i {id}"));
        let _ = writeln!(s, "    push.s l_found");
        let _ = writeln!(s, "    add");
        for offset in [DATA_PID, DATA_FLAGS, DATA_ELEVATION, DATA_HEX] {
            sep_int(s, &object_data(offset));
        }
        let _ = writeln!(s, "    mod_log");
        let _ = writeln!(s, "{next}:");
    }
    let _ = writeln!(s, "    push.a {scan}");
    let _ = writeln!(s, "    jmp");
    let _ = writeln!(s, "{end}:");
    let _ = writeln!(s, "    push.i 1");
    let _ = writeln!(s, "    fetch_global");
    let _ = writeln!(s, "    op {LIST_END:#06x}");
    // The ids no object held.
    for (j, id) in ids.iter().enumerate() {
        let seen = format!("oseen_{tag}_{j}");
        let _ = writeln!(s, "    push.a {seen}");
        let _ = writeln!(s, "    push.i {}", 4 + j);
        let _ = writeln!(s, "    fetch_global");
        let _ = writeln!(s, "    push.i 0");
        let _ = writeln!(s, "    eq");
        let _ = writeln!(s, "    bz");
        let _ = writeln!(s, "    push.s l_o");
        sep_int(s, &format!("    push.i {id}"));
        let _ = writeln!(s, "    push.s l_missing");
        let _ = writeln!(s, "    add");
        let _ = writeln!(s, "    mod_log");
        let _ = writeln!(s, "{seen}:");
    }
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
    sep_int(s, &format!("    push.i {id}"));
    let _ = writeln!(s, "    push.s l_found");
    let _ = writeln!(s, "    add");
    let _ = writeln!(s, "    mod_log");
    let _ = writeln!(s, "    push.a {after}");
    let _ = writeln!(s, "    jmp");
    let _ = writeln!(s, "{missing}:");
    let _ = writeln!(s, "    push.s l_k");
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

/// `current hit points` of the player.
fn push_stat(s: &mut String, stat: i32) {
    let _ = writeln!(s, "    dude_obj");
    let _ = writeln!(s, "    push.i {stat}");
    let _ = writeln!(s, "    get_critter_stat");
}

/// The player's current hit points.
fn push_hp(s: &mut String) {
    let _ = writeln!(s, "    push.s l_data");
    let _ = writeln!(s, "    dude_obj");
    let _ = writeln!(s, "    push.i {DATA_HP}");
    let _ = writeln!(s, "    op {SFALL_FUNC2:#06x}");
}

fn push_var(s: &mut String, var: usize) {
    let _ = writeln!(s, "    push.i {var}");
    let _ = writeln!(s, "    fetch_global");
}

fn store_var(s: &mut String, var: usize) {
    let _ = writeln!(s, "    push.i {var}");
    let _ = writeln!(s, "    store_global");
}

fn heal_fully(s: &mut String) {
    let _ = writeln!(s, "    dude_obj");
    let _ = writeln!(s, "    push.i 100000");
    let _ = writeln!(s, "    critter_heal");
    let _ = writeln!(s, "    pop");
}

/// Heals the player to full once a stopped blow has left them at one hit
/// point. A blow the engine only tries out (an area attack it judges)
/// changes nothing, so nothing is healed for it.
fn settle(s: &mut String, down: usize, at: &str) {
    let skip = format!("settled_{at}");
    let _ = writeln!(s, "    push.a {skip}");
    push_var(s, down);
    let _ = writeln!(s, "    bz");
    let _ = writeln!(s, "    push.a {skip}");
    push_hp(s);
    let _ = writeln!(s, "    push.i 1");
    let _ = writeln!(s, "    eq");
    let _ = writeln!(s, "    bz");
    heal_fully(s);
    let _ = writeln!(s, "    push.i 0");
    store_var(s, down);
    let _ = writeln!(s, "    push.s l_down");
    let _ = writeln!(s, "    dude_obj");
    let _ = writeln!(s, "    tile_num");
    let _ = writeln!(s, "    add");
    let _ = writeln!(s, "    mod_log");
    let _ = writeln!(s, "{skip}:");
}

/// `|<value>` on the text on top.
fn bar(s: &mut String, value: impl FnOnce(&mut String)) {
    let _ = writeln!(s, "    push.s l_bar");
    let _ = writeln!(s, "    add");
    value(s);
    let _ = writeln!(s, "    add");
}

fn hook_arg(s: &mut String, index: u32) {
    let _ = writeln!(s, "    push.i {index}");
    let _ = writeln!(s, "    mod_get_hook_arg");
}

/// `<head><attacker>|<damage>|<weapon>|<hp>|<max>|<turn>|<hex>|<map>`.
fn blow_line(s: &mut String, head: &str, turns: usize, damage: u32, at: &str) {
    let _ = writeln!(s, "    push.s {head}");
    hook_arg(s, 1);
    let _ = writeln!(s, "    obj_name");
    let _ = writeln!(s, "    add");
    bar(s, |s| hook_arg(s, damage));
    // No weapon: `bare`.
    let none = format!("bare_{at}");
    let done = format!("armed_{at}");
    bar(s, |s| {
        let _ = writeln!(s, "    push.a {none}");
        hook_arg(s, 6);
        let _ = writeln!(s, "    bz");
        hook_arg(s, 6);
        let _ = writeln!(s, "    obj_name");
        let _ = writeln!(s, "    push.a {done}");
        let _ = writeln!(s, "    jmp");
        let _ = writeln!(s, "{none}:");
        let _ = writeln!(s, "    push.s l_bare");
        let _ = writeln!(s, "{done}:");
    });
    bar(s, push_hp);
    bar(s, |s| push_stat(s, STAT_MAX_HP));
    bar(s, |s| push_var(s, turns));
    bar(s, |s| {
        let _ = writeln!(s, "    dude_obj");
        let _ = writeln!(s, "    tile_num");
    });
    bar(s, |s| {
        let _ = writeln!(s, "    cur_map_index");
    });
    let _ = writeln!(s, "    mod_log");
}

/// If hook argument `who` is the player: logs the blow, and one that would
/// kill (damage argument `damage`, flags argument `flags`) is cut to leave
/// one hit point through return values `ret_damage` and `ret_flags`.
#[allow(clippy::too_many_arguments)]
fn guard(
    s: &mut String,
    down: usize,
    turns: usize,
    who: u32,
    damage: u32,
    flags: u32,
    ret_damage: u32,
    ret_flags: u32,
) {
    let skip = format!("guarded_{who}");
    // The player, and an attacker that is somebody (it has a name).
    let _ = writeln!(s, "    push.a {skip}");
    hook_arg(s, who);
    let _ = writeln!(s, "    dude_obj");
    let _ = writeln!(s, "    eq");
    let _ = writeln!(s, "    bz");
    let _ = writeln!(s, "    push.a {skip}");
    hook_arg(s, 1);
    let _ = writeln!(s, "    push.i 0");
    let _ = writeln!(s, "    ne");
    let _ = writeln!(s, "    bz");
    // Damage to the attacker is 0 but for a failed blow.
    if who == 1 {
        let _ = writeln!(s, "    push.a {skip}");
        hook_arg(s, damage);
        let _ = writeln!(s, "    push.i 0");
        let _ = writeln!(s, "    gt");
        let _ = writeln!(s, "    bz");
    }
    blow_line(s, "l_hit", turns, damage, &format!("hit_{who}"));
    let spared = format!("spared_{who}");
    let _ = writeln!(s, "    push.a {spared}");
    hook_arg(s, damage);
    push_hp(s);
    let _ = writeln!(s, "    ge");
    hook_arg(s, flags);
    let _ = writeln!(s, "    push.i {DAM_DEAD}");
    let _ = writeln!(s, "    band");
    let _ = writeln!(s, "    or");
    let _ = writeln!(s, "    bz");
    // At one hit point already, a hit could not be told from a tried one.
    let healed = format!("able_{who}");
    let _ = writeln!(s, "    push.a {healed}");
    push_hp(s);
    let _ = writeln!(s, "    push.i 1");
    let _ = writeln!(s, "    le");
    let _ = writeln!(s, "    bz");
    heal_fully(s);
    let _ = writeln!(s, "{healed}:");
    blow_line(s, "l_lethal", turns, damage, &format!("lethal_{who}"));
    // mod_set_hook_return(index, value).
    let _ = writeln!(s, "    push.i {ret_damage}");
    push_hp(s);
    let _ = writeln!(s, "    push.i 1");
    let _ = writeln!(s, "    sub");
    let _ = writeln!(s, "    mod_set_hook_return");
    let _ = writeln!(s, "    push.i {ret_flags}");
    hook_arg(s, flags);
    let _ = writeln!(s, "    push.i {}", !DAM_DEAD);
    let _ = writeln!(s, "    band");
    let _ = writeln!(s, "    mod_set_hook_return");
    let _ = writeln!(s, "    push.i 1");
    store_var(s, down);
    let _ = writeln!(s, "    push.a {skip}");
    let _ = writeln!(s, "    jmp");
    let _ = writeln!(s, "{spared}:");
    let _ = writeln!(s, "    push.i 0");
    store_var(s, down);
    let _ = writeln!(s, "{skip}:");
}

/// The turn hook (arguments 0 the event, 1 the critter): the hero's turns
/// of the running fight, counted from 1; a combat's end clears them.
fn turn_procedure(s: &mut String, down: usize, turns: usize) {
    let _ = writeln!(s, "{TURN_PROCEDURE}:");
    let _ = writeln!(s, "    frame");
    settle(s, down, "turn");
    let _ = writeln!(s, "    push.a turn_over");
    hook_arg(s, 0);
    let _ = writeln!(s, "    push.i 0");
    let _ = writeln!(s, "    lt");
    let _ = writeln!(s, "    bz");
    let _ = writeln!(s, "    push.i 0");
    store_var(s, turns);
    let _ = writeln!(s, "turn_over:");
    let _ = writeln!(s, "    push.a turn_done");
    hook_arg(s, 0);
    let _ = writeln!(s, "    push.i 1");
    let _ = writeln!(s, "    eq");
    hook_arg(s, 1);
    let _ = writeln!(s, "    dude_obj");
    let _ = writeln!(s, "    eq");
    let _ = writeln!(s, "    and");
    let _ = writeln!(s, "    bz");
    push_var(s, turns);
    let _ = writeln!(s, "    push.i 1");
    let _ = writeln!(s, "    add");
    store_var(s, turns);
    let _ = writeln!(s, "turn_done:");
    epilogue(s);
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
    /// Experience given: the player's points before and after, his level
    /// and his maximum hit points after.
    Experience {
        press: u32,
        before: i32,
        after: i32,
        level: i32,
        hit_points: i32,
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
    /// The time of day as `game_time_hour` gives it (1430: half past two).
    Hour {
        press: u32,
        time: i32,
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
    /// Whether a script switched the interface off, and the game mode bits.
    Interface {
        press: u32,
        disabled: bool,
        mode: i32,
    },
    /// The open dialogue's other party (0: no dialogue is open).
    Dialogue {
        press: u32,
        object: u32,
    },
    /// The active hand: 1 right, 2 left; the PID in it (0: empty) and the
    /// charges loaded.
    Hand {
        press: u32,
        slot: u32,
        pid: u32,
        charges: i32,
    },
    /// The player's crippled limbs ([`LIMBS`] bits).
    Injuries {
        press: u32,
        limbs: i32,
    },
}

impl ProbeLine {
    /// The press a value line belongs to (`None` for `begin` and `end`).
    pub fn press(&self) -> Option<u32> {
        match self {
            Self::Begin(_) | Self::End(_) => None,
            Self::Set { press, .. }
            | Self::Experience { press, .. }
            | Self::Map { press, .. }
            | Self::Global { press, .. }
            | Self::Item { press, .. }
            | Self::Skill { press, .. }
            | Self::Area { press, .. }
            | Self::CurrentArea { press, .. }
            | Self::Hour { press, .. }
            | Self::Equip { press, .. }
            | Self::Equipped { press, .. }
            | Self::Kill { press, .. }
            | Self::Interface { press, .. }
            | Self::Dialogue { press, .. }
            | Self::Hand { press, .. }
            | Self::Injuries { press, .. }
            | Self::Object { press, .. } => Some(*press),
        }
    }
}

/// Parses a probe line of the press `press` (the one whose `begin` line was
/// read last): a line carries its press number only in the old form
/// (`g <n> <index> <value>`); the program writes the lines of a press
/// without it (`g <index> <value>`), since a line holding the number is a
/// new string in the engine's dynamic string storage (8 MiB for the whole
/// run, never freed), and a press of a long run would end it. `begin` and
/// `end` lines keep the number.
pub fn parse_line_in(text: &str, press: Option<u32>) -> Option<ProbeLine> {
    parse_line(text).or_else(|| {
        let press = press?;
        let (kind, rest) = text.trim_start().split_once(char::is_whitespace)?;
        parse_line(&format!("{kind} {press} {}", rest.trim_start()))
    })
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
        (Some("xp"), 6) => Some(ProbeLine::Experience {
            press: u32_at(1)?,
            before: i32_at(2)?,
            after: i32_at(3)?,
            level: i32_at(4)?,
            hit_points: i32_at(5)?,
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
        (Some("h"), 3) => Some(ProbeLine::Hour {
            press: u32_at(1)?,
            time: i32_at(2)?,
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
        (Some("ui"), 4) => Some(ProbeLine::Interface {
            press: u32_at(1)?,
            disabled: match int(2)? {
                0 => false,
                1 => true,
                _ => return None,
            },
            mode: i32_at(3)?,
        }),
        (Some("dlg"), 3) => Some(ProbeLine::Dialogue {
            press: u32_at(1)?,
            object: u32_at(2)?,
        }),
        (Some("hand"), 5) => Some(ProbeLine::Hand {
            press: u32_at(1)?,
            slot: u32_at(2)?,
            pid: u32_at(3)?,
            charges: i32_at(4)?,
        }),
        (Some("inj"), 3) => Some(ProbeLine::Injuries {
            press: u32_at(1)?,
            limbs: limb_bits(i32_at(2)?),
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interface_and_dialogue_lines_assemble_and_parse() {
        let spec = ProbeSpec {
            interface: true,
            ..ProbeSpec::default()
        };
        assert!(!spec.needs_sfall(), "the interface words are plain");
        let source = probe_source(&spec).unwrap();
        assert!(source.contains("game_ui_is_disabled") && source.contains("mod_game_mode"));
        assert!(probe_program(&spec).is_ok());
        let spec = ProbeSpec {
            dialogue: true,
            ..ProbeSpec::default()
        };
        assert!(spec.needs_sfall(), "dialog_obj is an sfall function");
        assert!(probe_source(&spec).unwrap().contains("op 0x8276"));
        assert!(probe_program(&spec).is_ok());
        assert_eq!(
            parse_line("ui 4 1 2"),
            Some(ProbeLine::Interface {
                press: 4,
                disabled: true,
                mode: 2
            })
        );
        assert_eq!(parse_line("ui 4 2 2"), None);
        let spec = ProbeSpec {
            hand: true,
            ..ProbeSpec::default()
        };
        assert!(
            spec.needs_sfall(),
            "the rounds are sfall's get_weapon_ammo_count"
        );
        let source = probe_source(&spec).unwrap();
        assert!(source.contains("critter_inven_obj") && source.contains("op 0x"));
        assert!(probe_program(&spec).is_ok());
        assert_eq!(
            parse_line("hand 3 2 1048 12"),
            Some(ProbeLine::Hand {
                press: 3,
                slot: 2,
                pid: 1048,
                charges: 12
            })
        );
        assert_eq!(parse_line("hand 3 2 1048"), None);
        // Prone (2) is no injury.
        assert_eq!(
            parse_line("inj 3 38"),
            Some(ProbeLine::Injuries {
                press: 3,
                limbs: 0x24
            })
        );
        assert_eq!(
            (limbs(0x24), limbs(2)),
            ("left leg, right arm".into(), "none".into())
        );
        assert_eq!(
            parse_line("dlg 4 15532289"),
            Some(ProbeLine::Dialogue {
                press: 4,
                object: 15_532_289
            })
        );
    }

    #[test]
    fn a_press_writes_no_new_string_per_line_and_scans_the_objects_once() {
        let spec = ProbeSpec {
            globals: (700..720).collect(),
            items: vec![41],
            objects: vec![vec![1_048_577, 1_048_580, 7]],
            ..ProbeSpec::default()
        };
        let source = probe_source(&spec).unwrap();
        // Only the begin and end lines hold the press number: a line that
        // does is a new string of the engine's 8 MiB string storage.
        let counts = source.matches("push.i 0\n    fetch_global").count();
        assert_eq!(
            counts, 4,
            "the count, begin, end and the objects' press test"
        );
        // One scan for the three ids, not one each.
        assert_eq!(source.matches("op 0x820d").count(), 1);
        assert_eq!(source.matches("op 0x820e").count(), 1);
        assert_eq!(source.matches("op 0x820f").count(), 1);
        assert!(probe_program(&spec).is_ok());
        // The lines parse with the press of the last `begin`.
        assert_eq!(
            parse_line_in("g 700 12", Some(5)),
            Some(ProbeLine::Global {
                press: 5,
                index: 700,
                value: 12
            })
        );
        assert_eq!(
            parse_line_in("o 7 1 5 0 0 20000", Some(2)),
            parse_line("o 2 7 1 5 0 0 20000")
        );
        assert_eq!(parse_line_in("g 700 12", None), None);
        // The old form still parses.
        assert_eq!(
            parse_line_in("g 4 700 12", Some(9)),
            parse_line("g 4 700 12")
        );
        assert_eq!(
            parse_line_in("probe 3 begin", None),
            Some(ProbeLine::Begin(3))
        );
    }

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
            experience: vec![vec![], vec![190_000]],
            ..ProbeSpec::default()
        };
        assert!(!spec.needs_sfall());
        assert_eq!(
            probe_source(&spec)
                .unwrap()
                .matches("give_exp_points")
                .count(),
            1
        );
        assert_eq!(
            parse_line("xp 2 0 190000 20 104"),
            Some(ProbeLine::Experience {
                press: 2,
                before: 0,
                after: 190_000,
                level: 20,
                hit_points: 104
            })
        );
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
