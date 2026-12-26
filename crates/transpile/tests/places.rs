//! Where things are, per map: `GetInCell` and `GetInWorldspace` from the
//! maps' source cells, `GetDistance` at each map's own spacing, and the
//! item index's inclusion rule (`transpile::items`).
//!
//! A small synthetic plugin: a worldspace with one exterior cell (the
//! yard) and its persistent cell, a shed (an interior whose editor id
//! begins with the yard's), a house, and a far-off interior nothing of the
//! slice stands in. A sign stands in the yard, the shed and the house (one
//! object program on three maps: answers at run time); a post, filed in the
//! worldspace's persistent cell at a position in the yard, stands in the
//! yard only (answers fixed per map). A gate in the yard is locked with a
//! key that lies nowhere, and the sign's script gives an item that is placed
//! nowhere. Everything is invented.

mod support;

use std::collections::{BTreeMap, BTreeSet};

use fnv_esm::fixture::{CellSpec, FALLOUT3_PLUGIN_VERSION, PluginBuilder, WorldSpec};
use fnv_esm::{
    Cell, Door, FormId, LeveledEntry, LeveledKind, LeveledList, LocalVariable, Lock,
    PlacedKind as EsmKind, PlacedRef, RawRecord, Script, ScriptReference, World,
};
use support::{DUDE, Instance, Obj, World as Host, assert_program_ok};
use transpile::ir::{
    BaseFiles, Block, Call, CmpOp, Cond, Event, Expr, FormKey, Func, FuncId, Global, GlobalPurpose,
    LogEntry, Module, PlacedKind, PlacedLock, PlacedObject, Placement, Quest, RefExpr, ResultOwner,
    Script as IrScript, ScriptKind, SimConfig, SimId, SimKind, SimSlice, Stage, Stmt, VarRef,
    VarTy, quest_sub,
};
use transpile::lowered::{CellFact, LowerFacts, LowerOutput};

const PLUGIN: &str = "Places.esm";

const SIGN: u32 = 0x800;
const POST: u32 = 0x801;
const GATE: u32 = 0x802;
const KEY: u32 = 0x805;
const THING: u32 = 0x806;
const LOOT: u32 = 0x807;
const GEM: u32 = 0x808;
const COIN: u32 = 0x809;
const SIGN_SCRIPT: u32 = 0x860;
const POST_SCRIPT: u32 = 0x861;
const WORLD: u32 = 0x900;
const YARD: u32 = 0x901;
const PERSISTENT: u32 = 0x902;
const SHED: u32 = 0x903;
const HOUSE: u32 = 0x904;
const FAR: u32 = 0x905;
const R_SIGN_YARD: u32 = 0xC01;
const R_SIGN_SHED: u32 = 0xC02;
const R_SIGN_HOUSE: u32 = 0xC03;
const R_POST: u32 = 0xC04;
const R_GATE: u32 = 0xC05;

const MAPS: [(&str, u32, f64); 3] = [
    ("plyard", 1, 56.0),
    ("plshed", 2, 76.0),
    ("plhouse", 3, 70.0),
];

const THING_PID: u32 = 0x0000_0123;
const KEY_PID: u32 = 0x0000_0124;
const COIN_PID: u32 = 0x0000_0125;

fn key(id: u32) -> FormKey {
    FormKey::new(PLUGIN, id)
}

fn zstr(text: &str) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    bytes
}

fn script(form: u32, editor_id: &str, source: &str, vars: &[&str], refs: &[u32]) -> Script {
    let mut script = Script::new(form, editor_id, source);
    script.body.references = refs
        .iter()
        .map(|&r| ScriptReference::Form(FormId(r)))
        .collect();
    script.body.locals = vars
        .iter()
        .enumerate()
        .map(|(i, name)| LocalVariable {
            index: i as u32 + 1,
            flags: 1,
            name: Some((*name).into()),
        })
        .collect();
    script
}

const SIGN_VARS: [&str; 5] = ["inyard", "inshed", "inws", "infar", "far"];
const POST_VARS: [&str; 3] = ["inyard", "inshed", "far"];

fn plugin() -> Vec<u8> {
    let mut p = PluginBuilder::new();
    p.version(FALLOUT3_PLUGIN_VERSION)
        .master_file(true)
        .author("transpile places test");
    let sign = Door::new(SIGN, "PLSign", "Sign", "");
    p.add(Door {
        common: sign.common.clone().with_script(SIGN_SCRIPT),
        ..sign
    });
    let post = Door::new(POST, "PLPost", "Post", "");
    p.add(Door {
        common: post.common.clone().with_script(POST_SCRIPT),
        ..post
    });
    p.add(Door::new(GATE, "PLGate", "Gate", ""));
    p.add_raw(RawRecord::new(b"KEYM", KEY).with(b"EDID", zstr("PLGateKey")));
    p.add_raw(RawRecord::new(b"MISC", THING).with(b"EDID", zstr("PLQuestThing")));
    p.add_raw(RawRecord::new(b"MISC", GEM).with(b"EDID", zstr("PLGem")));
    p.add_raw(RawRecord::new(b"MISC", COIN).with(b"EDID", zstr("PLCoin")));
    // A leveled list: the gem from level 5, the coins (3) and the gem
    // again from level 1; the representative level-1 draw is the coins.
    p.add(LeveledList::new(
        LeveledKind::Item,
        LOOT,
        "PLLoot",
        vec![
            LeveledEntry::new(5, GEM, 1),
            LeveledEntry::new(1, COIN, 3),
            LeveledEntry::new(1, GEM, 1),
        ],
    ));
    p.add(script(
        SIGN_SCRIPT,
        "PLSignScript",
        "scn PLSignScript\nshort inyard\nshort inshed\nshort inws\nshort infar\nshort far\n\n\
         begin OnActivate\n\tset inyard to player.GetInCell PLYard\n\tset inshed to GetInCell \
         PLYardShed\n\tset inws to player.GetInWorldspace PLWorld\n\tset infar to GetInCell \
         PLFarAway\n\tset far to GetDistance player\n\tplayer.AddItem PLQuestThing 1\n\tplayer.AddItem PLLoot 2\nend\n",
        &SIGN_VARS,
        &[YARD, SHED, WORLD, FAR, THING, LOOT],
    ));
    p.add(script(
        POST_SCRIPT,
        "PLPostScript",
        "scn PLPostScript\nshort inyard\nshort inshed\nshort far\n\nbegin OnActivate\n\tset \
         inyard to GetInCell PLYard\n\tset inshed to GetInCell PLYardShed\n\tset far to \
         GetDistance player\nend\n",
        &POST_VARS,
        &[YARD, SHED],
    ));
    let at = |i: u32| [100.0 + 150.0 * i as f32, 300.0, 0.0];
    let object =
        |form: u32, base: u32, i: u32| PlacedRef::new(EsmKind::Object, form, base, at(i), [0.0; 3]);
    let mut gate = object(R_GATE, GATE, 3);
    gate.lock = Some(Lock {
        level: 255,
        key: FormId(KEY),
        flags: 0,
    });
    let yard = CellSpec::new(Cell {
        common: Cell::exterior(YARD, 0, 0).common.with_editor_id("PLYard"),
        ..Cell::exterior(YARD, 0, 0)
    })
    .with_temporary(object(R_SIGN_YARD, SIGN, 1))
    .with_temporary(gate);
    let persistent = CellSpec::new(Cell::exterior(PERSISTENT, 0, 0))
        .with_persistent(object(R_POST, POST, 2).persistent());
    p.world(
        WorldSpec::new(World::new(WORLD, "PLWorld"))
            .with_persistent_cell(persistent)
            .with_cell(yard),
    );
    p.interior(
        CellSpec::new(Cell::interior(SHED, "PLYardShed")).with_temporary(object(
            R_SIGN_SHED,
            SIGN,
            1,
        )),
    );
    p.interior(
        CellSpec::new(Cell::interior(HOUSE, "PLHouse")).with_temporary(object(
            R_SIGN_HOUSE,
            SIGN,
            1,
        )),
    );
    p.interior(CellSpec::new(Cell::interior(FAR, "PLFarAway")));
    p.build()
}

fn extract(dir: &std::path::Path) -> mir::Mir {
    let data = dir.join("Data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join(PLUGIN), plugin()).unwrap();
    let out = dir.join("mir");
    mir::extract(&mir::ExtractOptions {
        data_dir: data,
        plugins: vec![PLUGIN.to_owned()],
        out: out.clone(),
        slice: mir::Slice {
            name: "places".into(),
            worldspace: "PLWorld".into(),
            x: 0..=0,
            y: 0..=0,
            interior_depth: 0,
        },
        jobs: 1,
        raw_store: mir::RawStore::All,
    })
    .unwrap();
    mir::Mir::open(&out).unwrap()
}

/// What the map stage placed: the sign on each map, the post and the gate
/// in the yard.
fn slice() -> SimSlice {
    let placed = [
        (R_SIGN_YARD, SIGN, "plyard", 1u32, 10),
        (R_POST, POST, "plyard", 1, 11),
        (R_GATE, GATE, "plyard", 1, 12),
        (R_SIGN_SHED, SIGN, "plshed", 2, 20),
        (R_SIGN_HOUSE, SIGN, "plhouse", 3, 30),
    ];
    let mut objects: Vec<PlacedObject> = placed
        .iter()
        .map(|&(reference, base, map, number, id)| PlacedObject {
            map: map.into(),
            map_number: number,
            elevation: 0,
            hex: 10_000 + id,
            kind: PlacedKind::Door,
            object_id: Some(id),
            pid: Some(0x0200_0000 + base),
            reference: Some(key(reference)),
            base: Some(key(base)),
            lock: (reference == R_GATE).then(|| PlacedLock {
                locked: true,
                level: 255,
                key: Some(key(KEY)),
                key_pid: None,
            }),
            ..PlacedObject::default()
        })
        .collect();
    objects.sort();
    SimSlice {
        name: "places".into(),
        placement: Placement::new(objects),
        ..SimSlice::default()
    }
}

fn config() -> SimConfig {
    let mut config = SimConfig::default();
    for (stem, _, units) in MAPS {
        config.units_per_hex_maps.insert(stem.into(), units);
    }
    config
}

struct Built {
    module: Module,
    source: transpile::source::SimSource,
    items: BTreeSet<FormKey>,
}

fn build() -> Built {
    let dir = tempfile::tempdir().unwrap();
    let mir = extract(dir.path());
    let slice = slice();
    let source = transpile::source::load(&mir, &slice).unwrap();
    let module = transpile::build_module(&source, &slice, &config()).unwrap();
    let items = transpile::items::named_items(&mir, &slice, &SimConfig::default()).unwrap();
    Built {
        module,
        source,
        items,
    }
}

fn facts(built: &Built) -> LowerFacts {
    let mut facts = LowerFacts::of_slice(&slice());
    let references = facts.cell_references();
    facts.add_cells(&built.source, &built.module, references);
    for base in [SIGN, POST] {
        let script = built.source.base_scripts[&key(base)].clone();
        facts
            .base_scripts
            .insert(key(base), SimId::of(SimKind::Script, &script));
    }
    facts
}

fn lower(built: &Built, facts: &LowerFacts) -> LowerOutput {
    transpile::lower_layer(&built.module, facts, &BaseFiles::default(), &config()).unwrap()
}

/// Runs the `use_p_proc` of the object program of `base` on map `number`
/// and returns its script's variables (after the 5 system locals).
fn activate(out: &LowerOutput, base: u32, number: i32, vars: usize) -> Vec<i32> {
    let owner = key(base).to_string();
    let plan = out
        .plan
        .programs
        .iter()
        .find(|p| p.kind == "object" && p.owner.contains(&owner))
        .unwrap_or_else(|| panic!("no program of {owner}: {:?}", out.plan.programs));
    let bytes = &out.lowered.files[&format!("scripts/{}.int", plan.stem)];
    assert_program_ok(&plan.stem, bytes);
    let mut world = Host::new(0, plan.local_vars as usize);
    world.map_index = number;
    world.objects.insert(500, Obj::default());
    world.self_obj = 500;
    world.source_obj = DUDE;
    let mut program = Instance::load(&plan.stem, bytes, &mut world);
    program.call(&mut world, "use_p_proc");
    world.locals[5..5 + vars].to_vec()
}

fn reasons(out: &LowerOutput) -> BTreeMap<String, u32> {
    out.plan
        .counts
        .scripts
        .reasons
        .iter()
        .map(|(r, c)| (r.clone(), c.count))
        .collect()
}

#[test]
fn cells_come_from_the_references_and_a_persistent_reference_stands_in_its_grid_cell() {
    let built = build();
    let post = &built.source.refs[&key(R_POST)];
    assert_eq!(post.cell, Some(key(PERSISTENT)));
    assert_eq!(post.grid_cell, Some(key(YARD)));
    assert_eq!(post.standing_cell(), Some(&key(YARD)));
    let facts = facts(&built);
    let cells = |stem: &str| facts.map_cells[stem].iter().cloned().collect::<Vec<_>>();
    assert_eq!(cells("plyard"), vec![key(YARD)]);
    assert_eq!(cells("plshed"), vec![key(SHED)]);
    assert_eq!(cells("plhouse"), vec![key(HOUSE)]);
    assert_eq!(facts.cells[&key(YARD)].worldspace, Some(key(WORLD)));
    assert!(!facts.cells[&key(YARD)].interior);
    assert!(facts.cells[&key(SHED)].interior);
    // A cell the code names that no map stands for: its editor id only.
    assert_eq!(
        facts.cells[&key(FAR)].editor_id.as_deref(),
        Some("PLFarAway")
    );
}

#[test]
fn get_in_cell_by_editor_id_prefix() {
    let fact = |e: &str| CellFact {
        editor_id: Some(e.into()),
        ..CellFact::default()
    };
    let (a, b) = (key(1), key(2));
    assert!(CellFact::in_cell(
        &a,
        Some(&fact("PLYardShed")),
        &b,
        Some(&fact("PLYard"))
    ));
    assert!(CellFact::in_cell(
        &a,
        Some(&fact("plyardshed")),
        &b,
        Some(&fact("PLYARD"))
    ));
    assert!(!CellFact::in_cell(
        &a,
        Some(&fact("PLYard")),
        &b,
        Some(&fact("PLYardShed"))
    ));
    assert!(!CellFact::in_cell(
        &a,
        Some(&fact("PLHouse")),
        &b,
        Some(&fact("PLYard"))
    ));
    // No editor id: the same cell only.
    assert!(CellFact::in_cell(&a, None, &a, None));
    assert!(!CellFact::in_cell(&a, Some(&fact("X")), &b, None));
}

#[test]
fn on_several_maps_the_answers_are_compared_at_run_time() {
    let built = build();
    let facts = facts(&built);
    let out = lower(&built, &facts);
    // inyard (prefix: the yard and the shed), inshed, inws (the yard's
    // worldspace), infar (not in the slice), far (5 hexes × the map's
    // spacing).
    assert_eq!(activate(&out, SIGN, 1, 5), vec![1, 0, 1, 0, 5 * 56]);
    assert_eq!(activate(&out, SIGN, 2, 5), vec![1, 1, 0, 0, 5 * 76]);
    assert_eq!(activate(&out, SIGN, 3, 5), vec![0, 0, 0, 0, 5 * 70]);
    let reasons = reasons(&out);
    assert_eq!(
        reasons.get("GetInCell of a cell not in the slice: 0"),
        Some(&1),
        "{reasons:?}"
    );
    assert!(
        !reasons.keys().any(|r| r.contains("no value lowering")),
        "{reasons:?}"
    );
}

#[test]
fn on_one_map_the_answers_are_constants() {
    let built = build();
    let facts = facts(&built);
    let out = lower(&built, &facts);
    // Bound to the yard: whatever map index the engine reports, the
    // program can only run there.
    for number in [1, 2] {
        assert_eq!(activate(&out, POST, number, 3), vec![1, 0, 5 * 56]);
    }
    let reasons = reasons(&out);
    assert_eq!(
        reasons.get("GetInCell, static per map"),
        Some(&2),
        "{reasons:?}"
    );
    let post = out
        .plan
        .programs
        .iter()
        .find(|p| p.owner.contains(&key(POST).to_string()))
        .unwrap();
    assert!(
        !out.plan.sources[&post.stem].contains("cur_map_index"),
        "a map-bound program reads no map index"
    );
}

#[test]
fn without_map_cells_both_fall_back() {
    let built = build();
    let mut facts = facts(&built);
    facts.map_cells.clear();
    let out = lower(&built, &facts);
    assert_eq!(activate(&out, SIGN, 2, 4), vec![0, 0, 0, 0]);
    let fallback = out
        .plan
        .counts
        .scripts
        .reasons
        .get("GetInCell: the maps' source cells are not known; read as 0")
        .unwrap();
    // Three in the sign's script, two in the post's.
    assert_eq!(fallback.count, 5);
    assert!(out.plan.counts.scripts.fallback >= 6);
}

#[test]
fn a_lock_key_and_a_script_only_item_are_named_and_their_calls_take_the_pids() {
    let built = build();
    // The inclusion rule: the gate's key (it lies nowhere) and the item
    // the sign gives (placed nowhere).
    assert!(built.items.contains(&key(KEY)), "{:?}", built.items);
    assert!(built.items.contains(&key(THING)), "{:?}", built.items);
    // The leveled list stands for its level-1 resolution: the coins.
    assert!(built.items.contains(&key(COIN)), "{:?}", built.items);
    assert_eq!(built.items.len(), 3, "{:?}", built.items);
    assert_eq!(built.module.leveled[&key(LOOT)], vec![(key(COIN), 3)]);

    // Without PIDs, both fall back.
    let facts_without = facts(&built);
    let out = lower(&built, &facts_without);
    let before = reasons(&out);
    assert_eq!(
        before.get("AddItem of an item with no PID; dropped"),
        Some(&1)
    );
    let locks = &out.plan.counts.terminals.reasons;
    assert!(locks.contains_key("lock key with no PID: the lock is left to the skill"));

    // With the PIDs the items catalogue gives them, the calls take them.
    let mut facts = facts(&built);
    facts.pids.insert(key(THING), THING_PID);
    facts.pids.insert(key(KEY), KEY_PID);
    facts.pids.insert(key(COIN), COIN_PID);
    let out = lower(&built, &facts);
    assert_eq!(
        out.plan.leveled,
        vec![transpile::lowered::LeveledPlan {
            list: key(LOOT),
            items: vec![(key(COIN), 3, Some(COIN_PID))],
        }]
    );
    let after = reasons(&out);
    assert!(!after.keys().any(|r| r.contains("no PID")), "{after:?}");
    assert!(
        !out.plan
            .counts
            .terminals
            .reasons
            .keys()
            .any(|r| r.contains("no PID"))
    );
    let source_of = |base: u32| {
        let plan = out
            .plan
            .programs
            .iter()
            .find(|p| p.owner.contains(&key(base).to_string()))
            .unwrap();
        out.plan.sources[&plan.stem].clone()
    };
    assert!(source_of(SIGN).contains(&format!("push.i {THING_PID}")));
    assert!(source_of(SIGN).contains(&format!("push.i {COIN_PID}")));
    assert_eq!(
        after.get("AddItem of a leveled list: its level-1 resolution"),
        Some(&1)
    );
    assert!(source_of(GATE).contains(&format!("push.i {KEY_PID}")));
    // The sign's AddItem runs in the VM.
    assert_eq!(activate(&out, SIGN, 1, 5)[0], 1);
}

// ---- the dispatcher: a stage script of a quest, bound to no map ----------

fn get(var: &SimId) -> VarRef {
    VarRef::Global(var.clone())
}

fn global(m: &mut Module, id: SimId, purpose: GlobalPurpose, initial: i32) {
    m.globals.insert(
        id.clone(),
        Global {
            id,
            purpose,
            name: "G".into(),
            ty: VarTy::Int,
            initial,
        },
    );
}

fn value(name: &str, on: Option<RefExpr>, form: FormKey) -> Expr {
    Expr::Call(Box::new(Call {
        func: Func::Known(FuncId::named(name).unwrap()),
        on,
        args: vec![Expr::Form(form)],
    }))
}

#[test]
fn in_the_dispatcher_the_player_s_cell_is_the_current_map_s() {
    let quest = key(0x100);
    let mut m = Module::default();
    let results: Vec<SimId> = (0..3)
        .map(|i| SimId::of(SimKind::Global, &key(0x600 + i)))
        .collect();
    for r in &results {
        global(&mut m, r.clone(), GlobalPurpose::Glob, -1);
    }
    let body = vec![
        Stmt::Set(
            get(&results[0]),
            value("GetInCell", Some(RefExpr::Player), key(SHED)),
        ),
        Stmt::Set(get(&results[1]), value("GetInWorldspace", None, key(WORLD))),
        Stmt::Set(
            get(&results[2]),
            value("GetInCell", Some(RefExpr::Player), key(YARD)),
        ),
    ];
    let script = SimId::stage_script(&quest, 10, 0);
    m.scripts.insert(
        script.clone(),
        IrScript {
            id: script.clone(),
            editor_id: "Stage".into(),
            kind: ScriptKind::Result(ResultOwner::Stage(SimId::stage(&quest, 10))),
            vars: Vec::new(),
            blocks: vec![Block {
                event: Event::Result,
                body,
            }],
            diagnostics: Vec::new(),
        },
    );
    for (sub, initial) in [
        (quest_sub::STAGE, 0),
        (quest_sub::FLAGS, 1),
        (quest_sub::DONE, 0),
        (quest_sub::PEND, 0),
    ] {
        global(
            &mut m,
            SimId::quest_state(&quest, sub),
            GlobalPurpose::QuestState,
            initial,
        );
    }
    m.quests.insert(
        SimId::of(SimKind::Quest, &quest),
        Quest {
            id: SimId::of(SimKind::Quest, &quest),
            editor_id: "PLQuest".into(),
            name: None,
            start_enabled: true,
            repeat_stages: false,
            priority: 0,
            delay_seconds: None,
            script: None,
            vars: Vec::new(),
            stages: vec![Stage {
                id: SimId::stage(&quest, 10),
                index: 10,
                entries: vec![LogEntry {
                    complete: false,
                    fail: false,
                    condition: Cond::Cmp {
                        lhs: value("GetStage", None, quest.clone()),
                        op: CmpOp::Ge,
                        rhs: Expr::Int(10),
                    },
                    text: None,
                    script: Some(script),
                    next_quest: None,
                }],
            }],
            objectives: Vec::new(),
            condition: Cond::True,
        },
    );
    // Two maps: the yard (an exterior of the worldspace) and the shed.
    let mut facts = LowerFacts {
        placement: Placement::new(
            [("plyard", 1u32), ("plshed", 2)]
                .iter()
                .map(|&(map, number)| PlacedObject {
                    map: map.into(),
                    map_number: number,
                    hex: 100 + number,
                    kind: PlacedKind::Scenery,
                    object_id: Some(number),
                    pid: Some(0x0200_0001),
                    reference: Some(key(0x700 + number)),
                    base: Some(key(0x710)),
                    ..PlacedObject::default()
                })
                .collect(),
        ),
        ..LowerFacts::default()
    };
    facts.map_cells.insert("plyard".into(), [key(YARD)].into());
    facts.map_cells.insert("plshed".into(), [key(SHED)].into());
    facts.cells.insert(
        key(YARD),
        CellFact {
            editor_id: Some("PLYard".into()),
            worldspace: Some(key(WORLD)),
            interior: false,
        },
    );
    facts.cells.insert(
        key(SHED),
        CellFact {
            editor_id: Some("PLYardShed".into()),
            worldspace: None,
            interior: true,
        },
    );
    let out =
        transpile::lower_layer(&m, &facts, &BaseFiles::default(), &SimConfig::default()).unwrap();
    let bytes = &out.lowered.files["scripts/mfquest.int"];
    assert_program_ok("mfquest.int", bytes);
    let order: Vec<SimId> = m
        .globals_in_allocation_order()
        .iter()
        .map(|g| g.id.clone())
        .collect();
    let index = |id: &SimId| order.iter().position(|g| g == id).unwrap();
    let run = |map: i32| -> Vec<i32> {
        let mut world = Host::new(order.len(), 0);
        for g in m.globals_in_allocation_order() {
            world.globals[index(&g.id)] = g.initial;
        }
        world.globals[index(&SimId::quest_state(&quest, quest_sub::STAGE))] = 10;
        world.globals[index(&SimId::quest_state(&quest, quest_sub::PEND))] = 1;
        world.map_index = map;
        let mut dispatcher = Instance::load("mfquest.int", bytes, &mut world);
        dispatcher.call(&mut world, "start");
        results.iter().map(|r| world.globals[index(r)]).collect()
    };
    // In the shed: in the shed, not in the worldspace, in the yard by the
    // prefix rule. In the yard: not in the shed, in the worldspace, in the
    // yard.
    assert_eq!(run(2), vec![1, 0, 1]);
    assert_eq!(run(1), vec![0, 1, 1]);
    assert!(
        out.plan.sources["mfquest"].contains("cur_map_index"),
        "the dispatcher compares the map index"
    );
}

#[test]
fn on_a_map_of_several_cells_the_player_s_hex_picks_the_cell() {
    let quest = key(0x100);
    let mut m = Module::default();
    let results: Vec<SimId> = (0..3)
        .map(|i| SimId::of(SimKind::Global, &key(0x600 + i)))
        .collect();
    for r in &results {
        global(&mut m, r.clone(), GlobalPurpose::Glob, -1);
    }
    let body = vec![
        Stmt::Set(
            get(&results[0]),
            value("GetInCell", Some(RefExpr::Player), key(SHED)),
        ),
        Stmt::Set(get(&results[1]), value("GetInWorldspace", None, key(WORLD))),
        Stmt::Set(
            get(&results[2]),
            value("GetInCell", Some(RefExpr::Player), key(YARD)),
        ),
    ];
    let script = SimId::stage_script(&quest, 10, 0);
    m.scripts.insert(
        script.clone(),
        IrScript {
            id: script.clone(),
            editor_id: "Stage".into(),
            kind: ScriptKind::Result(ResultOwner::Stage(SimId::stage(&quest, 10))),
            vars: Vec::new(),
            blocks: vec![Block {
                event: Event::Result,
                body,
            }],
            diagnostics: Vec::new(),
        },
    );
    for (sub, initial) in [
        (quest_sub::STAGE, 0),
        (quest_sub::FLAGS, 1),
        (quest_sub::DONE, 0),
        (quest_sub::PEND, 0),
    ] {
        global(
            &mut m,
            SimId::quest_state(&quest, sub),
            GlobalPurpose::QuestState,
            initial,
        );
    }
    m.quests.insert(
        SimId::of(SimKind::Quest, &quest),
        Quest {
            id: SimId::of(SimKind::Quest, &quest),
            editor_id: "PLQuest".into(),
            name: None,
            start_enabled: true,
            repeat_stages: false,
            priority: 0,
            delay_seconds: None,
            script: None,
            vars: Vec::new(),
            stages: vec![Stage {
                id: SimId::stage(&quest, 10),
                index: 10,
                entries: vec![LogEntry {
                    complete: false,
                    fail: false,
                    condition: Cond::Cmp {
                        lhs: value("GetStage", None, quest.clone()),
                        op: CmpOp::Ge,
                        rhs: Expr::Int(10),
                    },
                    text: None,
                    script: Some(script),
                    next_quest: None,
                }],
            }],
            objectives: Vec::new(),
            condition: Cond::True,
        },
    );
    // Two maps: the yard (an exterior of the worldspace) and the shed.
    let mut facts = LowerFacts {
        placement: Placement::new(
            [("plyard", 1u32), ("plshed", 2)]
                .iter()
                .map(|&(map, number)| PlacedObject {
                    map: map.into(),
                    map_number: number,
                    hex: 100 + number,
                    kind: PlacedKind::Scenery,
                    object_id: Some(number),
                    pid: Some(0x0200_0001),
                    reference: Some(key(0x700 + number)),
                    base: Some(key(0x710)),
                    ..PlacedObject::default()
                })
                .collect(),
        ),
        ..LowerFacts::default()
    };
    facts.map_cells.insert("plyard".into(), [key(YARD)].into());
    facts.map_cells.insert("plshed".into(), [key(SHED)].into());
    facts.cells.insert(
        key(YARD),
        CellFact {
            editor_id: Some("PLYard".into()),
            worldspace: Some(key(WORLD)),
            interior: false,
        },
    );
    facts.cells.insert(
        key(SHED),
        CellFact {
            editor_id: Some("PLYardShed".into()),
            worldspace: None,
            interior: true,
        },
    );
    facts.cell_hexes.insert(
        "plyard".into(),
        vec![
            // Columns 10 to 20 of rows 2 to 11.
            (
                key(YARD),
                (2..12).map(|r| [r * 200 + 10, r * 200 + 20]).collect(),
            ),
            (key(0x906), vec![[300, 399]]),
        ],
    );
    facts.cells.insert(
        key(0x906),
        CellFact {
            editor_id: Some("PLField".into()),
            worldspace: Some(key(WORLD)),
            interior: false,
        },
    );
    let out =
        transpile::lower_layer(&m, &facts, &BaseFiles::default(), &SimConfig::default()).unwrap();
    let bytes = &out.lowered.files["scripts/mfquest.int"];
    assert_program_ok("mfquest.int", bytes);
    let order: Vec<SimId> = m
        .globals_in_allocation_order()
        .iter()
        .map(|g| g.id.clone())
        .collect();
    let index = |id: &SimId| order.iter().position(|g| g == id).unwrap();
    let run = |map: i32, hex: i32| -> Vec<i32> {
        let mut world = Host::new(order.len(), 0);
        world.objects.get_mut(&DUDE).unwrap().hex = hex;
        for g in m.globals_in_allocation_order() {
            world.globals[index(&g.id)] = g.initial;
        }
        world.globals[index(&SimId::quest_state(&quest, quest_sub::STAGE))] = 10;
        world.globals[index(&SimId::quest_state(&quest, quest_sub::PEND))] = 1;
        world.map_index = map;
        let mut dispatcher = Instance::load("mfquest.int", bytes, &mut world);
        dispatcher.call(&mut world, "start");
        results.iter().map(|r| world.globals[index(r)]).collect()
    };
    // The yard map is made of the yard cell (hexes 410 to 420 and on) and
    // a field (300 to 399): in the yard by its hexes only. The shed is one
    // cell as before.
    assert_eq!(run(1, 415), vec![0, 1, 1]);
    assert_eq!(run(1, 350), vec![0, 1, 0]);
    assert_eq!(run(2, 250), vec![1, 0, 1]);
    // Its rows and columns, both ends of each and one past them.
    for (hex, inside) in [
        (410, 1),
        (409, 0),
        (420, 1),
        (421, 0),
        (1010, 1),
        (1020, 1),
        (1021, 0),
        (615, 1),
        (1215, 1),
        (2220, 1),
        (2221, 0),
        (2415, 0),
        (215, 0),
        (199, 0),
        (-1, 0),
    ] {
        assert_eq!(run(1, hex), vec![0, 1, inside], "{hex}");
    }
    assert!(
        out.plan.sources["mfquest"].contains("tile_num"),
        "the dispatcher reads the player's hex"
    );
}

#[test]
fn the_source_clock_globals_read_the_engine_clock() {
    let quest = key(0x100);
    let mut m = Module::default();
    let days = SimId::of(SimKind::Global, &key(0x650));
    let month = SimId::of(SimKind::Global, &key(0x651));
    let result = SimId::of(SimKind::Global, &key(0x652));
    let result_month = SimId::of(SimKind::Global, &key(0x653));
    for (id, name) in [(&days, "GAMEDAYSPASSED"), (&month, "GAMEMONTH")] {
        m.globals.insert(
            id.clone(),
            Global {
                id: id.clone(),
                purpose: GlobalPurpose::Glob,
                name: name.into(),
                ty: VarTy::Float,
                initial: 0,
            },
        );
    }
    global(&mut m, result.clone(), GlobalPurpose::Glob, -1);
    global(&mut m, result_month.clone(), GlobalPurpose::Glob, -1);
    let body = vec![
        Stmt::Set(get(&result), Expr::Var(get(&days))),
        Stmt::Set(get(&result_month), Expr::Var(get(&month))),
    ];
    let script = SimId::stage_script(&quest, 10, 0);
    m.scripts.insert(
        script.clone(),
        IrScript {
            id: script.clone(),
            editor_id: "Stage".into(),
            kind: ScriptKind::Result(ResultOwner::Stage(SimId::stage(&quest, 10))),
            vars: Vec::new(),
            blocks: vec![Block {
                event: Event::Result,
                body,
            }],
            diagnostics: Vec::new(),
        },
    );
    for (sub, initial) in [
        (quest_sub::STAGE, 10),
        (quest_sub::FLAGS, 1),
        (quest_sub::DONE, 0),
        (quest_sub::PEND, 1),
    ] {
        global(
            &mut m,
            SimId::quest_state(&quest, sub),
            GlobalPurpose::QuestState,
            initial,
        );
    }
    m.quests.insert(
        SimId::of(SimKind::Quest, &quest),
        Quest {
            id: SimId::of(SimKind::Quest, &quest),
            editor_id: "PLClock".into(),
            name: None,
            start_enabled: true,
            repeat_stages: false,
            priority: 0,
            delay_seconds: None,
            script: None,
            vars: Vec::new(),
            stages: vec![Stage {
                id: SimId::stage(&quest, 10),
                index: 10,
                entries: vec![LogEntry {
                    complete: false,
                    fail: false,
                    condition: Cond::True,
                    text: None,
                    script: Some(script),
                    next_quest: None,
                }],
            }],
            objectives: Vec::new(),
            condition: Cond::True,
        },
    );
    let out = transpile::lower_layer(
        &m,
        &LowerFacts::default(),
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .unwrap();
    let bytes = &out.lowered.files["scripts/mfquest.int"];
    let order: Vec<SimId> = m
        .globals_in_allocation_order()
        .iter()
        .map(|g| g.id.clone())
        .collect();
    let index = |id: &SimId| order.iter().position(|g| g == id).unwrap();
    let mut world = Host::new(order.len(), 0);
    for g in m.globals_in_allocation_order() {
        world.globals[index(&g.id)] = g.initial;
    }
    world.game_time = 3 * 864_000 + 1;
    let mut dispatcher = Instance::load("mfquest.int", bytes, &mut world);
    dispatcher.call(&mut world, "start");
    // GameDaysPassed: 3 days and a tenth of a second, stored as a whole
    // number in an integer global; GameMonth: the engine's month (1 in
    // the test host) from 0.
    assert_eq!(world.globals[index(&result)], 3);
    assert_eq!(world.globals[index(&result_month)], 0);
}

#[test]
fn get_distance_to_a_marker_measures_to_its_hex_on_its_map() {
    // A stage script: `set result to player.GetDistance <marker>`. The
    // marker stands on the shed (map 2), hex 10100, elevation 1; it has no
    // object, so no slot.
    let quest = key(0x100);
    let marker = key(0x720);
    let mut m = Module::default();
    let result = SimId::of(SimKind::Global, &key(0x654));
    global(&mut m, result.clone(), GlobalPurpose::Glob, -1);
    let body = vec![Stmt::Set(
        get(&result),
        Expr::Call(Box::new(Call {
            func: Func::Known(FuncId::named("GetDistance").unwrap()),
            on: Some(RefExpr::Player),
            args: vec![Expr::Ref(RefExpr::Placed(marker.clone()))],
        })),
    )];
    let script = SimId::stage_script(&quest, 10, 0);
    m.scripts.insert(
        script.clone(),
        IrScript {
            id: script.clone(),
            editor_id: "Stage".into(),
            kind: ScriptKind::Result(ResultOwner::Stage(SimId::stage(&quest, 10))),
            vars: Vec::new(),
            blocks: vec![Block {
                event: Event::Result,
                body,
            }],
            diagnostics: Vec::new(),
        },
    );
    for (sub, initial) in [
        (quest_sub::STAGE, 10),
        (quest_sub::FLAGS, 1),
        (quest_sub::DONE, 0),
        (quest_sub::PEND, 1),
    ] {
        global(
            &mut m,
            SimId::quest_state(&quest, sub),
            GlobalPurpose::QuestState,
            initial,
        );
    }
    m.quests.insert(
        SimId::of(SimKind::Quest, &quest),
        Quest {
            id: SimId::of(SimKind::Quest, &quest),
            editor_id: "PLMarkerDistance".into(),
            name: None,
            start_enabled: true,
            repeat_stages: false,
            priority: 0,
            delay_seconds: None,
            script: None,
            vars: Vec::new(),
            stages: vec![Stage {
                id: SimId::stage(&quest, 10),
                index: 10,
                entries: vec![LogEntry {
                    complete: false,
                    fail: false,
                    condition: Cond::True,
                    text: None,
                    script: Some(script),
                    next_quest: None,
                }],
            }],
            objectives: Vec::new(),
            condition: Cond::True,
        },
    );
    let facts = LowerFacts {
        placement: Placement::new(vec![PlacedObject {
            map: "plshed".into(),
            map_number: 2,
            elevation: 1,
            hex: 10100,
            kind: PlacedKind::Scenery,
            reference: Some(marker),
            marker: true,
            ..PlacedObject::default()
        }]),
        ..LowerFacts::default()
    };
    let out =
        transpile::lower_layer(&m, &facts, &BaseFiles::default(), &SimConfig::default()).unwrap();
    let bytes = &out.lowered.files["scripts/mfquest.int"];
    assert_program_ok("mfquest.int", bytes);
    let order: Vec<SimId> = m
        .globals_in_allocation_order()
        .iter()
        .map(|g| g.id.clone())
        .collect();
    let index = |id: &SimId| order.iter().position(|g| g == id).unwrap();
    let run = |map: i32, hex: i32, elevation: i32| -> i32 {
        let mut world = Host::new(order.len(), 0);
        for g in m.globals_in_allocation_order() {
            world.globals[index(&g.id)] = g.initial;
        }
        world.map_index = map;
        let dude = world.objects.get_mut(&DUDE).unwrap();
        dude.hex = hex;
        dude.elevation = elevation;
        let mut dispatcher = Instance::load("mfquest.int", bytes, &mut world);
        dispatcher.call(&mut world, "start");
        world.globals[index(&result)]
    };
    let units = transpile::packages::UNITS_PER_HEX;
    // Three hexes along the row on the marker's map and elevation.
    assert_eq!(run(2, 10103, 1), 3 * units);
    // One floor down: a storey more, near and far. On no hex, or on another
    // map: far away.
    let storey = transpile::packages::UNITS_PER_STOREY;
    assert_eq!(run(2, 10103, 0), 3 * units + storey);
    assert_eq!(run(2, 10180, 0), 80 * units + storey);
    assert_eq!(run(2, -1, 0), 1_000_000);
    assert_eq!(run(1, 10103, 1), 1_000_000);
}
