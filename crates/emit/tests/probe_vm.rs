//! The test-story state probe (`emit::probe`) against the pinned engine's
//! loader, stack model and machine (`vault-vm`, a dev-dependency): it
//! loads under the word sets the engine gives a mod layer's script, and
//! run on a small host it writes the lines `story::evidence` reads.

use std::collections::{BTreeMap, VecDeque};

use emit::probe::{
    FLAG_HIDDEN, PROBE_SCAN, ProbeLine, ProbeSpec, SkillSet, parse_line, probe_program,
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
        assert_eq!(names, [b"root".as_slice(), b"start", b"on_key"]);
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
    hook: [i32; 3],
    log: Vec<String>,
    areas: BTreeMap<i32, i32>,
    current_area: i32,
    /// By object reference (the VM's handle), which is not the map id.
    objects: BTreeMap<u32, Placed>,
    lists: BTreeMap<i32, VecDeque<u32>>,
    next_list: i32,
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
            hook: [1, PROBE_SCAN, 0],
            log: Vec::new(),
            areas: [(0, 0), (49, 1)].into_iter().collect(),
            current_area: 49,
            objects,
            lists: BTreeMap::new(),
            next_list: 0,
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
            "cur_map_index" => Some(151),
            "elevation" => Some(0),
            "tile_num" => Some(19_501),
            "global_var" => Some(0),
            "obj_is_carrying_obj_pid" => Some(0),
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
            "list_end" => {
                self.lists.remove(&ops[0]);
                None
            }
            "sfall_func2" => {
                // The name, read as the engine reads an sfall function's.
                let name = vm.host_string(call.args[2].value)?.map(<[u8]>::to_vec);
                assert_eq!(name.as_deref(), Some(b"get_object_data".as_slice()));
                let object = self.objects.get(&(ops[1] as u32)).expect("a live object");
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
    host.log
        .iter()
        .map(|l| parse_line(l).unwrap_or_else(|| panic!("an unparsed probe line: {l}")))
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
    let objects: Vec<&ProbeLine> = lines
        .iter()
        .filter(|l| matches!(l, ProbeLine::Object { .. }))
        .collect();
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
    other.hook = [1, 30, 0];
    assert!(presses(&spec, &mut other, 1).is_empty());
}
