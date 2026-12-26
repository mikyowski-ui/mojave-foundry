//! Readers (SPEC-024a Revision 7) from a module built by hand: a
//! skill-locked terminal with a sub-menu whose item's result script sets a
//! quest stage, and a message box with three buttons read back by
//! `GetButtonPressed`, each executed in the VM with the reader's result
//! stubbed (the engine's reader is modal: `mod_reader_open` gives the
//! choice when it closes), every program clean under the engine's loader
//! and stack model. Synthetic data only.

mod support;

use support::{DUDE, Event, Instance, Obj, World, assert_program_ok};
use transpile::ir::{
    BaseFiles, Block, Call, CmpOp, Cond, Event as IrEvent, Expr, FormKey, Func, FuncId, Global,
    GlobalPurpose, Hack, LogEntry, MenuItem, MessageBox, Module, PlacedKind, PlacedObject,
    Placement, Quest, Script, ScriptKind, SimConfig, SimId, SimKind, Stage, Stmt, Terminal,
    TerminalProgram, Text, TextId, TextRole, VarRef, VarTy, quest_sub,
};
use transpile::lowered::{LowerFacts, LowerOutput, ReaderWhat};

fn key(id: u32) -> FormKey {
    FormKey::new("readers.esm", id)
}

const QUEST: u32 = 0x100;
const TERM: u32 = 0x300;
const SUB: u32 = 0x301;
const MESSAGE: u32 = 0x400;
const BOMB: u32 = 0x500;
const BOMB_SCRIPT: u32 = 0x501;
const R_TERM: u32 = 0xc01;
const R_BOMB: u32 = 0xc02;

fn text(m: &mut Module, source: &str) -> TextId {
    m.texts.push(Text {
        owner: SimId::of(SimKind::Text, &key(0x900)),
        source: source.into(),
        role: TextRole::Label,
    });
    TextId(m.texts.len() as u32 - 1)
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

fn call(name: &str, on: Option<transpile::ir::RefExpr>, args: Vec<Expr>) -> Call {
    Call {
        func: Func::Known(FuncId::named(name).expect(name)),
        on,
        args,
    }
}

fn stage_at_least(stage: i32) -> Cond {
    Cond::Cmp {
        lhs: Expr::Call(Box::new(call(
            "GetStage",
            None,
            vec![Expr::Form(key(QUEST))],
        ))),
        op: CmpOp::Ge,
        rhs: Expr::Int(stage),
    }
}

fn result_global(n: u32) -> SimId {
    SimId::of(SimKind::Global, &key(0x700 + n))
}

fn module() -> Module {
    let mut m = Module::default();
    // A quest with stage 10.
    let quest = key(QUEST);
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
            editor_id: "RDQuest".into(),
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
                    script: None,
                    next_quest: None,
                }],
            }],
            objectives: Vec::new(),
            condition: Cond::True,
        },
    );

    // The terminal: Science 50, a sub-menu, an item that sets stage 10, an
    // item shown from stage 10 on.
    let term = SimId::of(SimKind::Terminal, &key(TERM));
    let sub = SimId::of(SimKind::Terminal, &key(SUB));
    let item_script = SimId::of(SimKind::Script, &key(0x310));
    m.scripts.insert(
        item_script.clone(),
        Script {
            id: item_script.clone(),
            editor_id: "OpenVault".into(),
            kind: ScriptKind::Result(transpile::ir::ResultOwner::MenuItem(SimId::new(
                SimKind::MenuItem,
                key(TERM),
                1,
            ))),
            vars: Vec::new(),
            blocks: vec![Block {
                event: IrEvent::Result,
                body: vec![Stmt::Call(call(
                    "SetStage",
                    None,
                    vec![Expr::Form(key(QUEST)), Expr::Int(10)],
                ))],
            }],
            diagnostics: Vec::new(),
        },
    );
    let header = text(&mut m, "VAULT CONTROL");
    let open = text(&mut m, "Open the vault");
    let maint = text(&mut m, "Maintenance");
    let secret = text(&mut m, "Read the secret log");
    let secret_text = text(&mut m, "The vault was never sealed.");
    let sub_header = text(&mut m, "MAINTENANCE");
    let diag = text(&mut m, "Run diagnostics");
    let diag_text = text(&mut m, "All systems nominal.");
    let item = |sub_index: u32, text: TextId| MenuItem {
        id: SimId::new(SimKind::MenuItem, key(TERM), sub_index),
        text,
        result: None,
        add_note: false,
        show_note: None,
        submenu: None,
        script: None,
        condition: Cond::True,
    };
    m.terminals.insert(
        term.clone(),
        Terminal {
            id: term.clone(),
            header: Some(header),
            difficulty: 2,
            flags: 0,
            server: 0,
            password: None,
            items: vec![
                MenuItem {
                    script: Some(item_script),
                    ..item(1, open)
                },
                MenuItem {
                    submenu: Some(sub.clone()),
                    ..item(2, maint)
                },
                MenuItem {
                    result: Some(secret_text),
                    condition: stage_at_least(10),
                    ..item(3, secret)
                },
            ],
        },
    );
    m.terminals.insert(
        sub.clone(),
        Terminal {
            id: sub.clone(),
            header: Some(sub_header),
            difficulty: 0,
            flags: transpile::terminals::UNLOCKED,
            server: 0,
            password: None,
            items: vec![MenuItem {
                id: SimId::new(SimKind::MenuItem, key(SUB), 1),
                result: Some(diag_text),
                ..item(1, diag)
            }],
        },
    );
    m.terminal_programs.insert(
        term.clone(),
        TerminalProgram {
            terminal: term.clone(),
            references: vec![key(R_TERM)],
            menus: vec![term.clone(), sub],
            missing: Vec::new(),
            hack: Some(Hack {
                science: Some(50),
                xp: 25,
                password: None,
            }),
        },
    );
    for s in [
        transpile::terminals::TERMINAL_ATTEMPTS,
        transpile::terminals::TERMINAL_UNLOCKED,
    ] {
        global(&mut m, term.with_sub(s), GlobalPurpose::OnceFlag, 0);
    }
    global(
        &mut m,
        SimId::new(SimKind::MenuItem, key(TERM), 3),
        GlobalPurpose::OnceFlag,
        0,
    );

    // The message box: three buttons, the second shown from stage 10.
    let message = SimId::of(SimKind::Message, &key(MESSAGE));
    let title = text(&mut m, "The bomb");
    let body = text(&mut m, "Wires everywhere.");
    let arm = text(&mut m, "Arm it");
    let disarm = text(&mut m, "Disarm it");
    let leave = text(&mut m, "Leave it");
    m.messages.insert(
        message.clone(),
        MessageBox {
            id: message.clone(),
            editor_id: "RDBombMsg".into(),
            title: Some(title),
            text: Some(body),
            message_box: true,
            buttons: vec![
                (arm, Cond::True),
                (disarm, stage_at_least(10)),
                (leave, Cond::True),
            ],
        },
    );
    global(&mut m, message.with_sub(2), GlobalPurpose::OnceFlag, 0);
    global(&mut m, SimId::button(), GlobalPurpose::Actor, -1);
    global(&mut m, SimId::button_pending(), GlobalPurpose::Actor, 0);

    // The bomb's script: ShowMessage, then branch on GetButtonPressed.
    for n in 1..=3 {
        global(&mut m, result_global(n), GlobalPurpose::Glob, 0);
    }
    let pressed = || Expr::Call(Box::new(call("GetButtonPressed", None, Vec::new())));
    let is = |v: i32| {
        Expr::Binary(
            transpile::ir::BinOp::Cmp(CmpOp::Eq),
            Box::new(Expr::Var(VarRef::Global(result_global(1)))),
            Box::new(Expr::Int(v)),
        )
    };
    let bomb_script = SimId::of(SimKind::Script, &key(BOMB_SCRIPT));
    m.scripts.insert(
        bomb_script.clone(),
        Script {
            id: bomb_script,
            editor_id: "RDBombScript".into(),
            kind: ScriptKind::Object,
            vars: Vec::new(),
            blocks: vec![Block {
                event: IrEvent::OnActivate,
                body: vec![
                    Stmt::Call(call("ShowMessage", None, vec![Expr::Form(key(MESSAGE))])),
                    Stmt::Set(VarRef::Global(result_global(1)), pressed()),
                    Stmt::If {
                        arms: vec![
                            (
                                is(0),
                                vec![Stmt::Set(VarRef::Global(result_global(2)), Expr::Int(100))],
                            ),
                            (
                                is(1),
                                vec![Stmt::Set(VarRef::Global(result_global(2)), Expr::Int(200))],
                            ),
                            (
                                is(2),
                                vec![Stmt::Set(VarRef::Global(result_global(2)), Expr::Int(300))],
                            ),
                        ],
                        otherwise: vec![Stmt::Set(VarRef::Global(result_global(2)), Expr::Int(-5))],
                    },
                    // Read once: the next read gives -1.
                    Stmt::Set(VarRef::Global(result_global(3)), pressed()),
                ],
            }],
            diagnostics: Vec::new(),
        },
    );
    m
}

fn facts() -> LowerFacts {
    let placed = |reference: u32, base: u32, kind: PlacedKind, id: u32| PlacedObject {
        map: "rdmap".into(),
        map_number: 1,
        hex: 10_000 + id,
        kind,
        object_id: Some(id),
        pid: Some(0x0200_0000 + base),
        reference: Some(key(reference)),
        base: Some(key(base)),
        ..PlacedObject::default()
    };
    let mut facts = LowerFacts {
        placement: Placement::new(vec![
            placed(R_TERM, TERM, PlacedKind::Terminal, 1),
            placed(R_BOMB, BOMB, PlacedKind::Item, 2),
        ]),
        ..LowerFacts::default()
    };
    facts
        .base_scripts
        .insert(key(BOMB), SimId::of(SimKind::Script, &key(BOMB_SCRIPT)));
    facts
}

fn lowered(m: &Module) -> LowerOutput {
    transpile::lower_layer(m, &facts(), &BaseFiles::default(), &SimConfig::default())
        .expect("lowers")
}

fn index(m: &Module, id: &SimId) -> usize {
    m.globals_in_allocation_order()
        .iter()
        .position(|g| &g.id == id)
        .unwrap_or_else(|| panic!("no global {id}"))
}

fn world(m: &Module, locals: usize) -> World {
    let mut world = World::new(m.globals.len(), locals);
    for g in m.globals_in_allocation_order() {
        world.globals[index(m, &g.id)] = g.initial;
    }
    world.objects.insert(101, Obj::default());
    world.objects.insert(102, Obj::default());
    world.source_obj = DUDE;
    world
}

fn program<'a>(out: &'a LowerOutput, kind: &str) -> &'a transpile::lowered::ProgramPlan {
    out.plan
        .programs
        .iter()
        .find(|p| p.kind == kind)
        .unwrap_or_else(|| panic!("no {kind} program"))
}

fn instance(out: &LowerOutput, kind: &str, world: &mut World) -> Instance {
    let plan = program(out, kind);
    let bytes = &out.lowered.files[&format!("scripts/{}.int", plan.stem)];
    Instance::load(&plan.stem, bytes, world)
}

#[test]
fn every_program_is_clean_and_the_readers_are_in_the_plan() {
    let m = module();
    let out = lowered(&m);
    for (path, bytes) in &out.lowered.files {
        if path.ends_with(".int") {
            assert_program_ok(path, bytes);
        }
    }
    let term = program(&out, "terminal");
    let ids: Vec<(&str, ReaderWhat)> = out
        .plan
        .readers
        .iter()
        .map(|r| (r.id.as_str(), r.what))
        .collect();
    let top = format!("r{}-1", term.row);
    let sub = format!("r{}-2", term.row);
    let first = out.plan.programs[0].row;
    let message = format!("m{first}-1");
    for (id, what) in [
        (top.as_str(), ReaderWhat::Terminal),
        (sub.as_str(), ReaderWhat::Terminal),
        (message.as_str(), ReaderWhat::MessageBox),
    ] {
        assert!(ids.contains(&(id, what)), "{id} in {ids:?}");
    }
    // Each reader writes through the engine's own parser.
    for spec in &out.plan.readers {
        let files = emit::reader::reader_files(&spec.id, &spec.reader, "english")
            .unwrap_or_else(|e| panic!("{}: {e}", spec.id));
        vault_formats::reader::ReaderDefinition::parse(&files.definition)
            .unwrap_or_else(|e| panic!("{}: {e}", spec.id));
    }
    // The message box: three result entries, the second conditioned.
    let spec = out.plan.readers.iter().find(|r| r.id == message).unwrap();
    let emit::Reader::Terminal(t) = &spec.reader else {
        panic!()
    };
    let results: Vec<_> = t.menu.iter().map(|e| e.action.clone()).collect();
    assert_eq!(
        results,
        [1, 2, 3].map(emit::ReaderAction::Result).to_vec(),
        "result = button index + 1"
    );
    assert!(t.menu[1].condition.is_some() && t.menu[0].condition.is_none());
    assert_eq!(
        t.header,
        [b"The bomb".to_vec(), b"Wires everywhere.".to_vec()]
    );
    // No ShowMessage or GetButtonPressed fallback.
    let reasons = &out.plan.counts.scripts.reasons;
    assert!(
        !reasons
            .keys()
            .any(|r| r.contains("GetButtonPressed: message boxes")
                || r.contains("buttons not lowered")),
        "{reasons:?}"
    );
}

#[test]
fn the_locked_terminal_runs_its_item_script_and_its_sub_menu() {
    let m = module();
    let out = lowered(&m);
    let term = program(&out, "terminal");
    let top = format!("r{}-1", term.row);
    let sub = format!("r{}-2", term.row);
    let spec = out.plan.readers.iter().find(|r| r.id == top).unwrap();
    let emit::Reader::Terminal(t) = &spec.reader else {
        panic!()
    };
    assert_eq!(
        t.skill_lock,
        Some(emit::SkillLock {
            skill: 12,
            modifier: 50
        })
    );
    let code = |i: usize| match t.menu[i].action {
        emit::ReaderAction::Result(n) => n,
        ref other => panic!("{other:?}"),
    };
    let unlocked = index(&m, &SimId::of(SimKind::Terminal, &key(TERM)).with_sub(2));
    let stage = index(&m, &SimId::quest_state(&key(QUEST), quest_sub::STAGE));
    let secret = t.menu[2].condition.expect("the secret log is conditioned");

    let mut w = world(&m, term.local_vars as usize);
    w.self_obj = 101;
    let mut terminal = instance(&out, "terminal", &mut w);
    // Hacked on the first open; "Open the vault" (stage 10); the terminal
    // again: the sub-menu; Esc back to the top; Esc out.
    w.reader_effects = [vec![(unlocked, 1)]].into();
    w.reader_results = [code(0), code(1), 0, 0].into();
    terminal.call(&mut w, "use_p_proc");
    let opened: Vec<&str> = w.readers_opened.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(
        opened,
        [top.as_str(), top.as_str(), sub.as_str(), top.as_str()]
    );
    assert_eq!(w.globals[stage], 10, "the item's script set the stage");
    assert!(w.transcript.contains(&Event::Xp(25)));
    // The secret log: hidden at the first open, shown once stage 10 is set.
    assert_eq!(w.reader_globals[0][secret.gvar as usize], 0);
    assert_eq!(w.reader_globals[1][secret.gvar as usize], 1);
    // Locked out (-2): out at once.
    w.readers_opened.clear();
    w.reader_results = [-2].into();
    terminal.call(&mut w, "use_p_proc");
    assert_eq!(w.readers_opened.len(), 1);
}

/// Runs the bomb's activation with the reader closing on `result`; the
/// three result globals.
fn press(result: i32, stage: i32) -> (Vec<i32>, Vec<i32>) {
    press_in(module(), result, stage)
}

/// [`press`] over a given module.
fn press_in(m: Module, result: i32, stage: i32) -> (Vec<i32>, Vec<i32>) {
    let out = lowered(&m);
    let plan = program(&out, "object");
    let mut w = world(&m, plan.local_vars as usize);
    w.self_obj = 102;
    w.globals[index(&m, &SimId::quest_state(&key(QUEST), quest_sub::STAGE))] = stage;
    let mut bomb = instance(&out, "object", &mut w);
    w.reader_results = [result].into();
    bomb.call(&mut w, "use_p_proc");
    let results = (1..=3)
        .map(|n| w.globals[index(&m, &result_global(n))])
        .collect();
    let disarm = index(&m, &SimId::of(SimKind::Message, &key(MESSAGE)).with_sub(2));
    let seen = w.reader_globals.iter().map(|g| g[disarm]).collect();
    (results, seen)
}

#[test]
fn get_button_pressed_gives_each_button_once() {
    assert_eq!(press(1, 0).0, [0, 100, -1], "Arm it");
    assert_eq!(press(2, 10).0, [1, 200, -1], "Disarm it");
    assert_eq!(press(3, 0).0, [2, 300, -1], "Leave it");
    assert_eq!(press(0, 0).0, [2, 300, -1], "Esc counts as the last button");
    // The second button shows only from stage 10.
    assert_eq!(press(1, 0).1, [0]);
    assert_eq!(press(1, 10).1, [1]);
}

#[test]
fn esc_counts_as_the_last_button_shown_never_a_hidden_one() {
    // The conditioned button last: Disarm (shown from stage 10) after
    // Leave.
    let reordered = || {
        let mut m = module();
        let message = SimId::of(SimKind::Message, &key(MESSAGE));
        let b = &mut m.messages.get_mut(&message).unwrap().buttons;
        b.swap(1, 2);
        global(&mut m, message.with_sub(3), GlobalPurpose::OnceFlag, 0);
        m
    };
    assert_eq!(
        press_in(reordered(), 0, 0).0[0],
        1,
        "Esc: Leave, Disarm hidden"
    );
    assert_eq!(press_in(reordered(), 0, 10).0[0], 2, "Esc: Disarm, shown");
    assert_eq!(press_in(reordered(), 3, 10).0[0], 2, "Disarm pressed");
}

#[test]
fn a_message_that_cannot_open_waits_for_the_dispatcher() {
    let m = module();
    let out = lowered(&m);
    let plan = program(&out, "object");
    let mut w = world(&m, plan.local_vars as usize);
    w.self_obj = 102;
    let mut bomb = instance(&out, "object", &mut w);
    // A dialogue is open: -1, nothing pressed yet.
    w.reader_results = [-1].into();
    bomb.call(&mut w, "use_p_proc");
    let button = index(&m, &SimId::button());
    let pending = index(&m, &SimId::button_pending());
    assert_eq!(w.globals[index(&m, &result_global(1))], -1);
    assert_eq!(w.globals[pending], 1);
    // The dispatcher's next run opens it; the player leaves it.
    let locals = w.locals.clone();
    w.locals = Vec::new();
    w.self_obj = 0;
    let mut dispatcher = instance(&out, "dispatcher", &mut w);
    w.reader_results = [3].into();
    w.readers_opened.clear();
    dispatcher.call(&mut w, "start");
    assert_eq!(w.readers_opened.len(), 1, "{:?}", w.readers_opened);
    assert_eq!(w.globals[pending], 0);
    assert_eq!(w.globals[button], 2);
    w.locals = locals;
}

/// The terminal's base given a script: `OnActivate` shows the bomb's
/// message box (calling `Activate` when `open` is set), `GameMode` reads
/// the button into result global 2.
fn scripted_terminal(open: bool) -> (Module, LowerOutput) {
    let mut m = module();
    let script = SimId::of(SimKind::Script, &key(0x320));
    let mut on_activate = vec![Stmt::Call(call(
        "ShowMessage",
        None,
        vec![Expr::Form(key(MESSAGE))],
    ))];
    if open {
        on_activate.push(Stmt::Call(call("Activate", None, Vec::new())));
    }
    m.scripts.insert(
        script.clone(),
        Script {
            id: script.clone(),
            editor_id: "RDReactorScript".into(),
            kind: ScriptKind::Object,
            vars: Vec::new(),
            blocks: vec![
                Block {
                    event: IrEvent::OnActivate,
                    body: on_activate,
                },
                Block {
                    event: IrEvent::GameMode,
                    body: vec![Stmt::Set(
                        VarRef::Global(result_global(2)),
                        Expr::Call(Box::new(call("GetButtonPressed", None, Vec::new()))),
                    )],
                },
            ],
            diagnostics: Vec::new(),
        },
    );
    let mut facts = facts();
    facts.base_scripts.insert(key(TERM), script);
    let out = transpile::lower_layer(&m, &facts, &BaseFiles::default(), &SimConfig::default())
        .expect("lowers");
    (m, out)
}

#[test]
fn a_terminal_runs_its_base_script_and_opens_only_when_it_activates() {
    for open in [false, true] {
        let (m, out) = scripted_terminal(open);
        let term = program(&out, "terminal");
        assert_program_ok(
            &term.stem,
            &out.lowered.files[&format!("scripts/{}.int", term.stem)],
        );
        let top = format!("r{}-1", term.row);
        let mut w = world(&m, term.local_vars as usize);
        w.self_obj = 101;
        let mut terminal = instance(&out, "terminal", &mut w);
        // The message box: "Disarm it" (button 1); then the terminal, left
        // with Esc, when the script activates it.
        w.reader_results = [2, 0].into();
        terminal.call(&mut w, "use_p_proc");
        let opened: Vec<&str> = w.readers_opened.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(opened.len(), 1 + usize::from(open), "{opened:?}");
        assert_ne!(opened[0], top, "the script's message box opens first");
        assert_eq!(opened.get(1).copied() == Some(top.as_str()), open);
        // The script's game mode reads the button once.
        w.fixed = 1;
        terminal.call(&mut w, "timed_event_p_proc");
        assert_eq!(w.globals[index(&m, &result_global(2))], 1);
        terminal.call(&mut w, "timed_event_p_proc");
        assert_eq!(w.globals[index(&m, &result_global(2))], -1, "read once");
    }
}

/// A terminal with a `GameMode` block keeps one tick asked for: the engine
/// drops a tick that falls due while the program waits in the reader, so
/// every screen is followed by a new request, and an older one that is
/// still queued does nothing.
#[test]
fn a_tick_is_asked_for_again_after_a_screen_and_only_the_newest_counts() {
    let mut m = module();
    let watch = SimId::of(SimKind::Script, &key(0x320));
    m.scripts.insert(
        watch.clone(),
        Script {
            id: watch.clone(),
            editor_id: "Watch".into(),
            kind: ScriptKind::Object,
            vars: Vec::new(),
            blocks: vec![Block {
                event: IrEvent::GameMode,
                body: vec![Stmt::Call(call(
                    "SetStage",
                    None,
                    vec![Expr::Form(key(QUEST)), Expr::Int(10)],
                ))],
            }],
            diagnostics: Vec::new(),
        },
    );
    let mut facts = facts();
    facts.base_scripts.insert(key(TERM), watch);
    let out = transpile::lower_layer(&m, &facts, &BaseFiles::default(), &SimConfig::default())
        .expect("lowers");
    let term = program(&out, "terminal");
    let stage = index(&m, &SimId::quest_state(&key(QUEST), quest_sub::STAGE));
    // A done stage is not set again: the block is to run anew.
    let done = index(&m, &SimId::quest_state(&key(QUEST), quest_sub::DONE));
    let mut w = world(&m, term.local_vars as usize);
    w.self_obj = 101;
    let mut terminal = instance(&out, "terminal", &mut w);
    // The parameter of the newest tick asked for.
    let newest = |w: &World| w.timers.last().expect("a tick").2;

    terminal.call(&mut w, "map_enter_p_proc");
    assert_eq!(w.timers.len(), 1);
    let first = newest(&w);
    // In its turn the tick runs the block and asks for the next one.
    w.fixed = first;
    terminal.call(&mut w, "timed_event_p_proc");
    assert_eq!((w.timers.len(), w.globals[stage]), (2, 10));
    let second = newest(&w);
    assert_ne!(second, first);

    // The player opens the terminal and closes it again: a new request
    // follows the screen, so a tick lost meanwhile is made good.
    w.reader_results = [0].into();
    terminal.call(&mut w, "use_p_proc");
    assert_eq!(w.readers_opened.len(), 1);
    let third = newest(&w);
    assert_ne!(third, second);
    // The older one, had it stayed queued, neither runs nor asks again.
    let asked = w.timers.len();
    w.globals[stage] = 0;
    w.globals[done] = 0;
    w.fixed = second;
    terminal.call(&mut w, "timed_event_p_proc");
    assert_eq!((w.timers.len(), w.globals[stage]), (asked, 0));
    w.fixed = third;
    terminal.call(&mut w, "timed_event_p_proc");
    assert_eq!((w.timers.len(), w.globals[stage]), (asked + 1, 10));

    // A map update asks too: what was lost otherwise, or by an older save.
    let fourth = newest(&w);
    terminal.call(&mut w, "map_update_p_proc");
    assert_ne!(newest(&w), fourth);
}
