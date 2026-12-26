//! The host words code generation emits, with their stack effect under the
//! Fallout 2 profile (`vault_vm::extensions::opcode_in(&WordSet::FALLOUT2,
//! ..)`, the SPEC-005 table as amended by SPEC-017). `args` is the operand
//! count; operands are pushed in call order (the first argument first), so
//! the last argument is the first popped. A test compares every row with
//! the engine's own table (`tests/codegen_words.rs`).
//!
//! Plain Fallout 2 words ([`ALL`]): no sfall word (owner decision 6). The
//! only manifest scripting words are the reader words of SPEC-024a
//! Revision 7, the character editor word of Revision 9 ([`MOD`]) and the
//! hook words of section 7.3 ([`HOOK`]): a
//! converted layer is scripted (it registers a global script, hooks and
//! readers), so they load.

/// One host word: the assembler mnemonic, the operand count, whether it
/// pushes a result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostWord {
    /// The mnemonic (`emit::int::Words::FALLOUT2`).
    pub name: &'static str,
    /// Operands it pops.
    pub args: u8,
    /// Whether it pushes one value.
    pub push: bool,
}

const fn w(name: &'static str, args: u8, push: bool) -> HostWord {
    HostWord { name, args, push }
}

/// `give_exp_points(points)`
pub const GIVE_EXP_POINTS: HostWord = w("give_exp_points", 1, false);
/// `terminate_combat()`: the fight ends for everybody at the next turn;
/// nothing outside a fight.
pub const TERMINATE_COMBAT: HostWord = w("terminate_combat", 0, false);
/// `get_pc_stat(stat)`
pub const GET_PC_STAT: HostWord = w("get_pc_stat", 1, true);
/// `tile_contains_pid_obj(hex, elevation, pid)`
pub const TILE_CONTAINS_PID_OBJ: HostWord = w("tile_contains_pid_obj", 3, true);
/// `tile_num_in_direction(hex, direction, steps)`: the hex so many steps
/// from one, in a direction 0 to 5.
pub const TILE_NUM_IN_DIRECTION: HostWord = w("tile_num_in_direction", 3, true);
/// `has_skill(object, skill)`
pub const HAS_SKILL: HostWord = w("has_skill", 2, true);
/// `random(min, max)`
pub const RANDOM: HostWord = w("random", 2, true);
/// `metarule(rule, value)`
pub const METARULE: HostWord = w("metarule", 2, true);
/// `move_to(object, hex, elevation)`
pub const MOVE_TO: HostWord = w("move_to", 3, true);
/// `critter_attempt_placement(critter, hex, elevation)`: onto the hex or a
/// free one beside it; 0 when it found one, else the critter is on hex 0.
pub const CRITTER_ATTEMPT_PLACEMENT: HostWord = w("critter_attempt_placement", 3, true);
/// `create_object_sid(pid, hex, elevation, script)`
pub const CREATE_OBJECT_SID: HostWord = w("create_object_sid", 4, true);
/// `display_msg(text)`
pub const DISPLAY_MSG: HostWord = w("display_msg", 1, false);
/// `script_overrides`
pub const SCRIPT_OVERRIDES: HostWord = w("script_overrides", 0, false);
/// `obj_is_carrying_obj_pid(owner, pid)`
pub const OBJ_IS_CARRYING_OBJ_PID: HostWord = w("obj_is_carrying_obj_pid", 2, true);
/// `self_obj`
pub const SELF_OBJ: HostWord = w("self_obj", 0, true);
/// `source_obj`
pub const SOURCE_OBJ: HostWord = w("source_obj", 0, true);
/// `dude_obj`
pub const DUDE_OBJ: HostWord = w("dude_obj", 0, true);
/// `local_var(index)`
pub const LOCAL_VAR: HostWord = w("local_var", 1, true);
/// `set_local_var(index, value)`
pub const SET_LOCAL_VAR: HostWord = w("set_local_var", 2, false);
/// `global_var(index)`
pub const GLOBAL_VAR: HostWord = w("global_var", 1, true);
/// `set_global_var(index, value)`
pub const SET_GLOBAL_VAR: HostWord = w("set_global_var", 2, false);
/// `get_critter_stat(object, stat)`
pub const GET_CRITTER_STAT: HostWord = w("get_critter_stat", 2, true);
/// `animate_move_obj_to_tile(object, hex, flags)`
pub const ANIMATE_MOVE_OBJ_TO_TILE: HostWord = w("animate_move_obj_to_tile", 3, false);
/// `tile_distance_objs(a, b)`
pub const TILE_DISTANCE_OBJS: HostWord = w("tile_distance_objs", 2, true);
/// `tile_distance(a, b)`
pub const TILE_DISTANCE: HostWord = w("tile_distance", 2, true);
/// `tile_num(object)`
pub const TILE_NUM: HostWord = w("tile_num", 1, true);
/// `use_obj(object)`
pub const USE_OBJ: HostWord = w("use_obj", 1, false);
/// `obj_can_see_obj(observer, target)`
pub const OBJ_CAN_SEE_OBJ: HostWord = w("obj_can_see_obj", 2, true);
/// `start_gdialog(list, object, reaction, head, background)`
pub const START_GDIALOG: HostWord = w("start_gdialog", 5, false);
/// `end_dialogue`
pub const END_DIALOGUE: HostWord = w("end_dialogue", 0, false);
/// `has_trait(kind, object, selector)`: kind 1 with [`VISIBLE`] is 1 for an
/// object that is not hidden (SPEC-005 section 3.5).
pub const HAS_TRAIT: HostWord = w("has_trait", 3, true);
/// The kind of an object's own attributes in [`HAS_TRAIT`].
pub const OBJECT_TRAIT: i32 = 1;
/// The [`HAS_TRAIT`] selector of "not hidden".
pub const VISIBLE: i32 = 666;
/// `script_action()`: the event number of the request being served.
pub const SCRIPT_ACTION: HostWord = w("script_action", 0, true);
/// `map_enter_p_proc`'s event number (SPEC-004 section 3.7).
pub const MAP_ENTER_ACTION: i32 = 15;
/// `set_obj_visibility(object, hidden)`
pub const SET_OBJ_VISIBILITY: HostWord = w("set_obj_visibility", 2, false);
/// `anim_busy(object)`
pub const ANIM_BUSY: HostWord = w("anim_busy", 1, true);
/// `critter_heal(object, amount)`
pub const CRITTER_HEAL: HostWord = w("critter_heal", 2, true);
/// `game_time`
pub const GAME_TIME: HostWord = w("game_time", 0, true);
/// `game_time_advance(ticks)`: the time passes, what is due in it happens;
/// it heals nobody and does not run the hook of a rest (SPEC-005).
pub const GAME_TIME_ADVANCE: HostWord = w("game_time_advance", 1, false);
/// `gfade_out(1)`: the screen to black; the world waits.
pub const GFADE_OUT: HostWord = w("gfade_out", 1, false);
/// `gfade_in(1)`: and back.
pub const GFADE_IN: HostWord = w("gfade_in", 1, false);
/// `elevation(object)`
pub const ELEVATION: HostWord = w("elevation", 1, true);
/// `kill_critter(object, animation)`
pub const KILL_CRITTER: HostWord = w("kill_critter", 2, false);
/// `add_timer_event(object, ticks, parameter)`
pub const ADD_TIMER_EVENT: HostWord = w("add_timer_event", 3, false);
/// `debug_msg(text)`: the engine's log, when its script messages are on.
pub const DEBUG_MSG: HostWord = w("debug_msg", 1, false);
/// `destroy_object(object)`
pub const DESTROY_OBJECT: HostWord = w("destroy_object", 1, false);
/// `explosion(hex, elevation, damage)`: a picture, and up to so much damage
/// on that hex; thrown away in a fight (SPEC-013 section 3.10).
pub const EXPLOSION: HostWord = w("explosion", 3, false);
/// `play_sfx(name)`
pub const PLAY_SFX: HostWord = w("play_sfx", 1, false);
/// `metarule3(rule, a, b, c)`
pub const METARULE3: HostWord = w("metarule3", 4, true);
/// `game_time_hour`
pub const GAME_TIME_HOUR: HostWord = w("game_time_hour", 0, true);
/// `fixed_param`
pub const FIXED_PARAM: HostWord = w("fixed_param", 0, true);
/// `action_being_used`
pub const ACTION_BEING_USED: HostWord = w("action_being_used", 0, true);
/// `critter_state(object)`
pub const CRITTER_STATE: HostWord = w("critter_state", 1, true);
/// `obj_pid(object)`
pub const OBJ_PID: HostWord = w("obj_pid", 1, true);
/// `cur_map_index`
pub const CUR_MAP_INDEX: HostWord = w("cur_map_index", 0, true);
/// `message_str(list, message)`
pub const MESSAGE_STR: HostWord = w("message_str", 2, true);
/// `float_msg(object, text, style)`
pub const FLOAT_MSG: HostWord = w("float_msg", 3, false);
/// `obj_carrying_pid_obj(owner, pid)`
pub const OBJ_CARRYING_PID_OBJ: HostWord = w("obj_carrying_pid_obj", 2, true);
/// `add_mult_objs_to_inven(owner, item, count)`
pub const ADD_MULT_OBJS_TO_INVEN: HostWord = w("add_mult_objs_to_inven", 3, false);
/// `rm_mult_objs_from_inven(owner, item, count)`
pub const RM_MULT_OBJS_FROM_INVEN: HostWord = w("rm_mult_objs_from_inven", 3, true);
/// `gsay_start`
pub const GSAY_START: HostWord = w("gsay_start", 0, false);
/// `gsay_end`
pub const GSAY_END: HostWord = w("gsay_end", 0, false);
/// `gsay_reply(list, message)`
pub const GSAY_REPLY: HostWord = w("gsay_reply", 2, false);
/// `gsay_option(list, message, procedure, reaction)`
pub const GSAY_OPTION: HostWord = w("gsay_option", 4, false);
/// `giq_option(iq, list, message, procedure, reaction)`
pub const GIQ_OPTION: HostWord = w("giq_option", 5, false);
/// `combat_is_initialized`
pub const COMBAT_IS_INITIALIZED: HostWord = w("combat_is_initialized", 0, true);
/// `dialogue_system_enter`: the running object asks to open its dialogue
/// with the player (entered on the next tick, outside the program; dropped
/// in combat or while a dialogue is open).
pub const DIALOGUE_SYSTEM_ENTER: HostWord = w("dialogue_system_enter", 0, false);
/// `gdialog_barter(parameter)`
pub const GDIALOG_BARTER: HostWord = w("gdialog_barter", 1, false);
/// `obj_is_locked(object)`
pub const OBJ_IS_LOCKED: HostWord = w("obj_is_locked", 1, true);
/// `obj_lock(object)`
pub const OBJ_LOCK: HostWord = w("obj_lock", 1, false);
/// `obj_unlock(object)`
pub const OBJ_UNLOCK: HostWord = w("obj_unlock", 1, false);
/// `obj_open(object)`
pub const OBJ_OPEN: HostWord = w("obj_open", 1, false);
/// `obj_close(object)`
pub const OBJ_CLOSE: HostWord = w("obj_close", 1, false);
/// `game_ui_disable`
pub const GAME_UI_DISABLE: HostWord = w("game_ui_disable", 0, false);
/// `game_ui_enable`
pub const GAME_UI_ENABLE: HostWord = w("game_ui_enable", 0, false);
/// `attack_setup(attacker, defender)`
pub const ATTACK_SETUP: HostWord = w("attack_setup", 2, false);
/// `move_obj_inven_to_obj(source, destination)`
pub const MOVE_OBJ_INVEN_TO_OBJ: HostWord = w("move_obj_inven_to_obj", 2, false);
/// `critter_add_trait(object, kind, selector, value)`
pub const CRITTER_ADD_TRAIT: HostWord = w("critter_add_trait", 4, true);
/// `anim(object, animation, direction)`
pub const ANIM: HostWord = w("anim", 3, false);
/// `rotation_to_tile(from, to)`: the direction from one hex to another.
pub const ROTATION_TO_TILE: HostWord = w("rotation_to_tile", 2, true);
/// `endgame_slideshow`
pub const ENDGAME_SLIDESHOW: HostWord = w("endgame_slideshow", 0, false);
/// `get_month`
pub const GET_MONTH: HostWord = w("get_month", 0, true);
/// `get_day`
pub const GET_DAY: HostWord = w("get_day", 0, true);

/// Every word above, for the table test.
pub const ALL: &[HostWord] = &[
    GIVE_EXP_POINTS,
    ROTATION_TO_TILE,
    TILE_NUM_IN_DIRECTION,
    ENDGAME_SLIDESHOW,
    GET_PC_STAT,
    TILE_CONTAINS_PID_OBJ,
    TILE_NUM_IN_DIRECTION,
    HAS_SKILL,
    RANDOM,
    METARULE,
    MOVE_TO,
    CRITTER_ATTEMPT_PLACEMENT,
    CREATE_OBJECT_SID,
    DISPLAY_MSG,
    SCRIPT_OVERRIDES,
    OBJ_IS_CARRYING_OBJ_PID,
    SELF_OBJ,
    SOURCE_OBJ,
    DUDE_OBJ,
    LOCAL_VAR,
    SET_LOCAL_VAR,
    GLOBAL_VAR,
    SET_GLOBAL_VAR,
    GET_CRITTER_STAT,
    ANIMATE_MOVE_OBJ_TO_TILE,
    TILE_DISTANCE_OBJS,
    TILE_DISTANCE,
    TILE_NUM,
    USE_OBJ,
    OBJ_CAN_SEE_OBJ,
    START_GDIALOG,
    END_DIALOGUE,
    HAS_TRAIT,
    SCRIPT_ACTION,
    SET_OBJ_VISIBILITY,
    ANIM_BUSY,
    CRITTER_HEAL,
    GAME_TIME_ADVANCE,
    GFADE_OUT,
    GFADE_IN,
    GAME_TIME,
    ELEVATION,
    KILL_CRITTER,
    ADD_TIMER_EVENT,
    DEBUG_MSG,
    DESTROY_OBJECT,
    EXPLOSION,
    PLAY_SFX,
    METARULE3,
    GAME_TIME_HOUR,
    FIXED_PARAM,
    ACTION_BEING_USED,
    CRITTER_STATE,
    OBJ_PID,
    CUR_MAP_INDEX,
    MESSAGE_STR,
    FLOAT_MSG,
    OBJ_CARRYING_PID_OBJ,
    ADD_MULT_OBJS_TO_INVEN,
    RM_MULT_OBJS_FROM_INVEN,
    GSAY_START,
    GSAY_END,
    GSAY_REPLY,
    GSAY_OPTION,
    GIQ_OPTION,
    COMBAT_IS_INITIALIZED,
    DIALOGUE_SYSTEM_ENTER,
    GDIALOG_BARTER,
    OBJ_IS_LOCKED,
    OBJ_LOCK,
    OBJ_UNLOCK,
    OBJ_OPEN,
    OBJ_CLOSE,
    GAME_UI_DISABLE,
    GAME_UI_ENABLE,
    ATTACK_SETUP,
    MOVE_OBJ_INVEN_TO_OBJ,
    CRITTER_ADD_TRAIT,
    ANIM,
    GET_MONTH,
    GET_DAY,
];

/// `mod_critter_heal_injury(critter, mask)`: clears `mask & 0x7C` of a
/// living critter's injury bits (legs 4 and 8, arms 0x10 and 0x20, blind
/// 0x40; SPEC-024a Revision 12 section 7.3); returns the bits cleared.
pub const MOD_CRITTER_HEAL_INJURY: HostWord = w("mod_critter_heal_injury", 2, true);
/// `mod_set_sleeping(critter, on)`: lays a critter down or wakes it
/// (SPEC-024a section 7.8); refused for one in the combat list.
pub const MOD_SET_SLEEPING: HostWord = w("mod_set_sleeping", 2, true);
/// `mod_is_sleeping(critter)`
pub const MOD_IS_SLEEPING: HostWord = w("mod_is_sleeping", 1, true);
/// `mod_reader_open(id, object)`: opens reader `id` on `object` as a modal
/// screen; the program waits and gets the reader's result (SPEC-024a
/// Revision 7 section 2.6.5): a terminal's closing entry's `result`, 0 for
/// Esc and `close`, -2 for a lockout; a document's 1, 0 or 2; -1 at once
/// when it cannot open (no such reader, a hook member or session setup,
/// another modal screen open: a reader, a message box or a game dialogue).
pub const MOD_READER_OPEN: HostWord = w("mod_reader_open", 2, true);
/// `mod_reader_last()`: the id of the last entry acted on in the most
/// recent reader to close, or `""`.
pub const MOD_READER_LAST: HostWord = w("mod_reader_last", 0, true);
/// `mod_reader_exists(id)`: 1 when an enabled layer registers reader `id`.
pub const MOD_READER_EXISTS: HostWord = w("mod_reader_exists", 1, true);

/// `mod_character_editor(mode)`: opens the character editor as a modal
/// screen, on the player's sheet (mode 0) or a blank one (mode 1); the
/// program waits and gets 1 for Done, 0 for Cancel, -1 at once when it
/// cannot open (SPEC-024a Revision 9 section 7.6).
pub const MOD_CHARACTER_EDITOR: HostWord = w("mod_character_editor", 1, true);

/// `mod_request_map_update()`: schedules one `map_update_p_proc`
/// broadcast on the current map, after the running procedure returns
/// (SPEC-006 step 9, engine Wave 2B-7b); two requests in one frame run one
/// broadcast. Pushes 1 when scheduled, 0 when no map is loaded.
pub const MOD_REQUEST_MAP_UPDATE: HostWord = w("mod_request_map_update", 0, true);

/// `mod_speak(object, sound)`: plays the layer's voice clip
/// `sound/speech/<sound>` at the object, on the effect channel; prints
/// nothing (SPEC-024a Revision 10 section 7.7). 1 when issued. Emitted only
/// in a shared bark program (`codegen::barks`) of a layer with clips.
pub const MOD_SPEAK: HostWord = w("mod_speak", 2, true);

/// `mod_get_hook_arg(index)`: that argument of the innermost hook chain, or
/// 0 out of range or outside a chain (SPEC-024a section 7.3).
pub const MOD_GET_HOOK_ARG: HostWord = w("mod_get_hook_arg", 1, true);
/// `mod_set_hook_arg(index, value)`: what later members of the chain read
/// as that argument; the engine does not (SPEC-024a section 7.3).
pub const MOD_SET_HOOK_ARG: HostWord = w("mod_set_hook_arg", 2, false);
/// `mod_set_hook_return(index, value)`: sets return `index` of the
/// innermost hook chain (SPEC-024a section 7.3).
pub const MOD_SET_HOOK_RETURN: HostWord = w("mod_set_hook_return", 2, false);

/// The manifest scripting words of a hook procedure, emitted only in a layer
/// with an item that is used (`crate::item_events`) or a note that is an
/// item (`crate::recordings`), or with a creature that cannot move
/// (`crate::immobile`).
pub const HOOK: &[HostWord] = &[MOD_GET_HOOK_ARG, MOD_SET_HOOK_ARG, MOD_SET_HOOK_RETURN];

/// The manifest scripting words code generation emits.
pub const MOD: &[HostWord] = &[
    MOD_REQUEST_MAP_UPDATE,
    MOD_CRITTER_HEAL_INJURY,
    MOD_READER_OPEN,
    MOD_READER_LAST,
    MOD_READER_EXISTS,
    MOD_CHARACTER_EDITOR,
];
