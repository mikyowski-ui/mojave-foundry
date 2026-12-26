//! The test-story state probe (`emit::probe`) against the pinned engine's
//! loader, stack model and machine (`vault-vm`, a dev-dependency): it
//! loads under the word sets the engine gives a mod layer's script, and
//! run on a small host it writes the lines `story::evidence` reads.

use std::collections::{BTreeMap, VecDeque};

use emit::look::{
    CUE_SCAN, LOOK_SCAN, Look, LookGroup, LookReader, LookSpec, MERCHANT, MERCHANT_TABLE, OBJECTS,
    PLAYER_TABLE, look_program,
};
use emit::probe::{
    COUNT_SCAN, DAMAGE_PROCEDURE, EquipSet, FLAG_HIDDEN, NO_SLOT, PROBE_SCAN, ProbeLine, ProbeSpec,
    SkillSet, TURN_PROCEDURE, parse_line_in, probe_program,
};
use vault_vm::extensions::{self, PushKind};
use vault_vm::stack_check::{self, Table};
use vault_vm::{ExternalValue, IntProgram, RunOutcome, Value, Vm, VmError, VmHost, WordSet};

fn words() -> WordSet {
    WordSet::FALLOUT2.with_mods(true)
}

/// The words a mod layer's script loads under in the engine's sfall mode.
fn sfall_words() -> WordSet {
    WordSet::FALLOUT2_SFALL.with_mods(true)
}

fn load(bytes: &[u8], words: &WordSet) -> IntProgram {
    let program = IntProgram::parse_in(bytes, words, false).expect("the loader takes it");
    let findings = stack_check::check(
        "probe.int",
        &program,
        &Table::new(words.clone()),
        stack_check::exceptions(words),
    );
    assert!(findings.is_empty(), "{findings:?}");
    program
}

#[test]
fn the_probe_loads_and_the_stack_model_finds_nothing() {
    for spec in [
        ProbeSpec::default(),
        ProbeSpec {
            globals: vec![0, 1, 2457],
            items: vec![41, 0x0000_0300],
            skills: vec![12, 0],
            sets: vec![
                Vec::new(),
                vec![
                    SkillSet {
                        skill: 12,
                        value: 100,
                    },
                    SkillSet { skill: 9, value: 5 },
                ],
            ],
            areas: vec![0, 49],
            current_area: true,
            hour: true,
            or_bits: vec![Vec::new(), vec![(12, 0x8000_0002), (13, 1)]],
            ..ProbeSpec::default()
        },
    ] {
        let bytes = probe_program(&spec).unwrap();
        let program = load(&bytes, &words());
        let names: Vec<&[u8]> = program
            .procedures()
            .iter()
            .map(|p| p.name.as_slice())
            .collect();
        assert_eq!(
            names,
            [
                b"root".as_slice(),
                b"start",
                b"on_key",
                DAMAGE_PROCEDURE.as_bytes()
            ]
        );
        // The plain probe also loads in sfall mode.
        load(&bytes, &sfall_words());
    }
}

#[test]
fn a_probe_that_reads_objects_needs_sfall_mode() {
    let spec = ProbeSpec {
        objects: vec![vec![7]],
        ..ProbeSpec::default()
    };
    let bytes = probe_program(&spec).unwrap();
    assert!(IntProgram::parse_in(&bytes, &words(), false).is_err());
    load(&bytes, &sfall_words());
}

/// One placed object of the host's world.
#[derive(Debug, Clone, Copy)]
struct Placed {
    id: u32,
    pid: i32,
    flags: i32,
    elevation: i32,
    hex: i32,
}

/// A host with the player on map 151 (elevation 0, hex 19501), area 49
/// known and area 0 not, and three placed objects.
struct Host {
    words: WordSet,
    hook: [i32; 8],
    game_mode: i32,
    log: Vec<String>,
    areas: BTreeMap<i32, i32>,
    current_area: i32,
    /// By object reference (the VM's handle), which is not the map id.
    objects: BTreeMap<u32, Placed>,
    lists: BTreeMap<i32, VecDeque<u32>>,
    next_list: i32,
    /// The player's inventory by object reference: PID, armour, slot
    /// (`NO_SLOT`, 0 worn, 1 right hand, 2 left hand).
    carried: BTreeMap<u32, (i32, bool, i32)>,
    /// What `wield_obj_critter` and `unwield_slot` were asked, in order.
    calls: Vec<String>,
    /// The game's globals that were ever set, by index.
    globals: BTreeMap<i32, i32>,
    /// The player's hit points and their maximum, and the hook's returns
    /// as (index, value).
    hp: i32,
    max_hp: i32,
    returns: Vec<(i32, i32)>,
}

impl Host {
    fn new() -> Self {
        let objects = [
            (
                0x100,
                Placed {
                    id: 7,
                    pid: 0x0100_0001,
                    flags: 0,
                    elevation: 0,
                    hex: 20_100,
                },
            ),
            (
                0x101,
                Placed {
                    id: 8,
                    pid: 0x0100_0002,
                    flags: FLAG_HIDDEN | 0x10,
                    elevation: 0,
                    hex: 20_104,
                },
            ),
            (
                0x102,
                Placed {
                    id: 1 << 20,
                    pid: 0x0200_0003,
                    flags: 0,
                    elevation: 1,
                    hex: 18_000,
                },
            ),
        ]
        .into_iter()
        .collect();
        Self {
            words: sfall_words(),
            hook: [1, PROBE_SCAN, 0, 0, 0, 0, 0, 0],
            game_mode: 0,
            log: Vec::new(),
            areas: [(0, 0), (49, 1)].into_iter().collect(),
            current_area: 49,
            objects,
            lists: BTreeMap::new(),
            next_list: 0,
            carried: BTreeMap::new(),
            calls: Vec::new(),
            globals: BTreeMap::new(),
            hp: 30,
            max_hp: 40,
            returns: Vec::new(),
        }
    }
}

impl VmHost for Host {
    fn extension(&mut self, opcode: u16, vm: &mut Vm) -> Result<(), VmError> {
        let call = extensions::decode_in(vm, &self.words, opcode)?;
        let n = call.args.len();
        // Operands in call order (the first pushed first).
        let ops: Vec<i32> = (0..n).rev().map(|i| call.int(i)).collect();
        let value: Option<i32> = match call.spec.name {
            "mod_get_hook_arg" => Some(self.hook[ops[0] as usize]),
            "mod_log" => {
                let text = vm.host_string(call.args[0].value)?.unwrap_or_default();
                self.log.push(String::from_utf8_lossy(text).into_owned());
                None
            }
            "dude_obj" => Some(1),
            "get_critter_stat" if ops[1] == 7 => Some(self.max_hp),
            // The engine gives nothing past stat 34.
            "get_critter_stat" if ops[1] == 35 => Some(0),
            "critter_heal" => {
                self.hp = (self.hp + ops[1]).min(self.max_hp);
                Some(0)
            }
            "mod_set_hook_return" => {
                self.returns.push((ops[0], ops[1]));
                None
            }
            "obj_name" => {
                let name = format!("it{}", ops[0]);
                let v = vm.intern(name.as_bytes())?;
                vm.value_stack.push(v)?;
                return Ok(());
            }
            "cur_map_index" => Some(151),
            "elevation" => Some(0),
            "tile_num" => Some(19_501),
            "global_var" => Some(self.globals.get(&ops[0]).copied().unwrap_or(0)),
            "set_global_var" => {
                self.globals.insert(ops[0], ops[1]);
                None
            }
            // Only the player carries anything here.
            "obj_is_carrying_obj_pid" if ops[0] != 1 => Some(0),
            "obj_is_carrying_obj_pid" => Some(
                self.carried
                    .values()
                    .filter(|(pid, _, _)| *pid == ops[1])
                    .count() as i32,
            ),
            "mod_game_mode" => Some(self.game_mode),
            "active_hand" | "game_ui_is_disabled" => Some(0),
            // The hidden object is a locked, closed, dead critter.
            "obj_type" => Some(i32::from(self.objects.contains_key(&(ops[0] as u32)))),
            "obj_is_locked" | "critter_state" => Some(1),
            "obj_is_open" => Some(0),
            "get_proto_data" => Some(0),
            "critter_inven_obj" => {
                assert_eq!(ops[0], 1, "the player");
                // The engine gives the player's worn armour and active hand
                // (the left one here) only.
                Some(if ops[1] == 1 {
                    0
                } else {
                    self.carried
                        .iter()
                        .find(|(_, (_, _, slot))| *slot == ops[1])
                        .map_or(0, |(h, _)| *h as i32)
                })
            }
            "obj_pid" => Some(match self.objects.get(&(ops[0] as u32)) {
                Some(placed) => placed.pid,
                None => self.carried.get(&(ops[0] as u32)).expect("an item").0,
            }),
            "obj_carrying_pid_obj" => Some(
                self.carried
                    .iter()
                    .find(|(_, (pid, _, _))| *pid == ops[1])
                    .map_or(0, |(h, _)| *h as i32),
            ),
            "wield_obj_critter" => {
                assert_eq!(ops[0], 1, "the player");
                self.calls.push(format!("wield {:#x}", ops[1]));
                let armour = self.carried.get(&(ops[1] as u32)).expect("carried").1;
                let slot = if armour { 0 } else { 2 };
                for item in self.carried.values_mut() {
                    if item.2 == slot {
                        item.2 = NO_SLOT;
                    }
                }
                self.carried.get_mut(&(ops[1] as u32)).expect("carried").2 = slot;
                None
            }
            "has_skill" => Some(10),
            "metarule" if ops[0] == 17 => Some(self.areas.get(&ops[1]).copied().unwrap_or(0)),
            "metarule3" if ops[0] == 111 => Some(self.current_area),
            "list_begin" => {
                assert_eq!(ops[0], 9, "every placed object");
                self.next_list += 1;
                self.lists
                    .insert(self.next_list, self.objects.keys().copied().collect());
                Some(self.next_list)
            }
            "list_next" => Some(
                self.lists
                    .get_mut(&ops[0])
                    .and_then(VecDeque::pop_front)
                    .unwrap_or(0) as i32,
            ),
            "game_time" => Some(302_400),
            "list_end" => {
                self.lists.remove(&ops[0]);
                None
            }
            "sfall_func2"
                if vm.host_string(call.args[2].value)?.map(<[u8]>::to_vec)
                    == Some(b"unwield_slot".to_vec()) =>
            {
                assert_eq!(ops[1], 1, "the player");
                self.calls.push(format!("unwield_slot {}", ops[2]));
                for item in self.carried.values_mut() {
                    if item.2 == ops[2] {
                        item.2 = NO_SLOT;
                    }
                }
                Some(0)
            }
            "sfall_func2"
                if vm.host_string(call.args[2].value)?.map(<[u8]>::to_vec)
                    == Some(b"critter_inven_obj2".to_vec()) =>
            {
                assert_eq!(ops[1], 1, "the player");
                Some(
                    self.carried
                        .iter()
                        .find(|(_, (_, _, slot))| *slot == ops[2])
                        .map_or(0, |(h, _)| *h as i32),
                )
            }
            // The player on elevation 0, object id 18000; nobody (handle 0)
            // reads 0; a critter's hit points.
            "sfall_func2" if ops[1] == 0 => Some(0),
            "sfall_func2" if ops[1] == 1 && ops[2] == 0x28 => Some(0),
            "sfall_func2" if ops[1] == 1 && ops[2] == 0 => Some(18_000),
            "sfall_func2" if self.objects.contains_key(&(ops[1] as u32)) && ops[2] == 0x58 => {
                Some(12)
            }
            // The team of anyone placed is 44; object 7's target the player.
            "has_trait" => {
                assert_eq!((ops[0], ops[2]), (1, 6), "an object's team");
                Some(if ops[1] == 1 { 0 } else { 44 })
            }
            "get_last_attacker" => Some(i32::from(ops[0] == 0x100)),
            "get_weapon_ammo_count" => Some(5),
            // The player's current hit points.
            "sfall_func2" if ops[1] == 1 && ops[2] == 0x58 => Some(self.hp),
            // And its action points.
            "sfall_func2" if ops[1] == 1 && ops[2] == 0x40 => Some(7),
            "sfall_func2" => {
                // The name, read as the engine reads an sfall function's.
                let name = vm.host_string(call.args[2].value)?.map(<[u8]>::to_vec);
                assert_eq!(name.as_deref(), Some(b"get_object_data".as_slice()));
                let Some(object) = self.objects.get(&(ops[1] as u32)) else {
                    assert!(self.carried.contains_key(&(ops[1] as u32)), "a live object");
                    assert!(matches!(ops[2], 0 | 0x24), "an item's flags or id");
                    let id = if ops[2] == 0 { 900 } else { 0 };
                    vm.value_stack.push(Value::integer(id))?;
                    return Ok(());
                };
                Some(match ops[2] {
                    0x00 => object.id as i32,
                    0x04 => object.hex,
                    0x24 => object.flags,
                    0x28 => object.elevation,
                    0x64 => object.pid,
                    other => panic!("offset {other:#x}"),
                })
            }
            other => panic!("the probe called {other}"),
        };
        match (call.spec.push, value) {
            (PushKind::None, _) => {}
            (PushKind::Text, _) => {
                let v = vm.intern(b"")?;
                vm.value_stack.push(v)?;
            }
            (_, v) => vm.value_stack.push(Value::integer(v.unwrap_or(0)))?,
        }
        Ok(())
    }

    fn export_variable(&mut self, _owner: u32, _name: &[u8]) -> Result<(), VmError> {
        Ok(())
    }

    fn fetch_variable(&mut self, _name: &[u8]) -> Result<ExternalValue, VmError> {
        Ok(ExternalValue::Value(Value::integer(0)))
    }

    fn store_variable(&mut self, _name: &[u8], _value: ExternalValue) -> Result<(), VmError> {
        Ok(())
    }
}

fn run(vm: &mut Vm, host: &mut Host) -> RunOutcome {
    for _ in 0..10_000 {
        match vm.run(host, 1000) {
            Ok(RunOutcome::Budget) => {}
            Ok(outcome) => return outcome,
            Err(error) => panic!("VM error: {error}"),
        }
    }
    panic!("the probe did not finish");
}

/// Loads the probe, runs its initial stream, then `presses` presses of
/// the probe key; the parsed lines.
fn presses(spec: &ProbeSpec, host: &mut Host, presses: u32) -> Vec<ProbeLine> {
    let program = load(&probe_program(spec).unwrap(), &host.words.clone());
    let mut vm = Vm::new(program);
    assert_eq!(run(&mut vm, host), RunOutcome::Ended);
    let index = vm
        .program
        .find_procedure(b"on_key", true)
        .expect("the hook procedure");
    for _ in 0..presses {
        vm.prepare_host_call(index, true).unwrap();
        run(&mut vm, host);
    }
    let mut press = None;
    host.log
        .iter()
        .map(|l| {
            let line =
                parse_line_in(l, press).unwrap_or_else(|| panic!("an unparsed probe line: {l}"));
            if let ProbeLine::Begin(n) = line {
                press = Some(n);
            }
            line
        })
        .collect()
}

#[test]
fn objects_areas_and_the_current_area_are_read_on_their_presses() {
    let spec = ProbeSpec {
        areas: vec![0, 49],
        current_area: true,
        // Press 1 reads nothing; press 2 the shown, hidden and absent ids.
        objects: vec![Vec::new(), vec![7, 8, 9, 1 << 20]],
        ..ProbeSpec::default()
    };
    let mut host = Host::new();
    let lines = presses(&spec, &mut host, 2);
    // The press scans the objects once: the found ones come in the order
    // of the world's list, the ones no object held after them; by id here.
    let mut objects: Vec<&ProbeLine> = lines
        .iter()
        .filter(|l| matches!(l, ProbeLine::Object { .. }))
        .collect();
    objects.sort_by_key(|l| match l {
        ProbeLine::Object { id, .. } => *id,
        _ => 0,
    });
    assert_eq!(
        objects,
        [
            &ProbeLine::Object {
                press: 2,
                id: 7,
                found: true,
                pid: 0x0100_0001,
                flags: 0,
                elevation: 0,
                hex: 20_100
            },
            &ProbeLine::Object {
                press: 2,
                id: 8,
                found: true,
                pid: 0x0100_0002,
                flags: FLAG_HIDDEN | 0x10,
                elevation: 0,
                hex: 20_104
            },
            &ProbeLine::Object {
                press: 2,
                id: 9,
                found: false,
                pid: 0,
                flags: 0,
                elevation: -1,
                hex: -1
            },
            &ProbeLine::Object {
                press: 2,
                id: 1 << 20,
                found: true,
                pid: 0x0200_0003,
                flags: 0,
                elevation: 1,
                hex: 18_000
            },
        ]
    );
    for press in [1, 2] {
        assert!(lines.contains(&ProbeLine::Area {
            press,
            area: 0,
            known: 0
        }));
        assert!(lines.contains(&ProbeLine::Area {
            press,
            area: 49,
            known: 1
        }));
        assert!(lines.contains(&ProbeLine::CurrentArea { press, area: 49 }));
        assert!(lines.contains(&ProbeLine::Map {
            press,
            map: 151,
            elevation: 0,
            hex: 19_501
        }));
    }
    // Every list the probe began, it ended.
    assert!(host.lists.is_empty());
    // A key other than the probe's reads nothing.
    let mut other = Host::new();
    other.hook[1] = 30;
    assert!(presses(&spec, &mut other, 1).is_empty());
}

/// After a load the count is brought back with a key that does no deed: what
/// a press gave is in the loaded game already.
#[test]
fn a_press_that_is_only_counted_does_nothing_else() {
    let spec = |counts_over| ProbeSpec {
        or_bits: vec![vec![(12, 1)], vec![(12, 2)], vec![(12, 4)]],
        counts_over,
        ..ProbeSpec::default()
    };
    let play = |counts_over| {
        let mut host = Host::new();
        host.globals = [(12, 0)].into_iter().collect();
        let program = load(
            &probe_program(&spec(counts_over)).unwrap(),
            &host.words.clone(),
        );
        let mut vm = Vm::new(program);
        assert_eq!(run(&mut vm, &mut host), RunOutcome::Ended);
        let index = vm.program.find_procedure(b"on_key", true).unwrap();
        for scan in [COUNT_SCAN, COUNT_SCAN, PROBE_SCAN] {
            host.hook = [1, scan, 0, 0, 0, 0, 0, 0];
            vm.prepare_host_call(index, true).unwrap();
            run(&mut vm, &mut host);
        }
        let begun = host
            .log
            .iter()
            .filter_map(|l| match parse_line_in(l, None) {
                Some(ProbeLine::Begin(n)) => Some(n),
                _ => None,
            });
        (host.globals[&12], begun.collect::<Vec<_>>())
    };
    assert_eq!(play(true), (4, vec![3]));
    // Without a load in the scenario the program does not know the key.
    assert_eq!(play(false), (1, vec![1]));
}

/// A quest's done stages are bits of one global: a press that marks some
/// leaves what the game had set.
#[test]
fn a_press_that_adds_bits_leaves_the_other_bits_alone() {
    let spec = ProbeSpec {
        // Press 1 adds a bit that is clear and one already set, and the
        // top bit of a second global; press 2 adds nothing.
        or_bits: vec![vec![(12, 0b0110), (13, 0x8000_0000)]],
        ..ProbeSpec::default()
    };
    let mut host = Host::new();
    host.globals = [(12, 0b0101), (13, 1), (14, 9)].into_iter().collect();
    presses(&spec, &mut host, 2);
    assert_eq!(
        host.globals,
        [(12, 0b0111), (13, 0x8000_0001_u32 as i32), (14, 9)]
            .into_iter()
            .collect()
    );
}

#[test]
fn items_are_put_on_and_taken_off_and_their_slots_read() {
    // Armour of PID 890 and a weapon of PID 41 carried; PID 77 not.
    let spec = ProbeSpec {
        equipped: vec![41, 890],
        equips: vec![
            vec![
                EquipSet { pid: 890, on: true },
                EquipSet { pid: 41, on: true },
                EquipSet { pid: 77, on: true },
            ],
            // Already on: nothing asked.
            vec![EquipSet { pid: 890, on: true }],
            vec![
                EquipSet {
                    pid: 890,
                    on: false,
                },
                EquipSet { pid: 77, on: false },
            ],
        ],
        ..ProbeSpec::default()
    };
    assert!(spec.needs_sfall());
    let mut host = Host::new();
    host.carried.insert(0x200, (890, true, NO_SLOT));
    host.carried.insert(0x201, (41, false, NO_SLOT));
    let lines = presses(&spec, &mut host, 4);
    let equips: Vec<&ProbeLine> = lines
        .iter()
        .filter(|l| matches!(l, ProbeLine::Equip { .. }))
        .collect();
    let eq = |press, pid, on, before, after| ProbeLine::Equip {
        press,
        pid,
        on,
        before,
        after,
    };
    assert_eq!(
        equips,
        [
            &eq(1, 890, true, NO_SLOT, 0),
            &eq(1, 41, true, NO_SLOT, 2),
            &eq(1, 77, true, NO_SLOT, NO_SLOT),
            &eq(2, 890, true, 0, 0),
            &eq(3, 890, false, 0, NO_SLOT),
            &eq(3, 77, false, NO_SLOT, NO_SLOT),
        ]
    );
    assert_eq!(
        host.calls,
        ["wield 0x200", "wield 0x201", "unwield_slot 0"],
        "only what is carried and not on yet is wielded; only what is on is taken off"
    );
    let slot = |press, pid, slot| ProbeLine::Equipped { press, pid, slot };
    for (press, armour) in [(1, 0), (2, 0), (3, NO_SLOT), (4, NO_SLOT)] {
        assert!(lines.contains(&slot(press, 890, armour)), "{lines:?}");
        assert!(lines.contains(&slot(press, 41, 2)));
    }
    // The reads come after the press's changes.
    let first_read = lines
        .iter()
        .position(|l| matches!(l, ProbeLine::Equipped { press: 1, .. }))
        .unwrap();
    let last_change = lines
        .iter()
        .rposition(|l| matches!(l, ProbeLine::Equip { press: 1, .. }))
        .unwrap();
    assert!(last_change < first_read);
}

/// One look of a run whose step has a container and an item, with the
/// barter screen open, and what the player's slots and lists hold.
#[test]
fn a_look_writes_what_a_played_step_needs() {
    let spec = LookSpec {
        steps: vec![
            LookGroup::default(),
            LookGroup {
                objects: vec![8],
                globals: vec![3],
                items: vec![890],
                critters: true,
            },
        ],
        barter: true,
        vitals: false,
        fight: true,
    };
    let program = load(&look_program(&spec).unwrap(), &sfall_words());
    let mut vm = Vm::new(program);
    let mut host = Host::new();
    // Armour, worn, and one more of it in the pack.
    host.carried = [(0x200, (890, true, 0)), (0x201, (890, true, NO_SLOT))]
        .into_iter()
        .collect();
    host.game_mode = emit::look::mode::BARTER;
    (host.hp, host.max_hp) = (27, 51);
    assert_eq!(run(&mut vm, &mut host), RunOutcome::Ended);
    let mut call = |host: &mut Host, name: &str, args: &[i32]| {
        for (slot, arg) in host.hook.iter_mut().zip(args) {
            *slot = *arg;
        }
        let index = vm.program.find_procedure(name.as_bytes(), true).unwrap();
        vm.prepare_host_call(index, true).unwrap();
        run(&mut vm, host);
    };
    // The merchant is the object of handle 0x100, its table 0x102, the
    // player's table 0x101.
    let trade = [1, 0x100, 120, 0x102, 0, 0, 0x101, 40];
    call(&mut host, emit::look::BARTER_PROCEDURE, &trade);
    call(&mut host, emit::look::EXAMINE_PROCEDURE, &[0x201]);
    // A key's release and another key do nothing.
    call(&mut host, emit::look::PROCEDURE, &[0, LOOK_SCAN]);
    call(&mut host, emit::look::PROCEDURE, &[1, 30]);
    for scan in [CUE_SCAN, LOOK_SCAN, CUE_SCAN, LOOK_SCAN] {
        call(&mut host, emit::look::PROCEDURE, &[1, scan]);
    }
    let mut reader = LookReader::default();
    let looks: Vec<Look> = host.log.iter().filter_map(|l| reader.line(l)).collect();
    let [first, second] = looks.as_slice() else {
        panic!("{:?}", host.log);
    };
    // Step 1 has no group; what every look says is there.
    assert!(first.counts.is_empty() && first.objects.is_empty());
    assert_eq!(
        first.examined.map(|e| (e.object, e.pid)),
        Some((0x201, 890))
    );
    assert_eq!(first.price, Some((120, 40)));
    let vitals = first.vitals.expect("his hit points");
    assert_eq!((vitals.hit_points, vitals.most), (27, 51));
    assert!(first.in_slot(emit::look::WORN, 890));
    assert_eq!(first.equipped(890), 1);
    // His points, the hit points left read of the object (stat 35 says 0).
    let points = first.vitals.expect("asked for");
    assert_eq!(
        (points.hit_points, points.most, points.action_points),
        (host.hp, host.max_hp, 7)
    );
    assert!(host.hp > 0 && points.turns == 0);
    let place = first.place;
    assert_eq!(
        (place.map, place.hex, place.elevation, place.team, place.id),
        (151, 19_501, 0, 0, 18_000)
    );
    assert_eq!(first.held[&emit::look::WORN], (900, 5));
    assert!(first.critters.is_empty(), "its group does not ask");
    // Step 2.
    assert_eq!(second.examined, None);
    // The two on his elevation, and whom they fight.
    let around: Vec<_> = second
        .critters
        .iter()
        .map(|c| (c.id, c.hit_points, c.team, c.opponent, c.dead, c.hidden))
        .collect();
    assert_eq!(
        around,
        [(7, 12, 44, 18_000, true, false), (8, 12, 44, 0, true, true)]
    );
    assert_eq!(second.globals.get(&3), Some(&0));
    let object = second.objects[&8];
    assert!(object.locked && !object.open);
    assert_eq!((object.pid, object.kind, object.state), (0x0100_0002, 1, 1));
    assert_eq!(second.kind(890).kind, 0);
    assert_eq!(second.count(emit::look::PLAYER, 890), 2);
    for list in [MERCHANT, MERCHANT_TABLE, PLAYER_TABLE, OBJECTS] {
        assert_eq!(second.counts.get(&(list, 890)), Some(&0), "list {list}");
    }
    assert!(host.lists.is_empty());
    // Of the turns only the beginning of the player's own counts.
    for (what, who) in [(1, 1), (0, 1), (1, 8), (-2, 1), (1, 1)] {
        call(&mut host, emit::look::TURN_PROCEDURE, &[what, who]);
    }
    // Of the attacks only his own: result, attacker, target, part, chance.
    for who in [1, 0x100] {
        call(
            &mut host,
            emit::look::ROLL_PROCEDURE,
            &[2, who, 0x101, 3, 45],
        );
    }
    // With the screen closed no list of it is read.
    host.game_mode = 0;
    host.log.clear();
    call(&mut host, emit::look::PROCEDURE, &[1, LOOK_SCAN]);
    let look = host.log.iter().find_map(|l| reader.line(l)).unwrap();
    assert_eq!(look.price, None);
    assert_eq!(look.vitals.map(|p| p.turns), Some(2));
    assert!(!look.counts.contains_key(&(MERCHANT, 890)));
}

/// Simulated health (contracts 13.9): a blow that would kill leaves one hit
/// point, the program then heals the player and says where; a blow only
/// tried out heals nobody.
#[test]
fn a_killing_blow_is_stopped_and_the_player_healed() {
    stopped_blows(ProbeSpec {
        simulated_health: true,
        ..ProbeSpec::default()
    });
    // With objects to read, the program's variables stand elsewhere.
    stopped_blows(ProbeSpec {
        simulated_health: true,
        objects: vec![vec![7, 8]],
        ..ProbeSpec::default()
    });
}

fn stopped_blows(spec: ProbeSpec) {
    let bytes = probe_program(&spec).unwrap();
    let mut host = Host::new();
    host.words = if spec.needs_sfall() {
        sfall_words()
    } else {
        words()
    };
    let mut vm = Vm::new(load(&bytes, &host.words.clone()));
    assert_eq!(run(&mut vm, &mut host), RunOutcome::Ended);
    let mut call = |host: &mut Host, name: &str, hook: [i32; 8]| {
        host.hook = hook;
        let index = vm.program.find_procedure(name.as_bytes(), true).unwrap();
        vm.prepare_host_call(index, true).unwrap();
        run(&mut vm, host);
    };
    // The hero's turn, then a blow of 12 that does not kill.
    call(&mut host, TURN_PROCEDURE, [1, 1, 0, 0, 0, 0, 0, 0]);
    call(&mut host, DAMAGE_PROCEDURE, [1, 5, 12, 0, 0, 0, 6, 0]);
    assert!(host.returns.is_empty(), "{:?}", host.returns);
    assert_eq!(host.log, ["hit|it5|12|it6|30|40|1|19501|151", "hurt it5"]);
    // 50 damage and the death flag, against 30 hit points.
    host.log.clear();
    call(&mut host, DAMAGE_PROCEDURE, [1, 5, 50, 0, 0x81, 0, 0, 0]);
    assert_eq!(host.returns, [(0, 29), (2, 1)]);
    assert_eq!(host.log[1], "lethal|it5|50|bare|30|40|1|19501|151");
    // Tried only: the hit points stand, nobody is healed.
    host.log.clear();
    call(&mut host, "start", [0; 8]);
    assert_eq!((host.hp, host.log.len()), (30, 0));
    // Applied: one hit point, healed to full at the next step.
    host.hp = 1;
    call(&mut host, "start", [0; 8]);
    assert_eq!(host.hp, 40);
    assert_eq!(host.log, ["down|19501"]);
    host.log.clear();
    call(&mut host, "start", [0; 8]);
    assert!(host.log.is_empty());
    // The death flag alone is enough; another's blows are not the hero's.
    host.returns.clear();
    call(&mut host, DAMAGE_PROCEDURE, [7, 5, 90, 0, 0x80, 0, 0, 0]);
    assert!(host.returns.is_empty() && host.log.is_empty());
    call(&mut host, DAMAGE_PROCEDURE, [1, 5, 3, 0, 0x80, 0, 0, 0]);
    assert_eq!(host.returns, [(0, 39), (2, 0)]);
    // A failed blow of the hero's own that would kill them.
    host.returns.clear();
    call(&mut host, DAMAGE_PROCEDURE, [7, 1, 0, 60, 0, 0x80, 0, 0]);
    assert_eq!(host.returns, [(1, 39), (3, 0)]);
}
