//! The VM test host (spec 12.1 "Behaviour"): the engine's own `vault_vm`
//! loader, machine and stack model, with a small world implementing the
//! host words the generated programs use, a recorded dialogue transcript,
//! scripted `random`, and the dialogue loop of SPEC-006 section 3.9 as the
//! engine drives it (`gsay_end` blocks; a chosen option's procedure runs
//! as a host call; a callback that builds no option ends the loop).
//!
//! Synthetic data only.

#![allow(dead_code)]

use std::collections::{BTreeMap, VecDeque};

#[path = "critical.rs"]
pub mod critical;

use transpile::ir::{FormKey, SimId, SimKind};
use transpile::lowered::LowerFacts;
use transpile::testkit::{self, forms};
use vault_vm::extensions::{self, HostCall};
use vault_vm::stack_check::{self, Table};
use vault_vm::{ExternalValue, IntProgram, RunOutcome, Value, Vm, VmError, VmHost, WordSet};

/// The word set of a converted layer: Fallout 2 with the manifest
/// scripting words (the layer is scripted).
pub fn words() -> WordSet {
    WordSet::FALLOUT2.with_mods(true)
}

/// Parses `bytes` under the layer's word set and runs the engine's stack
/// model on it: both must accept it, with no finding.
pub fn assert_program_ok(name: &str, bytes: &[u8]) -> IntProgram {
    let program = IntProgram::parse_in(bytes, &words(), false)
        .unwrap_or_else(|e| panic!("{name}: the loader refuses it: {e}"));
    let findings = stack_check::check(name, &program, &Table::new(words()), &[]);
    assert!(
        findings.is_empty(),
        "{name}: stack model findings: {}",
        stack_check::summary(&findings)
    );
    assert_eq!(critical::critical_fault(&program), None, "{name}");
    program
}

/// One recorded event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    StartDialogue,
    Reply(String),
    Display(String),
    Float(String),
    Xp(i32),
    EndDialogue,
    Overrides,
    Attack,
    Move(i32),
    Barter,
    /// `dialogue_system_enter`: the running object asked the engine to
    /// open its dialogue (a force-greet).
    DialogueRequest(u32),
}

/// A world object.
#[derive(Debug, Clone, Default)]
pub struct Obj {
    pub pid: i32,
    pub hex: i32,
    pub elevation: i32,
    pub hidden: bool,
    pub locked: bool,
    pub open: bool,
    pub inventory: Vec<i32>,
    /// A dead critter: `critter_state` has bit 0.
    pub dead: bool,
    /// Hit points taken by `critter_heal` with a negative amount.
    pub hurt: i32,
}

/// The hit points a critter of the test world starts with.
pub const HIT_POINTS: i32 = 50;

/// The test world.
#[derive(Debug, Default)]
pub struct World {
    /// Every door's picture has one frame, as the converter's have:
    /// `obj_is_open`, which asks for the frame, answers no.
    pub one_frame: bool,
    /// A fight is running.
    pub combat: bool,
    pub globals: Vec<i32>,
    pub locals: Vec<i32>,
    /// Message list number to id to text.
    pub msgs: BTreeMap<i32, BTreeMap<i32, String>>,
    pub objects: BTreeMap<u32, Obj>,
    pub self_obj: u32,
    pub source_obj: u32,
    pub randoms: VecDeque<i32>,
    pub transcript: Vec<Event>,
    /// Somebody set off since the procedure began (`anim_busy`): every walk
    /// finds a route here.
    pub set_off: bool,
    pub options: Vec<(String, u32)>,
    pub game_time: i32,
    /// What a hook's procedure is told.
    pub hook_args: Vec<i32>,
    pub map_index: i32,
    pub action: i32,
    pub fixed: i32,
    /// `script_action`: the event number of the request being served.
    pub event: i32,
    pub exports: BTreeMap<Vec<u8>, i32>,
    /// The player's skills (Fallout 2 order) and stats.
    pub skills: [i32; 18],
    pub stats: BTreeMap<i32, i32>,
    pub can_see: bool,
    /// The objects in the player's party.
    pub party: Vec<u32>,
    /// What `critter_inven_obj` gives for 1 (right hand) and 2 (left).
    pub hands: [u32; 2],
    /// What `tile_distance_objs` gives; `None`: 5.
    pub objs_distance: Option<i32>,
    pub timers: Vec<(u32, i32, i32)>,
    /// Team numbers set with `critter_add_trait(obj, 1, 6, team)`, by
    /// object.
    pub teams: BTreeMap<u32, i32>,
    /// The objects `use_obj` was asked to use, in order (the engine runs
    /// their `use_p_proc` with the caller as the source object).
    pub used: Vec<u32>,
    /// `attack_setup` calls: (attacker, target).
    pub attacks: Vec<(u32, u32)>,
    /// `load_map` calls: (map, entrance).
    pub map_loads: Vec<(i32, i32)>,
    /// `override_map_start` calls: (x, y, elevation, orientation); each
    /// also places the player on hex `y * 200 + x`.
    pub map_starts: Vec<(i32, i32, i32, i32)>,
    /// What each `mod_reader_open` gives, in order (the modal reader's
    /// result, stubbed); -1 (cannot open) when it runs out.
    pub reader_results: VecDeque<i32>,
    /// The reader ids `mod_reader_open` was asked for, with the object.
    pub readers_opened: Vec<(String, u32)>,
    /// Whether the program had overridden the default action when it asked
    /// for each reader: the engine halts it there and reads the override
    /// before the player answers.
    pub overridden_at_reader: Vec<bool>,
    /// Global writes each open makes before it closes, in order (a skill
    /// unlock, an attempt counted), as the engine's reader does.
    pub reader_effects: VecDeque<Vec<(usize, i32)>>,
    /// The globals at each open, as the reader saw them (its entry
    /// conditions read them).
    pub reader_globals: Vec<Vec<i32>>,
    /// What `mod_reader_last` gives.
    pub reader_last: String,
    /// No hex beside the player is free (`critter_attempt_placement`).
    pub crowded: bool,
    /// So many more calls of `critter_attempt_placement` find no free hex.
    pub refusals: u32,
    /// `add_mult_objs_to_inven`: who, the item's PID, how many.
    pub given: Vec<(u32, i32, i32)>,
    /// Items in an inventory: the owner and the PID.
    pub carried: BTreeMap<u32, (u32, i32)>,
    /// `wield_obj_critter` of a carried item: who and the item's PID.
    pub put_on: Vec<(u32, i32)>,
    /// The first number `create_object_sid` gives an object; `None`: it makes
    /// none.
    pub makes_from: Option<u32>,
    /// What it made: (object, program).
    pub made: Vec<(u32, i32)>,
    /// `mod_request_map_update` calls (each schedules one map update).
    pub map_update_requests: u32,
    /// A map loaded from its saved state is being restored: the engine
    /// ignores `set_obj_visibility` until the load ends.
    pub restoring: bool,
    in_dialogue: bool,
    /// `kill_critter` calls: (object, animation).
    pub killed: Vec<(u32, i32)>,
    /// `critter_damage` calls. A lethal or armoured hit is the engine's; the
    /// host only notes that one was asked for.
    pub damaged: Vec<u32>,
    /// The same calls whole: who, how much, what kind.
    pub hits: Vec<(u32, i32, i32)>,
    /// `play_sfx`: the names.
    pub sounds: Vec<String>,
    /// `explosion`: hex, elevation, damage.
    pub explosions: Vec<(i32, i32, i32)>,
}

pub const DUDE: u32 = 1;

impl World {
    pub fn new(globals: usize, locals: usize) -> Self {
        let mut world = Self {
            globals: vec![0; globals],
            locals: vec![0; locals],
            hook_args: Vec::new(),
            map_index: 1,
            ..Self::default()
        };
        world.objects.insert(DUDE, Obj::default());
        world.stats.insert(4, 5);
        world
    }

    fn text(&self, list: i32, id: i32) -> String {
        if list == -2 && id == -2 {
            return "Done".into();
        }
        self.msgs
            .get(&list)
            .and_then(|m| m.get(&id))
            .cloned()
            .unwrap_or_else(|| format!("<missing {list}:{id}>"))
    }

    fn arg_text(&self, call: &HostCall, message: usize, list: usize) -> String {
        match call.text(message) {
            Some(text) => String::from_utf8_lossy(text).into_owned(),
            None => self.text(call.int(list), call.int(message)),
        }
    }

    fn random(&mut self, min: i32, max: i32) -> i32 {
        self.randoms.pop_front().unwrap_or(min).clamp(min, max)
    }

    /// The replies said so far.
    pub fn replies(&self) -> Vec<String> {
        self.transcript
            .iter()
            .filter_map(|e| match e {
                Event::Reply(t) => Some(t.clone()),
                _ => None,
            })
            .collect()
    }

    /// The texts of the options on offer.
    pub fn option_texts(&self) -> Vec<String> {
        self.options.iter().map(|(t, _)| t.clone()).collect()
    }
}

fn int(vm: &mut Vm, value: i32) -> Result<(), VmError> {
    vm.value_stack.push(Value::integer(value))
}

impl VmHost for World {
    fn extension(&mut self, opcode: u16, vm: &mut Vm) -> Result<(), VmError> {
        let call = extensions::decode_in(vm, &words(), opcode)?;
        let name = call.spec.name;
        let obj = |i: usize| call.uint(i);
        match name {
            "global_var" => {
                let v = *self
                    .globals
                    .get(call.int(0) as usize)
                    .expect("global in range");
                int(vm, v)?;
            }
            "set_global_var" => {
                let i = call.int(1) as usize;
                *self.globals.get_mut(i).expect("global in range") = call.int(0);
            }
            "local_var" => {
                let v = *self
                    .locals
                    .get(call.int(0) as usize)
                    .expect("local in range");
                int(vm, v)?;
            }
            "set_local_var" => {
                let i = call.int(1) as usize;
                *self.locals.get_mut(i).expect("local in range") = call.int(0);
            }
            "self_obj" => int(vm, self.self_obj as i32)?,
            "source_obj" => int(vm, self.source_obj as i32)?,
            "dude_obj" => int(vm, DUDE as i32)?,
            "random" => {
                let v = self.random(call.int(1), call.int(0));
                int(vm, v)?;
            }
            "has_skill" => int(vm, self.skills[call.int(0) as usize])?,
            "get_critter_stat" => int(vm, *self.stats.get(&call.int(0)).unwrap_or(&5))?,
            "get_pc_stat" => int(vm, 0)?,
            "game_time" => int(vm, self.game_time)?,
            "mod_get_hook_arg" => {
                let told = self.hook_args.get(call.int(0) as usize);
                int(vm, told.copied().unwrap_or(0))?;
            }
            "game_time_hour" => int(vm, (self.game_time / 36_000 % 24) * 100)?,
            "get_month" | "get_day" => int(vm, 1)?,
            "cur_map_index" => int(vm, self.map_index)?,
            "action_being_used" => int(vm, self.action)?,
            "fixed_param" => int(vm, self.fixed)?,
            "script_action" => int(vm, self.event)?,
            // Kind 1, selector 666: the object is not hidden.
            "has_trait" if (call.int(2), call.int(0)) == (1, 666) => {
                let shown = obj(1) == DUDE || self.objects.get(&obj(1)).is_some_and(|o| !o.hidden);
                int(vm, i32::from(shown))?;
            }
            // Selector 6: its team; the player's is 0, another's 99 as placed.
            "has_trait" if (call.int(2), call.int(0)) == (1, 6) => {
                let placed = if obj(1) == DUDE { 0 } else { 99 };
                int(vm, *self.teams.get(&obj(1)).unwrap_or(&placed))?;
            }
            "message_str" => {
                let text = self.text(call.int(1), call.int(0));
                let value = vm.intern(text.as_bytes())?;
                vm.value_stack.push(value)?;
            }
            "display_msg" => {
                let text = String::from_utf8_lossy(call.text(0).unwrap_or_default()).into_owned();
                self.transcript.push(Event::Display(text));
            }
            "float_msg" => {
                // The text operand is not resolved by the decoder (any
                // type): read the string here.
                let text = match call.text(1) {
                    Some(text) => text.to_vec(),
                    None => vm
                        .host_string(call.args[1].value)?
                        .map(<[u8]>::to_vec)
                        .unwrap_or_default(),
                };
                self.transcript
                    .push(Event::Float(String::from_utf8_lossy(&text).into_owned()));
            }
            "give_exp_points" => self.transcript.push(Event::Xp(call.int(0))),
            "script_overrides" => self.transcript.push(Event::Overrides),
            "start_gdialog" => {
                self.in_dialogue = true;
                self.transcript.push(Event::StartDialogue);
            }
            "gsay_start" => self.options.clear(),
            "gsay_reply" => {
                let text = self.arg_text(&call, 0, 1);
                self.options.clear();
                self.transcript.push(Event::Reply(text));
            }
            "gsay_option" | "giq_option" => {
                if name == "giq_option" && self.stats[&4] < call.int(4) {
                    return Ok(());
                }
                let text = self.arg_text(&call, 2, 3);
                self.options.push((text, call.uint(1)));
            }
            "gsay_end" => {
                if self.options.is_empty() {
                    self.options.push(("(end)".into(), 0));
                }
                vm.status.0 |= 0x20;
            }
            "end_dialogue" => {
                self.in_dialogue = false;
                self.transcript.push(Event::EndDialogue);
            }
            "gdialog_barter" => self.transcript.push(Event::Barter),
            "dialogue_system_enter" => self.transcript.push(Event::DialogueRequest(self.self_obj)),
            "tile_contains_pid_obj" => {
                let (pid, elevation, hex) = (call.int(0), call.int(1), call.int(2));
                let found = self
                    .objects
                    .iter()
                    .find(|(_, o)| o.pid == pid && o.elevation == elevation && o.hex == hex)
                    .map_or(0, |(id, _)| *id as i32);
                int(vm, found)?;
            }
            "set_obj_visibility" => {
                if self.restoring {
                } else if let Some(o) = self.objects.get_mut(&obj(1)) {
                    o.hidden = call.int(0) != 0;
                }
            }
            "obj_is_locked" => int(
                vm,
                i32::from(self.objects.get(&obj(0)).is_some_and(|o| o.locked)),
            )?,
            "obj_lock" | "obj_unlock" => {
                if let Some(o) = self.objects.get_mut(&obj(0)) {
                    o.locked = name == "obj_lock";
                }
            }
            // A locked one is refused, as the engine refuses it.
            "obj_open" | "obj_close" => {
                if let Some(o) = self.objects.get_mut(&obj(0)).filter(|o| !o.locked) {
                    o.open = name == "obj_open";
                }
            }
            "obj_is_open" => int(
                vm,
                i32::from(!self.one_frame && self.objects.get(&obj(0)).is_some_and(|o| o.open)),
            )?,
            "obj_is_carrying_obj_pid" => {
                let n = self.objects.get(&obj(1)).map_or(0, |o| {
                    o.inventory.iter().filter(|p| **p == call.int(0)).count()
                });
                int(vm, n as i32)?;
            }
            "critter_inven_obj" => {
                let hand = usize::try_from(call.int(0) - 1).ok();
                let held = hand.and_then(|h| self.hands.get(h)).copied().unwrap_or(0);
                int(vm, held as i32)?;
            }
            "party_member_obj" => {
                let of_pid = |o: &&u32| self.objects.get(o).is_some_and(|x| x.pid == call.int(0));
                let member = self.party.iter().find(of_pid).copied().unwrap_or(0);
                int(vm, member as i32)?;
            }
            "obj_pid" => int(vm, self.objects.get(&obj(0)).map_or(-1, |o| o.pid))?,
            "tile_num" => int(vm, self.objects.get(&obj(0)).map_or(-1, |o| o.hex))?,
            "elevation" => int(vm, self.objects.get(&obj(0)).map_or(0, |o| o.elevation))?,
            "critter_state" => {
                let dead = self.objects.get(&obj(0)).is_some_and(|o| o.dead);
                int(vm, i32::from(dead))?;
            }
            "anim_busy" => int(vm, i32::from(self.set_off))?,
            "combat_is_initialized" => int(vm, i32::from(self.combat))?,
            // As the engine: the hidden flag does not stop perception.
            "obj_can_see_obj" => int(vm, i32::from(self.can_see))?,
            // The team: the player's 0, everybody else's the default.
            "has_trait" if (call.int(2), call.int(0)) == (1, 6) => {
                int(vm, if obj(1) == DUDE { 0 } else { 99 })?;
            }
            "tile_distance_objs" => int(vm, self.objs_distance.unwrap_or(5))?,
            "tile_distance" => {
                let d =
                    vault_formats::geometry::HexGrid::lattice_distance(call.int(1), call.int(0))
                        .unwrap_or(9999);
                int(vm, d)?;
            }
            // The engine takes no attack while a talk window is open.
            "attack_setup" if self.in_dialogue => {}
            "animate_move_obj_to_tile" => {
                self.set_off = true;
                self.transcript.push(Event::Move(call.int(1)));
            }
            "attack_setup" => {
                self.attacks.push((obj(1), obj(0)));
                self.transcript.push(Event::Attack);
            }
            "use_obj" => self.used.push(obj(0)),
            "obj_carrying_pid_obj" => {
                // A carried item stands for itself: an id from its PID.
                let carried = self
                    .objects
                    .get(&obj(1))
                    .is_some_and(|o| o.inventory.contains(&call.int(0)));
                int(vm, if carried { 1_000_000 + call.int(0) } else { 0 })?;
            }
            "rm_mult_objs_from_inven" => {
                let (owner, item, count) = (obj(2), call.int(1), call.int(0));
                let mut removed = 0;
                if let Some(o) = self.objects.get_mut(&owner) {
                    for _ in 0..count {
                        if let Some(i) = o.inventory.iter().position(|p| 1_000_000 + *p == item) {
                            o.inventory.remove(i);
                            removed += 1;
                        }
                    }
                }
                int(vm, removed)?;
            }
            "critter_add_trait" => {
                if (call.int(2), call.int(1)) == (1, 6) {
                    self.teams.insert(obj(3), call.int(0));
                }
                int(vm, -1)?;
            }
            "add_timer_event" => self.timers.push((obj(2), call.int(1), call.int(0))),
            "move_to" => {
                if let Some(o) = self.objects.get_mut(&obj(2)) {
                    o.hex = call.int(1);
                    o.elevation = call.int(0);
                }
                int(vm, 0)?;
            }
            // Beside the wanted hex; with none free, on hex 0 as the engine
            // leaves it.
            "critter_attempt_placement" => {
                let crowded = self.crowded || self.refusals > 0;
                self.refusals = self.refusals.saturating_sub(1);
                if let Some(o) = self.objects.get_mut(&obj(2)) {
                    o.hex = if crowded { 0 } else { call.int(1) + 1 };
                    o.elevation = call.int(0);
                }
                int(vm, if crowded { -1 } else { 0 })?;
            }
            "load_map" => self.map_loads.push((call.int(1), call.int(0))),
            "override_map_start" => {
                let start = (call.int(3), call.int(2), call.int(1), call.int(0));
                self.map_starts.push(start);
                if let Some(o) = self.objects.get_mut(&DUDE) {
                    o.hex = start.1 * 200 + start.0;
                    o.elevation = start.2;
                }
            }
            "mod_reader_open" => {
                let id = match call.text(1) {
                    Some(text) => text.to_vec(),
                    None => vm
                        .host_string(call.args[1].value)?
                        .map(<[u8]>::to_vec)
                        .unwrap_or_default(),
                };
                let id = String::from_utf8_lossy(&id).into_owned();
                self.readers_opened.push((id, obj(0)));
                let overridden = self.transcript.contains(&Event::Overrides);
                self.overridden_at_reader.push(overridden);
                self.reader_globals.push(self.globals.clone());
                for (g, v) in self.reader_effects.pop_front().unwrap_or_default() {
                    self.globals[g] = v;
                }
                let result = self.reader_results.pop_front().unwrap_or(-1);
                int(vm, result)?;
            }
            "mod_reader_last" => {
                let value = vm.intern(self.reader_last.as_bytes())?;
                vm.value_stack.push(value)?;
            }
            "mod_reader_exists" => int(vm, 1)?,
            "mod_request_map_update" => {
                self.map_update_requests += 1;
                int(vm, 1)?;
            }
            // Below 1 the engine only sets the dead state.
            "critter_heal" => {
                if let Some(o) = self.objects.get_mut(&obj(1)) {
                    o.hurt = (o.hurt - call.int(0)).max(0);
                    o.dead |= o.hurt >= HIT_POINTS;
                }
                int(vm, 0)?;
            }
            // Nothing is made unless the test asks for it.
            "create_object_sid" => {
                let mut made = 0;
                // While a saved map loads the engine makes none.
                if let Some(first) = self.makes_from.filter(|_| !self.restoring) {
                    made = first + self.made.len() as u32;
                    let object = Obj {
                        pid: call.int(3),
                        hex: call.int(2),
                        elevation: call.int(1),
                        ..Obj::default()
                    };
                    self.objects.insert(made, object);
                    self.made.push((made, call.int(0)));
                }
                int(vm, made as i32)?;
            }
            "tile_num_in_direction" => {
                let (from, steps) = (call.int(2), call.int(0));
                let to = vault_formats::geometry::HexGrid::step(from, call.int(1) as u8, steps);
                int(vm, to.unwrap_or(-1))?;
            }
            // The body; its queued events go (SPEC-007), its script stays.
            // On the running object the program stops for good (SPEC-005
            // section 3.2).
            "kill_critter" => {
                self.killed.push((obj(1), call.int(0)));
                self.timers.retain(|t| t.0 != obj(1));
                if let Some(o) = self.objects.get_mut(&obj(1)) {
                    o.dead = true;
                }
                if obj(1) == self.self_obj {
                    vm.stop_self();
                }
            }
            "critter_damage" => {
                self.damaged.push(obj(2));
                self.hits.push((obj(2), call.int(1), call.int(0)));
            }
            "play_sfx" => {
                let name = String::from_utf8_lossy(call.text(0).unwrap_or_default());
                self.sounds.push(name.into_owned());
            }
            "explosion" => {
                let at = (call.int(2), call.int(1), call.int(0));
                self.explosions.push(at);
            }
            // The next critter on a hex: the player and whoever has a
            // critter's PID.
            "metarule3" if call.int(3) == 106 => {
                let (hex, elevation, after) = (call.int(2), call.int(1), call.int(0));
                let next = self.objects.iter().find(|(id, o)| {
                    (**id == DUDE || o.pid >> 24 == 1)
                        && (o.hex, o.elevation) == (hex, elevation)
                        && **id as i32 > after
                });
                int(vm, next.map_or(0, |(id, _)| *id as i32))?;
            }
            // The way whose next hex is the nearest to the goal.
            "rotation_to_tile" => {
                use vault_formats::geometry::HexGrid;
                let (from, to) = (call.int(1), call.int(0));
                let far = |side: &u8| {
                    let next = HexGrid::step(from, *side, 1).unwrap_or(-1);
                    HexGrid::lattice_distance(next, to).unwrap_or(i32::MAX)
                };
                int(vm, (0..6u8).min_by_key(far).map_or(0, i32::from))?;
            }
            "party_remove" => self.party.retain(|o| *o != obj(0)),
            "destroy_object" => {
                self.objects.remove(&obj(0));
            }
            // The thing leaves the map.
            "add_mult_objs_to_inven" => {
                let item = self.objects.remove(&obj(1)).map_or(0, |o| o.pid);
                self.given.push((obj(2), item, call.int(0)));
                self.carried.insert(obj(1), (obj(2), item));
            }
            // Only what somebody carries.
            "wield_obj_critter" => {
                if let Some((who, item)) = self.carried.get(&obj(0))
                    && *who == obj(1)
                {
                    self.put_on.push((*who, *item));
                }
            }
            "debug_msg"
            | "game_ui_disable"
            | "game_ui_enable"
            | "move_obj_inven_to_obj"
            | "anim" => {}
            other => return Err(VmError::Host(format!("test host: {other} not implemented"))),
        }
        Ok(())
    }

    fn export_variable(&mut self, _owner: u32, name: &[u8]) -> Result<(), VmError> {
        self.exports.entry(name.to_ascii_lowercase()).or_insert(0);
        Ok(())
    }

    fn fetch_variable(&mut self, name: &[u8]) -> Result<ExternalValue, VmError> {
        self.exports
            .get(&name.to_ascii_lowercase())
            .map(|v| ExternalValue::Value(Value::integer(*v)))
            .ok_or_else(|| VmError::Symbol(String::from_utf8_lossy(name).into()))
    }

    fn store_variable(&mut self, name: &[u8], value: ExternalValue) -> Result<(), VmError> {
        let slot = self
            .exports
            .get_mut(&name.to_ascii_lowercase())
            .ok_or_else(|| VmError::Symbol(String::from_utf8_lossy(name).into()))?;
        if let ExternalValue::Value(v) = value {
            *slot = v.payload as i32;
        }
        Ok(())
    }
}

/// One program instance.
pub struct Instance {
    pub vm: Vm,
}

fn run(vm: &mut Vm, world: &mut World) -> RunOutcome {
    for _ in 0..10_000 {
        match vm.run(world, 1000) {
            Ok(_) if vm.self_stopped() => return RunOutcome::Yielded,
            Ok(RunOutcome::Budget) => {}
            Ok(outcome) => return outcome,
            Err(error) => panic!("VM error: {error}"),
        }
    }
    panic!("the program did not finish");
}

impl Instance {
    /// Loads a program and runs its initial stream (which runs `start`).
    pub fn load(name: &str, bytes: &[u8], world: &mut World) -> Self {
        let program = assert_program_ok(name, bytes);
        let mut vm = Vm::new(program);
        let outcome = run(&mut vm, world);
        assert_eq!(outcome, RunOutcome::Ended, "{name}: the initial stream");
        Self { vm }
    }

    fn index(&self, name: &str) -> usize {
        self.vm
            .program
            .find_procedure(name.as_bytes(), true)
            .filter(|i| *i != 0)
            .unwrap_or(1)
    }

    /// Whether the program has the procedure.
    pub fn has(&self, name: &str) -> bool {
        self.vm
            .program
            .find_procedure(name.as_bytes(), true)
            .is_some()
    }

    /// A host call of a procedure by name (index 1 when it is missing).
    pub fn call(&mut self, world: &mut World, name: &str) -> RunOutcome {
        let index = self.index(name);
        // A test's `fixed = 1` stands for the tick now due: the newest one
        // this object asked for, or the first number when it asked for none.
        let fixed = world.fixed;
        if name == "timed_event_p_proc" && fixed == 1 {
            let own = world.self_obj;
            let newest = world.timers.iter().rev().find(|t| t.0 == own);
            world.fixed = newest.map_or(0x20_0000, |t| t.2);
        }
        let outcome = self.call_index(world, index);
        world.fixed = fixed;
        outcome
    }

    fn call_index(&mut self, world: &mut World, index: usize) -> RunOutcome {
        world.set_off = false;
        if self.vm.self_stopped() {
            // SPEC-006 section 3.7: skipped, with no effect.
            return RunOutcome::Yielded;
        }
        self.vm.prepare_host_call(index, true).expect("host call");
        run(&mut self.vm, world)
    }

    /// Chooses option `i` of the dialogue on offer (SPEC-006 section 3.9).
    /// Returns whether the dialogue goes on.
    pub fn choose(&mut self, world: &mut World, i: usize) -> bool {
        let (_, procedure) = world.options[i].clone();
        world.options.clear();
        if procedure != 0 {
            let outcome = self.call_index(world, procedure as usize);
            assert_eq!(outcome, RunOutcome::Yielded, "a callback returns");
            if !world.options.is_empty() {
                return true;
            }
        }
        self.vm.status.0 &= !0x20;
        let outcome = run(&mut self.vm, world);
        assert_eq!(outcome, RunOutcome::Yielded, "talk returns after the loop");
        false
    }

    /// Chooses the option whose text contains `text`.
    pub fn choose_text(&mut self, world: &mut World, text: &str) -> bool {
        let i = world
            .options
            .iter()
            .position(|(t, _)| t.contains(text))
            .unwrap_or_else(|| panic!("no option {text:?} in {:?}", world.option_texts()));
        self.choose(world, i)
    }
}

/// The town's PIDs, made up for the tests.
pub fn town_pid(base: u32) -> u32 {
    match base {
        forms::MARKER => 0x0200_0001,
        forms::DOOR => 0x0200_0002,
        forms::TERMINAL => 0x0200_0003,
        forms::NOTE => 0x0000_0004,
        forms::KEY => 0x0000_0005,
        other => 0x0100_0000 + other,
    }
}

/// The town's facts: its placement with PIDs, the key's PID, the door's
/// script.
pub fn town_facts(reversed: bool) -> LowerFacts {
    let mut facts = LowerFacts::of_slice(&testkit::slice(reversed));
    for object in &mut facts.placement.objects {
        let base = object.base.as_ref().map(local_id).unwrap_or(0);
        object.pid = Some(town_pid(base));
    }
    facts
        .pids
        .insert(testkit::key(forms::KEY), town_pid(forms::KEY));
    facts.base_scripts.insert(
        testkit::key(forms::DOOR),
        SimId::of(SimKind::Script, &testkit::key(forms::DOOR_SCRIPT)),
    );
    facts
}

/// The local id of a town form key.
pub fn local_id(key: &FormKey) -> u32 {
    key.as_str()
        .rsplit_once(':')
        .and_then(|(_, id)| u32::from_str_radix(id, 16).ok())
        .unwrap_or(0)
}

/// The world objects of the town's placement.
pub fn town_objects(world: &mut World, facts: &LowerFacts) {
    for object in &facts.placement.objects {
        world.objects.insert(
            object.object_id.unwrap_or(0) + 100,
            Obj {
                pid: object.pid.unwrap_or(0) as i32,
                hex: object.hex as i32,
                elevation: i32::from(object.elevation),
                hidden: object.hidden,
                locked: object.lock.is_some(),
                ..Obj::default()
            },
        );
    }
}

/// Reads a generated message file into the world as list `list`.
pub fn load_messages(world: &mut World, list: i32, bytes: &[u8]) {
    let catalog = vault_formats::MsgCatalog::parse_strict(bytes).expect("message file parses");
    let mut out = BTreeMap::new();
    for (id, message) in catalog.entries() {
        out.insert(*id, String::from_utf8_lossy(&message.text).into_owned());
    }
    world.msgs.insert(list, out);
}
