//! The quest dispatcher at the sizes real slices reach (regressions of the
//! Super-Duper Mart and Megaton layers): a stage script that switches an
//! enable group (its `grp_<n>` applier must be emitted), and a dispatcher
//! of hundreds of quests and thousands of stages that the engine's stack
//! model must accept with no finding.

mod support;

use support::{Instance, Obj, World, assert_program_ok};
use transpile::ir::{
    BaseFiles, Block, Call, CmpOp, Cond, EnableGroup, Event, Expr, FormKey, Func, FuncId, Global,
    GlobalPurpose, LogEntry, Module, Objective, PlacedKind, PlacedObject, Placement, Quest,
    RefExpr, ResultOwner, Script, ScriptKind, SimConfig, SimId, SimKind, Stage, Stmt, VarRef,
    VarTy, quest_sub,
};
use transpile::lower_layer;
use transpile::lowered::LowerFacts;

fn key(id: u32) -> FormKey {
    FormKey::new("big.esm", id)
}

fn call(name: &str, on: Option<RefExpr>, args: Vec<Expr>) -> Stmt {
    Stmt::Call(Call {
        func: Func::Known(FuncId::named(name).expect(name)),
        on,
        args,
    })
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

/// A quest of `stages` stages (indices 10, 20, ...), each with one log
/// entry whose script runs `body(stage)`, `objectives` objectives, and its
/// quest-state globals as the middle allocates them.
fn add_quest(
    m: &mut Module,
    form: FormKey,
    stages: u32,
    objectives: i32,
    game_mode: Option<Vec<Stmt>>,
    body: impl Fn(i16) -> Vec<Stmt>,
) {
    let quest = SimId::of(SimKind::Quest, &form);
    let mut stage_list = Vec::new();
    for s in 1..=stages {
        let index = (s * 10) as i16;
        let script = SimId::stage_script(&form, index, 0);
        m.scripts.insert(
            script.clone(),
            Script {
                id: script.clone(),
                editor_id: "Stage".into(),
                kind: ScriptKind::Result(ResultOwner::Stage(SimId::stage(&form, index))),
                vars: Vec::new(),
                blocks: vec![Block {
                    event: Event::Result,
                    body: body(index),
                }],
                diagnostics: Vec::new(),
            },
        );
        stage_list.push(Stage {
            id: SimId::stage(&form, index),
            index,
            entries: vec![LogEntry {
                complete: s == stages,
                fail: false,
                condition: Cond::Cmp {
                    lhs: Expr::Call(Box::new(Call {
                        func: Func::Known(FuncId::named("GetStage").unwrap()),
                        on: None,
                        args: vec![Expr::Form(form.clone())],
                    })),
                    op: CmpOp::Ge,
                    rhs: Expr::Int(i32::from(index)),
                },
                text: None,
                script: Some(script),
                next_quest: None,
            }],
        });
    }
    let script = game_mode.map(|body| {
        let id = SimId::of(SimKind::Script, &form.clone());
        m.scripts.insert(
            id.clone(),
            Script {
                id: id.clone(),
                editor_id: "QuestScript".into(),
                kind: ScriptKind::Quest,
                vars: Vec::new(),
                blocks: vec![Block {
                    event: Event::GameMode,
                    body,
                }],
                diagnostics: Vec::new(),
            },
        );
        id
    });
    let objectives: Vec<Objective> = (1..=objectives)
        .map(|i| Objective {
            id: SimId::objective(&form, i * 10),
            index: i * 10,
            text: None,
            targets: Vec::new(),
        })
        .collect();
    global(
        m,
        SimId::quest_state(&form, quest_sub::STAGE),
        GlobalPurpose::QuestState,
        0,
    );
    global(
        m,
        SimId::quest_state(&form, quest_sub::FLAGS),
        GlobalPurpose::QuestState,
        1,
    );
    for i in 0..stages.div_ceil(31) {
        global(
            m,
            SimId::quest_state(&form, quest_sub::DONE + i),
            GlobalPurpose::QuestState,
            0,
        );
        global(
            m,
            SimId::quest_state(&form, quest_sub::PEND + i),
            GlobalPurpose::QuestState,
            0,
        );
    }
    for o in &objectives {
        global(m, o.id.clone(), GlobalPurpose::QuestState, 0);
    }
    m.quests.insert(
        quest.clone(),
        Quest {
            id: quest,
            editor_id: format!("Q{}", form.as_str()),
            name: None,
            start_enabled: true,
            repeat_stages: false,
            priority: 0,
            delay_seconds: None,
            script,
            vars: Vec::new(),
            stages: stage_list,
            objectives,
            condition: Cond::True,
        },
    );
}

fn dispatcher_bytes(m: &Module, facts: &LowerFacts) -> Vec<u8> {
    let out = lower_layer(m, facts, &BaseFiles::default(), &SimConfig::default())
        .expect("the module lowers");
    out.lowered.files["scripts/mfquest.int"].clone()
}

fn placed(map_number: u32, reference: &FormKey, hex: u32, pid: u32, hidden: bool) -> PlacedObject {
    PlacedObject {
        map: "big".into(),
        map_number,
        elevation: 0,
        hex,
        kind: PlacedKind::Scenery,
        object_id: Some(hex),
        pid: Some(pid),
        reference: Some(reference.clone()),
        base: Some(key(0x900)),
        hidden,
        ..PlacedObject::default()
    }
}

#[test]
fn a_stage_script_that_enables_a_group_emits_its_applier_and_runs() {
    let mut m = Module::default();
    let parent = key(0x500);
    let child = key(0x501);
    let group = SimId::of(SimKind::Group, &parent);
    m.groups.insert(
        group.clone(),
        EnableGroup {
            id: group.clone(),
            initially_enabled: false,
            children: vec![(child.clone(), false)],
        },
    );
    global(&mut m, group.clone(), GlobalPurpose::Group, 0);
    let quest = key(0x100);
    add_quest(&mut m, quest.clone(), 1, 0, None, |_| {
        vec![call(
            "Enable",
            Some(RefExpr::Placed(parent.clone())),
            Vec::new(),
        )]
    });
    let facts = LowerFacts {
        placement: Placement::new(vec![placed(1, &child, 1234, 0x0200_0001, true)]),
        ..LowerFacts::default()
    };
    let bytes = dispatcher_bytes(&m, &facts);
    let program = assert_program_ok("mfquest.int", &bytes);
    assert!(program.find_procedure(b"grp_1", true).is_some());

    // Run it: stage 10 pending, the dispatcher runs its script.
    let order: Vec<SimId> = m
        .globals_in_allocation_order()
        .iter()
        .map(|g| g.id.clone())
        .collect();
    let index = |id: &SimId| order.iter().position(|g| g == id).unwrap();
    let mut world = World::new(order.len(), 0);
    world.globals[index(&SimId::quest_state(&quest, quest_sub::FLAGS))] = 1;
    world.globals[index(&SimId::quest_state(&quest, quest_sub::STAGE))] = 10;
    world.globals[index(&SimId::quest_state(&quest, quest_sub::PEND))] = 1;
    world.objects.insert(
        7,
        Obj {
            pid: 0x0200_0001,
            hex: 1234,
            hidden: true,
            ..Obj::default()
        },
    );
    let mut dispatcher = Instance::load("mfquest.int", &bytes, &mut world);
    dispatcher.call(&mut world, "start");
    assert_eq!(world.globals[index(&group)], 1, "the group is on");
    assert!(!world.objects[&7].hidden, "its child is shown at once");
}

#[test]
fn a_dispatcher_of_hundreds_of_quests_has_no_stack_finding() {
    let mut m = Module::default();
    let parent = key(0x500);
    let group = SimId::of(SimKind::Group, &parent);
    m.groups.insert(
        group.clone(),
        EnableGroup {
            id: group.clone(),
            initially_enabled: true,
            children: Vec::new(),
        },
    );
    global(&mut m, group, GlobalPurpose::Group, 1);
    let count = SimId::of(SimKind::Global, &key(0x600));
    global(&mut m, count.clone(), GlobalPurpose::Glob, 0);
    // 400 quests of 12 stages, each stage script setting the next stage,
    // an objective, a group and a global; half with a long GameMode body.
    for q in 0..400u32 {
        let form = key(0x1000 + q);
        let other = form.clone();
        let var = count.clone();
        let parent = parent.clone();
        let game_mode = (q % 2 == 0).then(|| {
            (0..40)
                .map(|i| Stmt::If {
                    arms: vec![(
                        Expr::Binary(
                            transpile::ir::BinOp::Cmp(CmpOp::Gt),
                            Box::new(Expr::Var(VarRef::Global(count.clone()))),
                            Box::new(Expr::Int(i)),
                        ),
                        vec![
                            call(
                                "SetStage",
                                None,
                                vec![Expr::Form(form.clone()), Expr::Int(20)],
                            ),
                            Stmt::Set(
                                VarRef::Global(count.clone()),
                                Expr::Binary(
                                    transpile::ir::BinOp::Div,
                                    Box::new(Expr::Var(VarRef::Global(count.clone()))),
                                    Box::new(Expr::Var(VarRef::Global(count.clone()))),
                                ),
                            ),
                        ],
                    )],
                    otherwise: Vec::new(),
                })
                .collect()
        });
        add_quest(&mut m, form.clone(), 12, 3, game_mode, move |stage| {
            vec![
                call(
                    "SetStage",
                    None,
                    vec![Expr::Form(other.clone()), Expr::Int(i32::from(stage) + 10)],
                ),
                call(
                    "SetObjectiveDisplayed",
                    None,
                    vec![Expr::Form(other.clone()), Expr::Int(10), Expr::Int(1)],
                ),
                call("Disable", Some(RefExpr::Placed(parent.clone())), Vec::new()),
                Stmt::Set(
                    VarRef::Global(var.clone()),
                    Expr::Binary(
                        transpile::ir::BinOp::Add,
                        Box::new(Expr::Var(VarRef::Global(var.clone()))),
                        Box::new(Expr::Int(1)),
                    ),
                ),
            ]
        });
    }
    let bytes = dispatcher_bytes(&m, &LowerFacts::default());
    assert!(
        bytes.len() > 500_000,
        "a realistic size: {} bytes",
        bytes.len()
    );
    let program = assert_program_ok("mfquest.int", &bytes);
    assert!(program.find_procedure(b"grp_1", true).is_some());
    // Due times are bounded: 64 polling buckets for 200 polled quests.
    let polls = program
        .procedures()
        .iter()
        .filter(|p| p.name.starts_with(b"q_poll"))
        .count();
    assert_eq!(polls, 64);
}

// ---- every passing log entry runs (spec 6.2, owner decision of 2026-11-26)

/// `global_var(g) == value` as a condition.
fn global_is(g: &SimId, value: i32) -> Cond {
    Cond::Cmp {
        lhs: Expr::Var(VarRef::Global(g.clone())),
        op: CmpOp::Eq,
        rhs: Expr::Int(value),
    }
}

/// `set g to value`.
fn set_global(g: &SimId, value: i32) -> Stmt {
    Stmt::Set(VarRef::Global(g.clone()), Expr::Int(value))
}

/// A quest with one stage (10) whose log entries are `entries`
/// (condition, script body), in order; returns the quest form.
fn one_stage_quest(m: &mut Module, entries: Vec<(Cond, Vec<Stmt>)>) -> FormKey {
    let form = key(0x100);
    add_quest(m, form.clone(), 1, 0, None, |_| Vec::new());
    let quest = SimId::of(SimKind::Quest, &form);
    let mut log = Vec::new();
    for (number, (condition, body)) in entries.into_iter().enumerate() {
        let script = SimId::stage_script(&form, 10, number as u32);
        m.scripts.insert(
            script.clone(),
            Script {
                id: script.clone(),
                editor_id: "Stage".into(),
                kind: ScriptKind::Result(ResultOwner::Stage(SimId::stage(&form, 10))),
                vars: Vec::new(),
                blocks: vec![Block {
                    event: Event::Result,
                    body,
                }],
                diagnostics: Vec::new(),
            },
        );
        log.push(LogEntry {
            complete: false,
            fail: false,
            condition,
            text: None,
            script: Some(script),
            next_quest: None,
        });
    }
    m.quests.get_mut(&quest).unwrap().stages[0].entries = log;
    form
}

/// Lowers `m`, sets stage 10 of `quest` (stage, done and pending bits),
/// applies `before`, runs the dispatcher once and returns a reader of the
/// globals afterwards.
fn run_pending(
    m: &Module,
    quest: &FormKey,
    before: &[(SimId, i32)],
) -> impl Fn(&SimId) -> i32 + use<> {
    let bytes = dispatcher_bytes(m, &LowerFacts::default());
    assert_program_ok("mfquest.int", &bytes);
    let order: Vec<SimId> = m
        .globals_in_allocation_order()
        .iter()
        .map(|g| g.id.clone())
        .collect();
    let index = |id: &SimId| order.iter().position(|g| g == id).unwrap();
    let mut world = World::new(order.len(), 0);
    for (i, g) in m.globals_in_allocation_order().iter().enumerate() {
        world.globals[i] = g.initial;
    }
    world.globals[index(&SimId::quest_state(quest, quest_sub::STAGE))] = 10;
    world.globals[index(&SimId::quest_state(quest, quest_sub::DONE))] = 1;
    world.globals[index(&SimId::quest_state(quest, quest_sub::PEND))] = 1;
    for (id, value) in before {
        world.globals[index(id)] = *value;
    }
    let mut dispatcher = Instance::load("mfquest.int", &bytes, &mut world);
    dispatcher.call(&mut world, "start");
    assert_eq!(
        world.globals[index(&SimId::quest_state(quest, quest_sub::PEND))],
        0,
        "the pending bit is cleared"
    );
    let globals = world.globals;
    move |id: &SimId| globals[order.iter().position(|g| g == id).unwrap()]
}

fn flag_globals(m: &mut Module, n: u32) -> Vec<SimId> {
    (0..n)
        .map(|i| {
            let id = SimId::of(SimKind::Global, &key(0x700 + i));
            global(m, id.clone(), GlobalPurpose::Glob, 0);
            id
        })
        .collect()
}

#[test]
fn every_passing_log_entry_of_a_stage_runs_in_order() {
    // Three entries: the first and third pass, the second does not.
    let mut m = Module::default();
    let g = flag_globals(&mut m, 4);
    let (gate, ran) = (&g[0], &g[1..]);
    let quest = one_stage_quest(
        &mut m,
        vec![
            (global_is(gate, 0), vec![set_global(&ran[0], 1)]),
            (global_is(gate, 1), vec![set_global(&ran[1], 1)]),
            (Cond::True, vec![set_global(&ran[2], 1)]),
        ],
    );
    let value = run_pending(&m, &quest, &[]);
    assert_eq!(value(&ran[0]), 1, "the first entry ran");
    assert_eq!(value(&ran[1]), 0, "the second entry's condition fails");
    assert_eq!(value(&ran[2]), 1, "the third entry ran after the first");
}

#[test]
fn an_earlier_log_entry_can_change_a_later_entrys_condition() {
    // The source evaluates the entries one after another: the first
    // entry's script sets the gate the second entry tests, so both run;
    // the third tests the gate's old value and no longer passes.
    let mut m = Module::default();
    let g = flag_globals(&mut m, 4);
    let (gate, ran) = (&g[0], &g[1..]);
    let quest = one_stage_quest(
        &mut m,
        vec![
            (
                global_is(gate, 0),
                vec![set_global(gate, 1), set_global(&ran[0], 1)],
            ),
            (global_is(gate, 1), vec![set_global(&ran[1], 1)]),
            (global_is(gate, 0), vec![set_global(&ran[2], 1)]),
        ],
    );
    let value = run_pending(&m, &quest, &[]);
    assert_eq!(value(gate), 1);
    assert_eq!(value(&ran[0]), 1, "the first entry ran");
    assert_eq!(value(&ran[1]), 1, "the second sees the first entry's write");
    assert_eq!(value(&ran[2]), 0, "the third sees it too and fails");

    // With the gate already set, only the second entry runs.
    let value = run_pending(&m, &quest, &[(gate.clone(), 1)]);
    assert_eq!((value(&ran[0]), value(&ran[1]), value(&ran[2])), (0, 1, 0));
}

#[test]
fn a_stage_of_fifteen_conditional_entries_passes_the_stack_model() {
    // Like a real objectives quest: 15 entries, the first two
    // complementary, the others on a stage-done term or a compound
    // condition. Every entry whose condition passes runs.
    let mut m = Module::default();
    let g = flag_globals(&mut m, 16);
    let (gate, ran) = (&g[0], &g[1..]);
    let entries: Vec<(Cond, Vec<Stmt>)> = (0..15)
        .map(|i| {
            let condition = match i {
                0 => global_is(gate, 0),
                1 => global_is(gate, 1),
                _ if i % 3 == 0 => Cond::All(vec![
                    global_is(gate, 0),
                    Cond::Any(vec![global_is(&ran[0], 1), global_is(&ran[1], 1)]),
                ]),
                _ => Cond::Cmp {
                    lhs: Expr::Call(Box::new(Call {
                        func: Func::Known(FuncId::named("GetStageDone").unwrap()),
                        on: None,
                        args: vec![Expr::Form(key(0x100)), Expr::Int(10)],
                    })),
                    op: CmpOp::Eq,
                    rhs: Expr::Int(1),
                },
            };
            (condition, vec![set_global(&ran[i], 1)])
        })
        .collect();
    let quest = one_stage_quest(&mut m, entries);
    let value = run_pending(&m, &quest, &[]);
    let ran_values: Vec<i32> = ran.iter().map(value).collect();
    assert_eq!(
        ran_values,
        vec![1, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1]
    );
}

// ---- a quest body's GetSecondsPassed is the game time since its last poll

#[test]
fn a_quest_bodys_seconds_passed_is_the_game_time_since_its_last_poll() {
    // A quest of a 0.01 s delay counts a timer down by GetSecondsPassed.
    // The dispatcher polls far less often than that (each of its runs),
    // so the seconds are measured, not the delay: 0.1 s at the first poll
    // (one step), then the 2.5 s of game time that passed.
    let mut m = Module::default();
    let g = flag_globals(&mut m, 1);
    let quest = key(0x100);
    let seconds = Expr::Call(Box::new(Call {
        func: Func::Known(FuncId::named("GetSecondsPassed").unwrap()),
        on: None,
        args: Vec::new(),
    }));
    let body = vec![Stmt::Set(
        VarRef::Global(g[0].clone()),
        Expr::Binary(
            transpile::ir::BinOp::Mul,
            Box::new(seconds),
            Box::new(Expr::Int(100)),
        ),
    )];
    add_quest(&mut m, quest.clone(), 1, 0, Some(body), |_| Vec::new());
    m.quests
        .get_mut(&SimId::of(SimKind::Quest, &quest))
        .unwrap()
        .delay_seconds = Some(0.01);
    let bytes = dispatcher_bytes(&m, &LowerFacts::default());
    assert_program_ok("mfquest.int", &bytes);
    let order: Vec<SimId> = m
        .globals_in_allocation_order()
        .iter()
        .map(|g| g.id.clone())
        .collect();
    let index = |id: &SimId| order.iter().position(|g| g == id).unwrap();
    let mut world = World::new(order.len(), 0);
    for (i, g) in m.globals_in_allocation_order().iter().enumerate() {
        world.globals[i] = g.initial;
    }
    let mut dispatcher = Instance::load("mfquest.int", &bytes, &mut world);
    dispatcher.call(&mut world, "start");
    assert_eq!(
        world.globals[index(&g[0])],
        10,
        "one step at the first poll"
    );
    world.game_time += 25;
    dispatcher.call(&mut world, "start");
    assert_eq!(
        world.globals[index(&g[0])],
        250,
        "the 2.5 s since the last poll, not the 0.01 s delay"
    );
}

// ---- nothing is polled while no map is loaded (contracts 14.131)

#[test]
fn no_quest_is_polled_with_the_world_map_open_and_every_one_on_the_next_map() {
    let mut m = Module::default();
    let g = flag_globals(&mut m, 1);
    let quest = key(0x100);
    let body = vec![Stmt::Set(
        VarRef::Global(g[0].clone()),
        Expr::Binary(
            transpile::ir::BinOp::Add,
            Box::new(Expr::Var(VarRef::Global(g[0].clone()))),
            Box::new(Expr::Int(1)),
        ),
    )];
    add_quest(&mut m, quest, 1, 0, Some(body), |_| Vec::new());
    let bytes = dispatcher_bytes(&m, &LowerFacts::default());
    assert_program_ok("mfquest.int", &bytes);
    let order: Vec<SimId> = m
        .globals_in_allocation_order()
        .iter()
        .map(|g| g.id.clone())
        .collect();
    let polls = order.iter().position(|id| *id == g[0]).unwrap();
    let mut world = World::new(order.len(), 0);
    for (i, g) in m.globals_in_allocation_order().iter().enumerate() {
        world.globals[i] = g.initial;
    }
    let mut dispatcher = Instance::load("mfquest.int", &bytes, &mut world);
    dispatcher.call(&mut world, "start");
    assert_eq!(world.globals[polls], 1, "on the first map");

    // He leaves for the world map; the poll falls due there.
    world.map_index = -1;
    world.game_time += 1000;
    dispatcher.call(&mut world, "start");
    assert_eq!(world.globals[polls], 1, "with no map loaded");
    world.map_index = 2;
    dispatcher.call(&mut world, "start");
    assert_eq!(world.globals[polls], 2, "at once on the next map");

    // A game saved on the world map: the program starts afresh there, the
    // globals are the save's.
    world.map_index = -1;
    world.game_time += 1000;
    let mut loaded = Instance::load("mfquest.int", &bytes, &mut world);
    loaded.call(&mut world, "start");
    assert_eq!(world.globals[polls], 2, "loaded with no map");
    world.map_index = 1;
    loaded.call(&mut world, "start");
    assert_eq!(world.globals[polls], 3, "after the load, on a map");
}

// ---- a stage that is done is not run again (contracts 14.91)

/// Stage 10's script sets stage 20, named by `literal` or by a global that
/// holds 20; returns (stage global, stage 20's script ran).
fn set_stage_20(repeat: bool, literal: bool, done_before: bool) -> (i32, i32) {
    let mut m = Module::default();
    let g = flag_globals(&mut m, 2);
    let (ran, held) = (g[0].clone(), g[1].clone());
    let form = key(0x100);
    let named = if literal {
        Expr::Int(20)
    } else {
        Expr::Var(VarRef::Global(held.clone()))
    };
    add_quest(&mut m, form.clone(), 2, 0, None, |stage| {
        if stage == 10 {
            vec![call(
                "SetStage",
                None,
                vec![Expr::Form(key(0x100)), named.clone()],
            )]
        } else {
            vec![set_global(&ran, 1)]
        }
    });
    m.quests
        .get_mut(&SimId::of(SimKind::Quest, &form))
        .unwrap()
        .repeat_stages = repeat;
    // Stage 10 is done and pending (`run_pending`); stage 20 is bit 1.
    let done = SimId::quest_state(&form, quest_sub::DONE);
    let mut before = vec![(held, 20)];
    if done_before {
        before.push((done, 0b11));
    }
    let value = run_pending(&m, &form, &before);
    (
        value(&SimId::quest_state(&form, quest_sub::STAGE)),
        value(&ran),
    )
}

#[test]
fn a_stage_that_is_done_is_not_run_again() {
    for literal in [true, false] {
        assert_eq!(set_stage_20(false, literal, false), (20, 1), "{literal}");
        assert_eq!(set_stage_20(false, literal, true), (10, 0), "{literal}");
    }
}

#[test]
fn a_quest_that_allows_repeated_stages_runs_a_done_stage_again() {
    for literal in [true, false] {
        assert_eq!(set_stage_20(true, literal, false), (20, 1), "{literal}");
        assert_eq!(set_stage_20(true, literal, true), (20, 1), "{literal}");
    }
}

/// The new-game hand-off (contracts 11.19): an intro quest that only its
/// own code starts sets stage 0 of a start-enabled quest. The converted
/// game never plays the intro, so the dispatcher sets that stage 0 once at
/// a new game; a stage 0 set from code outside every quest, or by nothing,
/// is left alone.
#[test]
fn a_new_game_sets_stage_0_that_only_a_skipped_intro_sets() {
    let mut m = Module::default();
    let flag = SimId::of(SimKind::Global, &key(0x2ff));
    global(&mut m, flag.clone(), GlobalPurpose::Actor, 0);
    let opening = key(0x201);
    let outside = key(0x202);
    let intro = key(0x200);
    // The opening and the other start-enabled quest: one stage, index 0.
    for (form, body) in [
        (opening.clone(), vec![set_global(&flag, 1)]),
        (outside.clone(), Vec::new()),
    ] {
        add_quest(&mut m, form.clone(), 1, 0, None, |_| Vec::new());
        let quest = m.quests.get_mut(&SimId::of(SimKind::Quest, &form)).unwrap();
        let stage = &mut quest.stages[0];
        stage.index = 0;
        stage.id = SimId::stage(&form, 0);
        stage.entries[0].condition = Cond::True;
        let script = stage.entries[0].script.clone().unwrap();
        let s = m.scripts.get_mut(&script).unwrap();
        s.kind = ScriptKind::Result(ResultOwner::Stage(SimId::stage(&form, 0)));
        s.blocks[0].body = body;
    }
    // The intro: not start enabled, starts itself, and its stage 10 sets
    // the opening's stage 0.
    add_quest(
        &mut m,
        intro.clone(),
        1,
        0,
        Some(vec![call(
            "SetStage",
            None,
            vec![Expr::Form(intro.clone()), Expr::Int(10)],
        )]),
        |_| {
            vec![call(
                "SetStage",
                None,
                vec![Expr::Form(key(0x201)), Expr::Int(0)],
            )]
        },
    );
    m.quests
        .get_mut(&SimId::of(SimKind::Quest, &intro))
        .unwrap()
        .start_enabled = false;
    // An object script outside every quest sets the other one's stage 0.
    let object = SimId::of(SimKind::Script, &key(0x203));
    m.scripts.insert(
        object.clone(),
        Script {
            id: object,
            editor_id: "Lever".into(),
            kind: ScriptKind::Object,
            vars: Vec::new(),
            blocks: vec![Block {
                event: Event::OnActivate,
                body: vec![call(
                    "SetStage",
                    None,
                    vec![Expr::Form(outside.clone()), Expr::Int(0)],
                )],
            }],
            diagnostics: Vec::new(),
        },
    );
    assert_eq!(
        transpile::quest::new_game_openings(&m),
        vec![opening.clone()]
    );

    let bytes = dispatcher_bytes(&m, &LowerFacts::default());
    assert_program_ok("mfquest.int", &bytes);
    let order: Vec<SimId> = m
        .globals_in_allocation_order()
        .iter()
        .map(|g| g.id.clone())
        .collect();
    let index = |id: &SimId| order.iter().position(|g| g == id).unwrap();
    let mut world = World::new(order.len(), 0);
    for (i, g) in m.globals_in_allocation_order().iter().enumerate() {
        world.globals[i] = g.initial;
    }
    let mut dispatcher = Instance::load("mfquest.int", &bytes, &mut world);
    dispatcher.call(&mut world, "start");
    assert_eq!(world.globals[index(&flag)], 1, "the opening's stage 0 ran");
    assert_eq!(
        world.globals[index(&SimId::quest_state(&opening, quest_sub::DONE))],
        1,
        "stage 0 done"
    );
    assert_eq!(
        world.globals[index(&SimId::quest_state(&outside, quest_sub::DONE))],
        0,
        "a stage 0 the game's own code sets is left alone"
    );
    // A reload starts the dispatcher afresh: the done bit keeps stage 0
    // from running twice.
    world.globals[index(&flag)] = 0;
    let mut reloaded = Instance::load("mfquest.int", &bytes, &mut world);
    reloaded.call(&mut world, "start");
    assert_eq!(world.globals[index(&flag)], 0, "stage 0 runs once");
}

/// The new-game hand-off (contracts 11.19), second case: an intro whose
/// own quest script sets its stage 0 runs only once the source's new-game
/// code has started it. When no opening follows from it, the dispatcher
/// sets the intro's own stage 0 at a new game, once.
#[test]
fn a_new_game_starts_an_intro_that_starts_itself_when_no_opening_follows() {
    let mut m = Module::default();
    let flag = SimId::of(SimKind::Global, &key(0x2ff));
    global(&mut m, flag.clone(), GlobalPurpose::Actor, 0);
    let intro = key(0x300);
    let idle = key(0x301);
    for form in [intro.clone(), idle.clone()] {
        // The quest script sets the quest's own stage 0.
        add_quest(
            &mut m,
            form.clone(),
            1,
            0,
            Some(vec![call(
                "SetStage",
                None,
                vec![Expr::Form(form.clone()), Expr::Int(0)],
            )]),
            |_| Vec::new(),
        );
        // Not start enabled: not running at a new game.
        m.globals
            .get_mut(&SimId::quest_state(&form, quest_sub::FLAGS))
            .unwrap()
            .initial = 0;
        let quest = m.quests.get_mut(&SimId::of(SimKind::Quest, &form)).unwrap();
        quest.start_enabled = false;
        let stage = &mut quest.stages[0];
        stage.index = 0;
        stage.id = SimId::stage(&form, 0);
        stage.entries[0].condition = Cond::True;
        let script = stage.entries[0].script.clone().unwrap();
        let s = m.scripts.get_mut(&script).unwrap();
        s.kind = ScriptKind::Result(ResultOwner::Stage(SimId::stage(&form, 0)));
        if form == intro {
            s.blocks[0].body = vec![set_global(&flag, 1)];
        }
    }
    // Code outside the intro sets a later stage of it, which needs it
    // running already: it still starts itself.
    let dad = SimId::of(SimKind::Script, &key(0x303));
    m.scripts.insert(
        dad.clone(),
        Script {
            id: dad,
            editor_id: "Parent".into(),
            kind: ScriptKind::Object,
            vars: Vec::new(),
            blocks: vec![Block {
                event: Event::OnActivate,
                body: vec![call(
                    "SetStage",
                    None,
                    vec![Expr::Form(intro.clone()), Expr::Int(10)],
                )],
            }],
            diagnostics: Vec::new(),
        },
    );
    // Code outside every quest also starts the second one: not an intro.
    let object = SimId::of(SimKind::Script, &key(0x302));
    m.scripts.insert(
        object.clone(),
        Script {
            id: object,
            editor_id: "Lever".into(),
            kind: ScriptKind::Object,
            vars: Vec::new(),
            blocks: vec![Block {
                event: Event::OnActivate,
                body: vec![call("StartQuest", None, vec![Expr::Form(idle.clone())])],
            }],
            diagnostics: Vec::new(),
        },
    );
    assert_eq!(
        transpile::quest::new_game_openings(&m),
        Vec::<FormKey>::new()
    );
    assert_eq!(
        transpile::quest::new_game_own_starts(&m),
        vec![intro.clone()]
    );

    // The layer's start map is 7: a game that starts on map 9 (a later
    // point of the campaign) leaves the intro alone.
    let facts = LowerFacts {
        start_map: Some(7),
        ..LowerFacts::default()
    };
    let bytes = dispatcher_bytes(&m, &facts);
    assert_program_ok("mfquest.int", &bytes);
    let order: Vec<SimId> = m
        .globals_in_allocation_order()
        .iter()
        .map(|g| g.id.clone())
        .collect();
    let index = |id: &SimId| order.iter().position(|g| g == id).unwrap();
    let fresh = || {
        let mut world = World::new(order.len(), 0);
        for (i, g) in m.globals_in_allocation_order().iter().enumerate() {
            world.globals[i] = g.initial;
        }
        world
    };
    let mut world = fresh();
    world.map_index = 9;
    let mut dispatcher = Instance::load("mfquest.int", &bytes, &mut world);
    dispatcher.call(&mut world, "start");
    assert_eq!(world.globals[index(&flag)], 0, "not on the start map");
    let mut world = fresh();
    world.map_index = 7;
    let mut dispatcher = Instance::load("mfquest.int", &bytes, &mut world);
    dispatcher.call(&mut world, "start");
    assert_eq!(world.globals[index(&flag)], 1, "the intro's stage 0 ran");
    assert_eq!(
        world.globals[index(&SimId::quest_state(&idle, quest_sub::DONE))],
        0,
        "a quest outside code starts is left alone"
    );
}

#[test]
fn fast_timer_quest_in_high_bucket_polls_without_startup_freeze() {
    // Regression for P1.5: when DLC quests push a 0.01 s / 0.1 s timer quest
    // (like VCG01 or VGenericTimer) into a high dispatcher bucket (e.g. 62),
    // its initial due time must stay within its own 1-tick polling period
    // rather than freezing for 3 * 62 = 186 game-time ticks.
    let mut m = Module::default();
    let flag = SimId::of(SimKind::Global, &key(0xF001));
    global(&mut m, flag.clone(), GlobalPurpose::Glob, 0);
    for i in 1..=63u32 {
        let q = key(0x1000 + i);
        let body = if i == 63 {
            vec![Stmt::Set(VarRef::Global(flag.clone()), Expr::Int(1))]
        } else {
            vec![Stmt::Set(
                VarRef::Global(flag.clone()),
                Expr::Var(VarRef::Global(flag.clone())),
            )]
        };
        add_quest(&mut m, q.clone(), 1, 0, Some(body), |_| Vec::new());
        if i == 63 {
            m.quests
                .get_mut(&SimId::of(SimKind::Quest, &q))
                .unwrap()
                .delay_seconds = Some(0.01);
        }
    }
    let bytes = dispatcher_bytes(&m, &LowerFacts::default());
    assert_program_ok("mfquest.int", &bytes);
    let order: Vec<SimId> = m
        .globals_in_allocation_order()
        .iter()
        .map(|g| g.id.clone())
        .collect();
    let index = |id: &SimId| order.iter().position(|g| g == id).unwrap();
    let mut world = World::new(order.len(), 0);
    for (i, g) in m.globals_in_allocation_order().iter().enumerate() {
        world.globals[i] = g.initial;
    }
    world.game_time = 100;
    let mut dispatcher = Instance::load("mfquest.int", &bytes, &mut world);
    dispatcher.call(&mut world, "start");
    assert_eq!(
        world.globals[index(&flag)],
        0,
        "new-game standard quest period (5.0 s) lets initial state settle before first GameMode poll"
    );
    world.game_time = 149;
    dispatcher.call(&mut world, "start");
    assert_eq!(
        world.globals[index(&flag)],
        0,
        "still waiting before the 5.0 s initial period elapses"
    );
    world.game_time = 150;
    dispatcher.call(&mut world, "start");
    assert_eq!(
        world.globals[index(&flag)],
        1,
        "a 0.01 s quest in bucket 62 must poll after the 5.0 s initial period, not freeze for 18.6 s"
    );
}
