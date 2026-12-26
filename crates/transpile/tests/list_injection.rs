//! Clean-room tests for runtime form-list and leveled-list injection
//! (`AddFormToFormList`, `AddItemToLeveledList`) and multi-master
//! start-game-enabled add-on quests.

use std::collections::BTreeMap;

use transpile::ir::{
    BaseFiles, FormKey, Module, PlacedKind, PlacedObject, Placement, SimConfig, SimId, SimKind,
    SimSlice,
};
use transpile::lowered::{LowerFacts, LowerOutput};
use transpile::source::{
    SimSource, SourceActor, SourceBase, SourceBody, SourceCondition, SourceGlobal, SourceInfo,
    SourceLeveled, SourceLogEntry, SourceName, SourceQuest, SourceRef, SourceResponse,
    SourceScript, SourceStage, SourceTopic, apply_startup_calls,
};
use transpile::{build_module, lower_layer};
use vault_vm::extensions::{self, PushKind};
use vault_vm::stack_check::{self, Table};
use vault_vm::{ExternalValue, IntProgram, RunOutcome, Value, Vm, VmError, VmHost, WordSet};

const BASE: &str = "ListBase.esm";
const ADDON: &str = "ListAddOn.esm";
const MAP: &str = "listmap";

fn base(id: u32) -> FormKey {
    FormKey::new(BASE, id)
}

fn addon(id: u32) -> FormKey {
    FormKey::new(ADDON, id)
}

fn words() -> WordSet {
    WordSet::FALLOUT2.with_mods(true)
}

fn load_checked(bytes: &[u8], name: &str) -> IntProgram {
    let sfall = WordSet::FALLOUT2_SFALL.with_mods(true);
    IntProgram::parse_in(bytes, &sfall, false)
        .unwrap_or_else(|e| panic!("{name}: sfall loader refused: {e}"));
    let program = IntProgram::parse_in(bytes, &words(), false)
        .unwrap_or_else(|e| panic!("{name}: loader refused: {e}"));
    for set in [words(), sfall] {
        let findings = stack_check::check(
            name,
            &program,
            &Table::new(set.clone()),
            stack_check::exceptions(&set),
        );
        assert!(
            findings.is_empty(),
            "{name}: stack model findings (sfall {}): {}",
            set.sfall(),
            stack_check::summary(&findings)
        );
    }
    program
}

#[derive(Debug, Default)]
struct TestHost {
    globals: Vec<i32>,
    locals: Vec<i32>,
    exports: BTreeMap<Vec<u8>, i32>,
    self_obj: u32,
    /// Placed objects keyed by `(hex, elevation, pid)` -> object id.
    tile_objects: BTreeMap<(i32, i32, i32), u32>,
    /// Object pids by object id.
    obj_pids: BTreeMap<u32, i32>,
    /// Inventory additions recorded as `(container_obj, item_pid, count)`.
    added_items: Vec<(u32, i32, i32)>,
    next_obj: u32,
}

impl TestHost {
    fn new(module: &Module, locals: usize) -> Self {
        let globals = module
            .globals_in_allocation_order()
            .iter()
            .map(|g| g.initial)
            .collect();
        Self {
            globals,
            locals: vec![0; locals],
            next_obj: 500,
            ..Self::default()
        }
    }

    fn load_instance(&mut self, name: &str, bytes: &[u8]) -> Vm {
        let program = load_checked(bytes, name);
        let mut vm = Vm::new(program);
        let out = self.run_until_end(&mut vm);
        assert_eq!(out, RunOutcome::Ended, "{name}: initial stream");
        vm
    }

    fn call(&mut self, vm: &mut Vm, proc_name: &str) {
        let index = vm
            .program
            .find_procedure(proc_name.as_bytes(), true)
            .unwrap_or_else(|| panic!("no procedure {proc_name}"));
        vm.prepare_host_call(index, true).expect("host call");
        let out = self.run_until_end(vm);
        assert!(
            matches!(out, RunOutcome::Ended | RunOutcome::Yielded),
            "{proc_name}: expected completion, got {out:?}"
        );
    }

    fn run_until_end(&mut self, vm: &mut Vm) -> RunOutcome {
        for _ in 0..10_000 {
            match vm.run(self, 1000) {
                Ok(RunOutcome::Budget) => {}
                Ok(outcome) => return outcome,
                Err(error) => panic!("VM error: {error}"),
            }
        }
        panic!("program did not finish");
    }
}

impl VmHost for TestHost {
    fn extension(&mut self, opcode: u16, vm: &mut Vm) -> Result<(), VmError> {
        let call = extensions::decode_in(vm, &words(), opcode)?;
        let n = call.args.len();
        let ops: Vec<i32> = (0..n).rev().map(|i| call.int(i)).collect();
        let value = match call.spec.name {
            "global_var" => Some(self.globals[ops[0] as usize]),
            "set_global_var" => {
                self.globals[ops[0] as usize] = ops[1];
                None
            }
            "local_var" => Some(self.locals[ops[0] as usize]),
            "set_local_var" => {
                self.locals[ops[0] as usize] = ops[1];
                None
            }
            "self_obj" => Some(self.self_obj as i32),
            "dude_obj" => Some(1),
            "cur_map_index" => Some(1),
            "tile_contains_pid_obj" => {
                let id = self
                    .tile_objects
                    .get(&(ops[0], ops[1], ops[2]))
                    .copied()
                    .unwrap_or(0);
                Some(id as i32)
            }
            "create_object_sid" => {
                self.next_obj += 1;
                let id = self.next_obj;
                self.obj_pids.insert(id, ops[0]);
                Some(id as i32)
            }
            "add_mult_objs_to_inven" => {
                let container = ops[0] as u32;
                let item_obj = ops[1] as u32;
                let count = ops[2];
                let item_pid = self.obj_pids.get(&item_obj).copied().unwrap_or(0);
                self.added_items.push((container, item_pid, count));
                None
            }
            "obj_pid" => Some(self.obj_pids.get(&(ops[0] as u32)).copied().unwrap_or(-1)),
            _ => None,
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

    fn export_variable(&mut self, _owner: u32, name: &[u8]) -> Result<(), VmError> {
        self.exports.entry(name.to_ascii_lowercase()).or_insert(0);
        Ok(())
    }

    fn fetch_variable(&mut self, name: &[u8]) -> Result<ExternalValue, VmError> {
        let v = self
            .exports
            .get(&name.to_ascii_lowercase())
            .copied()
            .unwrap_or(0);
        Ok(ExternalValue::Value(Value::integer(v)))
    }

    fn store_variable(&mut self, name: &[u8], value: ExternalValue) -> Result<(), VmError> {
        if let ExternalValue::Value(v) = value {
            self.exports
                .insert(name.to_ascii_lowercase(), v.payload as i32);
        }
        Ok(())
    }
}

fn global_index(module: &Module, id: &SimId) -> usize {
    module
        .globals_in_allocation_order()
        .iter()
        .position(|g| &g.id == id)
        .unwrap_or_else(|| panic!("no global {id}"))
}

fn lower_test(module: &Module, slice: &SimSlice, pids: BTreeMap<FormKey, u32>) -> LowerOutput {
    let facts = LowerFacts {
        placement: slice.placement.clone(),
        pids,
        ..LowerFacts::default()
    };
    lower_layer(module, &facts, &BaseFiles::default(), &SimConfig::default()).expect("lower")
}

#[test]
fn non_base_start_game_enabled_quest_is_pulled_into_multi_master_module() {
    let mut s = SimSource {
        game: "falloutnv".to_owned(),
        plugins: vec![BASE.to_ascii_lowercase(), ADDON.to_ascii_lowercase()],
        ..SimSource::default()
    };
    let pack_item = addon(0x101);
    let pack_script = addon(0x102);
    let pack_quest = addon(0x103);
    let injected_item = base(0x301);
    let injected_script = base(0x302);
    let injected_quest = base(0x303);
    let base_unreferenced_quest = base(0x201);
    let base_script = base(0x202);

    s.names = vec![
        SourceName {
            form: pack_item.clone(),
            sig: "WEAP".to_owned(),
            editor_id: "PackStarterPistol".to_owned(),
        },
        SourceName {
            form: pack_script.clone(),
            sig: "SCPT".to_owned(),
            editor_id: "PackStarterScript".to_owned(),
        },
        SourceName {
            form: pack_quest.clone(),
            sig: "QUST".to_owned(),
            editor_id: "PackStarterQuest".to_owned(),
        },
        SourceName {
            form: injected_item.clone(),
            sig: "WEAP".to_owned(),
            editor_id: "InjectedPackPistol".to_owned(),
        },
        SourceName {
            form: injected_script.clone(),
            sig: "SCPT".to_owned(),
            editor_id: "InjectedPackScript".to_owned(),
        },
        SourceName {
            form: injected_quest.clone(),
            sig: "QUST".to_owned(),
            editor_id: "InjectedPackQuest".to_owned(),
        },
        SourceName {
            form: base_unreferenced_quest.clone(),
            sig: "QUST".to_owned(),
            editor_id: "BaseUnusedQuest".to_owned(),
        },
        SourceName {
            form: base_script.clone(),
            sig: "SCPT".to_owned(),
            editor_id: "BaseUnusedScript".to_owned(),
        },
    ];
    s.names.sort();

    s.scripts.insert(
        pack_script.clone(),
        SourceScript {
            editor_id: Some("PackStarterScript".to_owned()),
            script_type: 1,
            body: SourceBody {
                source: "scn PackStarterScript\nbegin GameMode\n  player.AddItem PackStarterPistol 1\n  StopQuest PackStarterQuest\nend\n".to_owned(),
                vars: Vec::new(),
                references: Vec::new(),
            },
        },
    );
    s.scripts.insert(
        injected_script.clone(),
        SourceScript {
            editor_id: Some("InjectedPackScript".to_owned()),
            script_type: 1,
            body: SourceBody {
                source: "scn InjectedPackScript\nbegin GameMode\n  player.AddItem InjectedPackPistol 1\n  StopQuest InjectedPackQuest\nend\n".to_owned(),
                vars: Vec::new(),
                references: Vec::new(),
            },
        },
    );
    s.addon_quests.insert(injected_quest.clone());
    s.quests.insert(
        injected_quest.clone(),
        SourceQuest {
            editor_id: Some("InjectedPackQuest".to_owned()),
            name: None,
            script: Some(injected_script),
            flags: 0x01,
            priority: 50,
            delay: None,
            stages: Vec::new(),
            objectives: Vec::new(),
            conditions: Vec::new(),
        },
    );
    s.scripts.insert(
        base_script.clone(),
        SourceScript {
            editor_id: Some("BaseUnusedScript".to_owned()),
            script_type: 1,
            body: SourceBody {
                source: "scn BaseUnusedScript\nbegin GameMode\n  return\nend\n".to_owned(),
                vars: Vec::new(),
                references: Vec::new(),
            },
        },
    );
    s.quests.insert(
        pack_quest.clone(),
        SourceQuest {
            editor_id: Some("PackStarterQuest".to_owned()),
            name: None,
            script: Some(pack_script),
            flags: 0x01,
            priority: 50,
            delay: None,
            stages: Vec::new(),
            objectives: Vec::new(),
            conditions: Vec::new(),
        },
    );
    s.quests.insert(
        base_unreferenced_quest.clone(),
        SourceQuest {
            editor_id: Some("BaseUnusedQuest".to_owned()),
            name: None,
            script: Some(base_script),
            flags: 0x01,
            priority: 50,
            delay: None,
            stages: Vec::new(),
            objectives: Vec::new(),
            conditions: Vec::new(),
        },
    );

    let module = build_module(&s, &SimSlice::default(), &SimConfig::default()).expect("build");
    assert!(
        module
            .quests
            .contains_key(&SimId::of(SimKind::Quest, &pack_quest)),
        "multi-master build pulls start-game-enabled add-on quest"
    );
    assert!(
        module
            .quests
            .contains_key(&SimId::of(SimKind::Quest, &injected_quest)),
        "multi-master build pulls master-0-injected add-on quest"
    );
    assert!(
        !module
            .quests
            .contains_key(&SimId::of(SimKind::Quest, &base_unreferenced_quest)),
        "base-master unreferenced quest is not pulled"
    );
    let items = transpile::items::item_forms(&module);
    assert!(
        items.contains(&pack_item),
        "add-on starter quest item reaches item_forms: {items:?}"
    );
    assert!(
        items.contains(&injected_item),
        "master-0-injected add-on quest item reaches item_forms: {items:?}"
    );
}

#[test]
fn startup_folded_list_calls_compile_as_zero_global_noops() {
    let mut s = SimSource {
        game: "falloutnv".to_owned(),
        plugins: vec![BASE.to_ascii_lowercase(), ADDON.to_ascii_lowercase()],
        ..SimSource::default()
    };
    let flst = base(0x10);
    let lvli = base(0x11);
    let rifle = addon(0x20);
    let ammo = addon(0x21);
    let scpt = addon(0x30);
    let qust = addon(0x31);

    s.names = vec![
        SourceName {
            form: flst.clone(),
            sig: "FLST".to_owned(),
            editor_id: "BaseHoldoutList".to_owned(),
        },
        SourceName {
            form: lvli.clone(),
            sig: "LVLI".to_owned(),
            editor_id: "BaseVendorStock".to_owned(),
        },
        SourceName {
            form: rifle.clone(),
            sig: "WEAP".to_owned(),
            editor_id: "AddOnRifle".to_owned(),
        },
        SourceName {
            form: ammo.clone(),
            sig: "AMMO".to_owned(),
            editor_id: "AddOnAmmo".to_owned(),
        },
        SourceName {
            form: scpt.clone(),
            sig: "SCPT".to_owned(),
            editor_id: "AddOnInitScript".to_owned(),
        },
        SourceName {
            form: qust.clone(),
            sig: "QUST".to_owned(),
            editor_id: "AddOnInitQuest".to_owned(),
        },
    ];
    s.names.sort();
    s.form_lists.insert(flst.clone(), Vec::new());
    s.leveled.insert(
        lvli.clone(),
        SourceLeveled {
            chance_none: 0,
            flags: 0x04,
            entries: Vec::new(),
        },
    );
    s.scripts.insert(
        scpt.clone(),
        SourceScript {
            editor_id: Some("AddOnInitScript".to_owned()),
            script_type: 1,
            body: SourceBody {
                source: "scn AddOnInitScript\n\
                         begin GameMode\n\
                           AddFormToFormList BaseHoldoutList AddOnRifle\n\
                           AddItemToLeveledList BaseVendorStock AddOnAmmo 1 5 100.0\n\
                           StopQuest AddOnInitQuest\n\
                         end\n"
                    .to_owned(),
                vars: Vec::new(),
                references: Vec::new(),
            },
        },
    );
    s.quests.insert(
        qust,
        SourceQuest {
            editor_id: Some("AddOnInitQuest".to_owned()),
            name: None,
            script: Some(scpt),
            flags: 0x01,
            priority: 50,
            delay: None,
            stages: Vec::new(),
            objectives: Vec::new(),
            conditions: Vec::new(),
        },
    );

    apply_startup_calls(&mut s);
    let module = build_module(&s, &SimSlice::default(), &SimConfig::default()).expect("build");
    assert!(module.list_injection.is_startup_form_list(&flst, &rifle));
    assert!(module.list_injection.is_startup_leveled_list(&lvli, &ammo));
    assert!(
        module.list_injection.form_list_flags.is_empty(),
        "startup form-list call allocates no runtime global"
    );
    assert!(
        module.list_injection.leveled_triggers.is_empty(),
        "startup leveled-list call allocates no runtime global"
    );
    let lowered = lower_test(&module, &SimSlice::default(), BTreeMap::new());
    assert_eq!(
        lowered.plan.counts.scripts.fallback, 0,
        "startup calls compile cleanly with zero fallbacks: {:?}",
        lowered.plan.counts.scripts
    );
}

#[test]
fn runtime_add_form_to_form_list_updates_is_in_list_condition_in_vm() {
    let mut s = SimSource {
        game: "falloutnv".to_owned(),
        plugins: vec![BASE.to_ascii_lowercase()],
        ..SimSource::default()
    };
    let npc_static = base(0x100);
    let npc_dynamic = base(0x101);
    let ref_dynamic = base(0x102);
    let flst = base(0x110);
    let greeting_topic = base(0x11e);
    let greeting_info = base(0x11f);
    let topic = base(0x120);
    let info_gated = base(0x121);
    let quest = base(0x130);
    let result_glob = base(0x140);

    s.names = vec![
        SourceName {
            form: npc_static.clone(),
            sig: "NPC_".to_owned(),
            editor_id: "StaticSpeaker".to_owned(),
        },
        SourceName {
            form: npc_dynamic.clone(),
            sig: "NPC_".to_owned(),
            editor_id: "DynamicSpeaker".to_owned(),
        },
        SourceName {
            form: ref_dynamic.clone(),
            sig: "ACHR".to_owned(),
            editor_id: "DynamicSpeakerRef".to_owned(),
        },
        SourceName {
            form: flst.clone(),
            sig: "FLST".to_owned(),
            editor_id: "AllowedSpeakers".to_owned(),
        },
        SourceName {
            form: greeting_topic.clone(),
            sig: "DIAL".to_owned(),
            editor_id: "GREETING".to_owned(),
        },
        SourceName {
            form: topic.clone(),
            sig: "DIAL".to_owned(),
            editor_id: "CheckListTopic".to_owned(),
        },
        SourceName {
            form: quest.clone(),
            sig: "QUST".to_owned(),
            editor_id: "UnlockSpeakerQuest".to_owned(),
        },
        SourceName {
            form: result_glob.clone(),
            sig: "GLOB".to_owned(),
            editor_id: "ListCheckPassed".to_owned(),
        },
    ];
    s.names.sort();

    s.form_lists.insert(flst.clone(), vec![npc_static]);
    s.globals.insert(
        result_glob.clone(),
        SourceGlobal {
            editor_id: Some("ListCheckPassed".to_owned()),
            kind: 's',
            value: 0.0,
        },
    );
    s.refs.insert(
        ref_dynamic.clone(),
        SourceRef {
            sig: "ACHR".to_owned(),
            editor_id: Some("DynamicSpeakerRef".to_owned()),
            base: Some(npc_dynamic.clone()),
            linked_ref: None,
            enable_parent: None,
            initially_disabled: false,
            persistent: true,
            lock: None,
            cell: None,
            grid_cell: None,
        },
    );
    s.ref_bases.insert(ref_dynamic.clone(), npc_dynamic.clone());
    s.unique_refs
        .insert(npc_dynamic.clone(), ref_dynamic.clone());
    s.bases.insert(
        npc_dynamic.clone(),
        SourceBase {
            sig: "NPC_".to_owned(),
            editor_id: Some("DynamicSpeaker".to_owned()),
            script: None,
        },
    );
    s.actors.insert(
        npc_dynamic.clone(),
        SourceActor {
            editor_id: Some("DynamicSpeaker".to_owned()),
            sig: "NPC_".to_owned(),
            script: None,
            packages: Vec::new(),
            factions: Vec::new(),
            voice: None,
            race: None,
            class: None,
            female: false,
            actor_flags: 0,
            ai: None,
        },
    );
    s.topics.insert(
        greeting_topic.clone(),
        SourceTopic {
            editor_id: Some("GREETING".to_owned()),
            name: None,
            topic_type: 1,
            flags: 0,
            priority: 50.0,
        },
    );
    s.infos.insert(
        greeting_info,
        SourceInfo {
            topic: greeting_topic,
            quest: Some(quest.clone()),
            order: (0, 0),
            info_type: 1,
            next_speaker: 0,
            flags: 0,
            speaker: Some(npc_dynamic.clone()),
            prompt: None,
            responses: vec![SourceResponse {
                number: 1,
                emotion_type: 0,
                emotion_value: 50,
                text: "Hello.".to_owned(),
            }],
            conditions: Vec::new(),
            choices: vec![topic.clone()],
            link_from: Vec::new(),
            add_topics: Vec::new(),
            begin: None,
            end: None,
            challenge: None,
            label: None,
            knam: None,
            knam_sig: None,
            follow_up: Vec::new(),
        },
    );
    s.topics.insert(
        topic.clone(),
        SourceTopic {
            editor_id: Some("CheckListTopic".to_owned()),
            name: Some("Ask".to_owned()),
            topic_type: 0,
            flags: 0x01,
            priority: 50.0,
        },
    );
    // INFO gated on `IsInList AllowedSpeakers == 1`, whose result sets `ListCheckPassed = 1`.
    s.infos.insert(
        info_gated.clone(),
        SourceInfo {
            topic: topic.clone(),
            quest: Some(quest.clone()),
            order: (0, 1),
            info_type: 0,
            next_speaker: 0,
            flags: 0,
            speaker: Some(npc_dynamic.clone()),
            prompt: None,
            responses: vec![SourceResponse {
                number: 1,
                emotion_type: 0,
                emotion_value: 50,
                text: "Dynamic membership confirmed.".to_owned(),
            }],
            conditions: vec![SourceCondition::literal(372, "==", 1.0).with_form(flst.clone())],
            choices: Vec::new(),
            link_from: Vec::new(),
            add_topics: Vec::new(),
            begin: Some(SourceBody {
                source: "set ListCheckPassed to 1\n".to_owned(),
                vars: Vec::new(),
                references: Vec::new(),
            }),
            end: None,
            challenge: None,
            label: None,
            knam: None,
            knam_sig: None,
            follow_up: Vec::new(),
        },
    );
    // Quest stage 10 dynamically adds `DynamicSpeaker` to `AllowedSpeakers`.
    s.quests.insert(
        quest.clone(),
        SourceQuest {
            editor_id: Some("UnlockSpeakerQuest".to_owned()),
            name: None,
            script: None,
            flags: 0x01,
            priority: 50,
            delay: None,
            stages: vec![SourceStage {
                index: 10,
                entries: vec![SourceLogEntry {
                    flags: 0,
                    conditions: Vec::new(),
                    text: None,
                    script: Some(SourceBody {
                        source: "AddFormToFormList AllowedSpeakers DynamicSpeaker\n".to_owned(),
                        vars: Vec::new(),
                        references: Vec::new(),
                    }),
                    next_quest: None,
                }],
            }],
            objectives: Vec::new(),
            conditions: Vec::new(),
        },
    );

    let slice = SimSlice {
        placement: Placement::new(vec![PlacedObject {
            map: MAP.to_owned(),
            map_number: 1,
            elevation: 0,
            hex: 20_100,
            kind: PlacedKind::Critter,
            object_id: Some(10),
            pid: Some(0x0100_0001),
            reference: Some(ref_dynamic),
            base: Some(npc_dynamic.clone()),
            ..PlacedObject::default()
        }]),
        ..SimSlice::default()
    };

    let module = build_module(&s, &slice, &SimConfig::default()).expect("build");
    let flag_id = module
        .list_injection
        .form_list_flag(&flst, &npc_dynamic)
        .expect("dynamic flag allocated")
        .clone();
    // Confirm the INFO condition survived dialogue folding as a runtime test on `flag_id`.
    let dlg = module
        .dialogues
        .get(&npc_dynamic)
        .expect("speaker dialogue");
    let node = dlg
        .nodes
        .iter()
        .find(|n| n.info == SimId::of(SimKind::Info, &info_gated))
        .expect("gated node kept for dynamic speaker");
    assert!(
        !matches!(
            node.condition,
            transpile::ir::Cond::False | transpile::ir::Cond::True
        ),
        "IsInList should fold to runtime flag check, got {:?}",
        node.condition
    );

    let lowered = lower_test(&module, &slice, BTreeMap::new());
    let flag_index = global_index(&module, &flag_id);
    let pend_index = global_index(
        &module,
        &SimId::quest_state(&quest, transpile::ir::quest_sub::PEND),
    );

    let dispatcher_plan = lowered
        .plan
        .programs
        .iter()
        .find(|p| p.stem == "mfquest")
        .expect("mfquest");
    let bytes = &lowered.lowered.files[&format!("scripts/{}.int", dispatcher_plan.stem)];

    let mut host = TestHost::new(&module, 4);
    let mut dispatcher = host.load_instance("mfquest", bytes);
    assert_eq!(host.globals[flag_index], 0, "flag starts 0");

    // Fire stage 10 pending bit and run the quest dispatcher.
    host.globals[pend_index] = 1;
    host.call(&mut dispatcher, "start");
    assert_eq!(
        host.globals[flag_index], 1,
        "AddFormToFormList sets dynamic membership flag to 1"
    );
}

#[test]
fn runtime_add_item_to_leveled_list_restocks_container_once_on_map_enter() {
    let mut s = SimSource {
        game: "falloutnv".to_owned(),
        plugins: vec![BASE.to_ascii_lowercase(), ADDON.to_ascii_lowercase()],
        ..SimSource::default()
    };
    let lvli_vendor = base(0x200);
    let cont_base = base(0x201);
    let cont_ref = base(0x202);
    let dlc_gun = addon(0x210);
    let quest = addon(0x220);
    let driver = addon(0x221);

    s.names = vec![
        SourceName {
            form: lvli_vendor.clone(),
            sig: "LVLI".to_owned(),
            editor_id: "VendorRiflesList".to_owned(),
        },
        SourceName {
            form: cont_base.clone(),
            sig: "CONT".to_owned(),
            editor_id: "VendorChestBase".to_owned(),
        },
        SourceName {
            form: cont_ref.clone(),
            sig: "REFR".to_owned(),
            editor_id: "VendorChestRef".to_owned(),
        },
        SourceName {
            form: dlc_gun.clone(),
            sig: "WEAP".to_owned(),
            editor_id: "AddOnCarbine".to_owned(),
        },
        SourceName {
            form: quest.clone(),
            sig: "QUST".to_owned(),
            editor_id: "UnlockVendorQuest".to_owned(),
        },
        SourceName {
            form: driver.clone(),
            sig: "SCPT".to_owned(),
            editor_id: "UnlockVendorDriver".to_owned(),
        },
    ];
    s.names.sort();

    s.leveled.insert(
        lvli_vendor.clone(),
        SourceLeveled {
            chance_none: 0,
            flags: 0x04,
            entries: Vec::new(),
        },
    );
    s.container_inventories
        .insert(cont_base.clone(), vec![lvli_vendor.clone()]);
    s.bases.insert(
        cont_base.clone(),
        SourceBase {
            sig: "CONT".to_owned(),
            editor_id: Some("VendorChestBase".to_owned()),
            script: None,
        },
    );
    s.refs.insert(
        cont_ref.clone(),
        SourceRef {
            sig: "REFR".to_owned(),
            editor_id: Some("VendorChestRef".to_owned()),
            base: Some(cont_base.clone()),
            linked_ref: None,
            enable_parent: None,
            initially_disabled: false,
            persistent: true,
            lock: None,
            cell: None,
            grid_cell: None,
        },
    );
    s.ref_bases.insert(cont_ref.clone(), cont_base.clone());
    s.scripts.insert(
        driver.clone(),
        SourceScript {
            editor_id: Some("UnlockVendorDriver".to_owned()),
            script_type: 1,
            body: SourceBody {
                source: "scn UnlockVendorDriver\nbegin GameMode\n  return\nend\n".to_owned(),
                vars: Vec::new(),
                references: Vec::new(),
            },
        },
    );
    // Stage 100 injects `AddOnCarbine` (count 2) into `VendorRiflesList`.
    s.quests.insert(
        quest.clone(),
        SourceQuest {
            editor_id: Some("UnlockVendorQuest".to_owned()),
            name: None,
            script: Some(driver),
            flags: 0x01,
            priority: 50,
            delay: None,
            stages: vec![SourceStage {
                index: 100,
                entries: vec![SourceLogEntry {
                    flags: 0,
                    conditions: Vec::new(),
                    text: None,
                    script: Some(SourceBody {
                        source: "AddItemToLeveledList VendorRiflesList AddOnCarbine 1 2 100.0\n"
                            .to_owned(),
                        vars: Vec::new(),
                        references: Vec::new(),
                    }),
                    next_quest: None,
                }],
            }],
            objectives: Vec::new(),
            conditions: Vec::new(),
        },
    );

    const CHEST_HEX: u32 = 20_200;
    const CHEST_PID: u32 = 0x0000_0042;
    const GUN_PID: u32 = 0x0000_0301;
    const CHEST_OBJ: u32 = 77;

    let slice = SimSlice {
        placement: Placement::new(vec![PlacedObject {
            map: MAP.to_owned(),
            map_number: 1,
            elevation: 0,
            hex: CHEST_HEX,
            kind: PlacedKind::Container,
            object_id: Some(CHEST_OBJ),
            pid: Some(CHEST_PID),
            reference: Some(cont_ref),
            base: Some(cont_base),
            ..PlacedObject::default()
        }]),
        ..SimSlice::default()
    };

    let module = build_module(&s, &slice, &SimConfig::default()).expect("build");
    assert!(
        transpile::items::item_forms(&module).contains(&dlc_gun),
        "injected leveled-list item reaches item_forms"
    );
    assert_eq!(module.list_injection.restocks.len(), 1);

    let mut pids = BTreeMap::new();
    pids.insert(dlc_gun, GUN_PID);
    let lowered = lower_test(&module, &slice, pids);

    let dispatcher_plan = lowered
        .plan
        .programs
        .iter()
        .find(|p| p.stem == "mfquest")
        .expect("mfquest");
    let map_plan = lowered
        .plan
        .programs
        .iter()
        .find(|p| p.kind == "map")
        .expect("map program");

    let dispatcher_bytes = &lowered.lowered.files[&format!("scripts/{}.int", dispatcher_plan.stem)];
    let map_bytes = &lowered.lowered.files[&format!("scripts/{}.int", map_plan.stem)];

    let pend_index = global_index(
        &module,
        &SimId::quest_state(&quest, transpile::ir::quest_sub::PEND),
    );

    let mut host = TestHost::new(&module, 4);
    host.tile_objects
        .insert((CHEST_HEX as i32, 0, CHEST_PID as i32), CHEST_OBJ);
    let mut dispatcher = host.load_instance(&dispatcher_plan.stem, dispatcher_bytes);
    let mut map_prog = host.load_instance(&map_plan.stem, map_bytes);

    // Before stage 100 runs: entering the map does NOT stock the chest.
    host.call(&mut map_prog, "map_enter_p_proc");
    assert!(
        host.added_items.is_empty(),
        "container stays untouched before AddItemToLeveledList runs"
    );

    // Stage 100 runs AddItemToLeveledList -> sets trigger global.
    host.globals[pend_index] = 1;
    host.call(&mut dispatcher, "start");

    // Next map entry stocks the vendor chest with 2x GUN_PID.
    host.call(&mut map_prog, "map_enter_p_proc");
    assert_eq!(
        host.added_items,
        vec![(CHEST_OBJ, GUN_PID as i32, 2)],
        "map_enter_p_proc stocks container once with injected item and count"
    );

    // Re-entering the map and map updates must NOT duplicate the item.
    host.call(&mut map_prog, "map_enter_p_proc");
    host.call(&mut map_prog, "map_update_p_proc");
    assert_eq!(
        host.added_items.len(),
        1,
        "restock applied bit prevents duplication on re-entry or map update"
    );
}
