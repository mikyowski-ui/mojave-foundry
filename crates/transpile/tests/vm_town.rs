//! Behaviour (spec 12.1): the testkit town's programs, lowered and run in
//! the engine's VM with the test host: dialogue picks, say-once, the
//! random group, a Fallout 3 challenge passing and failing with the outcome
//! remembered, the New Vegas "25/50" pair, quest stages and objectives,
//! enable groups with an opposite child, a lock with the key and with the
//! skill, a locked terminal with a sub-menu and Back, and a note.

mod support;

use std::sync::OnceLock;

use support::{DUDE, Event, Instance, World, load_messages, town_facts, town_objects, town_pid};
use transpile::ir::{BaseFiles, Module, SimConfig, SimId, SimKind, quest_sub};
use transpile::lower_layer;
use transpile::lowered::{LowerOutput, ProgramPlan};
use transpile::testkit::{self, forms};

struct Town {
    module: Module,
    out: LowerOutput,
}

fn town() -> &'static Town {
    static TOWN: OnceLock<Town> = OnceLock::new();
    TOWN.get_or_init(|| {
        let module = testkit::town();
        let out = lower_layer(
            &module,
            &town_facts(false),
            &BaseFiles::default(),
            &SimConfig::default(),
        )
        .expect("the town lowers");
        Town { module, out }
    })
}

fn program(kind: &str, owner: Option<u32>) -> &'static ProgramPlan {
    town()
        .out
        .plan
        .programs
        .iter()
        .find(|p| p.kind == kind && owner.is_none_or(|o| p.owner == testkit::key(o).to_string()))
        .unwrap_or_else(|| panic!("no {kind} program for {owner:?}"))
}

fn global(id: &SimId) -> usize {
    let module = &town().module;
    module
        .globals_in_allocation_order()
        .iter()
        .position(|g| &g.id == id)
        .unwrap_or_else(|| panic!("no global {id}"))
}

fn quest() -> transpile::ir::FormKey {
    testkit::key(forms::QUEST)
}

/// A world for one program, with every global at its initial value, the
/// town's objects and the program's messages.
fn world_for(plan: &ProgramPlan) -> World {
    let module = &town().module;
    let mut world = World::new(module.globals.len(), plan.local_vars as usize);
    for (i, g) in module.globals_in_allocation_order().iter().enumerate() {
        world.globals[i] = g.initial;
    }
    town_objects(&mut world, &town_facts(false));
    let path = format!("text/english/dialog/{}.msg", plan.stem);
    if let Some(bytes) = town().out.lowered.files.get(&path) {
        load_messages(&mut world, plan.row as i32 + 1, bytes);
    }
    world
}

fn load(plan: &ProgramPlan, world: &mut World) -> Instance {
    if plan.kind == "critter" {
        // E4: the map script runs first and exports the slots.
        let map = program("map", None);
        let bytes = &town().out.lowered.files[&format!("scripts/{}.int", map.stem)];
        let saved = world.self_obj;
        world.self_obj = 0;
        let mut map_script = Instance::load(&map.stem, bytes, world);
        map_script.call(world, "map_enter_p_proc");
        world.self_obj = saved;
    }
    let bytes = &town().out.lowered.files[&format!("scripts/{}.int", plan.stem)];
    Instance::load(&plan.stem, bytes, world)
}

/// The world object of a placed reference.
fn object_of(reference: u32) -> u32 {
    town_facts(false)
        .placement
        .objects
        .iter()
        .find(|o| o.reference == Some(testkit::key(reference)))
        .and_then(|o| o.object_id)
        .expect("placed")
        + 100
}

fn talk(world: &mut World, mayor: &mut Instance) {
    world.source_obj = DUDE;
    let outcome = mayor.call(world, "talk_p_proc");
    assert_eq!(
        outcome,
        vault_vm::RunOutcome::Blocked,
        "talk waits in the dialogue"
    );
}

#[test]
fn the_mayor_greets_once_then_says_the_random_greeting_and_gives_a_topic() {
    let plan = program("critter", Some(forms::MAYOR));
    let mut world = world_for(plan);
    world.self_obj = object_of(forms::R_MAYOR);
    let mut mayor = load(plan, &mut world);

    talk(&mut world, &mut mayor);
    assert_eq!(world.replies(), ["Welcome to town. Mind the door."]);
    assert!(
        world.option_texts().contains(&"Got any work?".to_owned()),
        "{:?}",
        world.option_texts()
    );
    assert!(mayor.choose_text(&mut world, "Got any work?"));
    // The greeting's end block ran when its reply was left: stage 10.
    let stage = global(&SimId::quest_state(&quest(), quest_sub::STAGE));
    assert_eq!(world.globals[stage], 10);
    assert_eq!(world.replies().last().unwrap(), "Find my key.");
    assert!(mayor.choose_text(&mut world, "Where is it?"));
    assert_eq!(world.replies().last().unwrap(), "The guard has a spare.");
    // Goodbye: one Done option; choosing it ends the dialogue.
    assert_eq!(world.option_texts(), ["Done"]);
    assert!(!mayor.choose(&mut world, 0));
    assert_eq!(world.transcript.last(), Some(&Event::EndDialogue));
    let given = global(&SimId::new(SimKind::Topic, testkit::key(forms::RUMOR), 1));
    assert_eq!(world.globals[given], 1, "AddTopic ran in the end block");

    // Say once: the greeting is not said again; the random pair is.
    world.transcript.clear();
    world.randoms.push_back(1);
    talk(&mut world, &mut mayor);
    assert_eq!(world.replies(), ["Nice day."]);
    let options = world.option_texts();
    assert!(
        options.iter().any(|o| o == "Heard anything?"),
        "{options:?}"
    );
    assert!(options.iter().any(|o| o == "Goodbye."), "{options:?}");
    assert!(!mayor.choose_text(&mut world, "Goodbye."));
}

/// Talks until the hub is on offer: the first talk says the say-once
/// greeting, whose tree ends in a goodbye; later talks say the random
/// greeting, which returns to the hub.
fn to_hub(world: &mut World, mayor: &mut Instance) {
    talk(world, mayor);
    if world.option_texts().iter().any(|o| o == "Got any work?") {
        mayor.choose_text(world, "Got any work?");
        mayor.choose_text(world, "Where is it?");
        mayor.choose_text(world, "Done");
        talk(world, mayor);
    }
}

fn bribe(world: &mut World, mayor: &mut Instance) -> String {
    to_hub(world, mayor);
    let text = world
        .option_texts()
        .into_iter()
        .find(|t| t.contains("Give me the key."))
        .unwrap_or_else(|| panic!("no challenge option in {:?}", world.option_texts()));
    mayor.choose_text(world, "Give me the key.");
    text
}

#[test]
fn the_speech_challenge_passes_and_the_outcome_is_kept() {
    let plan = program("critter", Some(forms::MAYOR));
    let mut world = world_for(plan);
    world.self_obj = object_of(forms::R_MAYOR);
    world.skills[14] = 50;
    let mut mayor = load(plan, &mut world);
    world.randoms.extend([30]);
    let label = bribe(&mut world, &mut mayor);
    // round(50 * 2) - 40 (Easy) = 60.
    assert_eq!(label, "[Speech 60%] Give me the key.");
    assert_eq!(world.replies().last().unwrap(), "Fine, take the key.");
    assert!(world.transcript.contains(&Event::Xp(5)));
    // Asked again: no roll, the same branch.
    mayor.choose_text(&mut world, "Goodbye.");
    world.transcript.clear();
    world.randoms.clear();
    world.randoms.extend([1, 100]);
    bribe(&mut world, &mut mayor);
    assert_eq!(world.replies().last().unwrap(), "Fine, take the key.");
}

#[test]
fn the_speech_challenge_fails_to_the_shared_topic_and_stays_failed() {
    let plan = program("critter", Some(forms::MAYOR));
    let mut world = world_for(plan);
    world.self_obj = object_of(forms::R_MAYOR);
    world.skills[14] = 50;
    let mut mayor = load(plan, &mut world);
    world.randoms.extend([90]);
    let _ = bribe(&mut world, &mut mayor);
    assert_eq!(world.replies().last().unwrap(), "Nice try.");
    mayor.choose_text(&mut world, "Goodbye.");
    world.randoms.clear();
    world.randoms.extend([1, 1]);
    let _ = bribe(&mut world, &mut mayor);
    assert_eq!(
        world.replies().last().unwrap(),
        "Nice try.",
        "remembered forever"
    );
}

#[test]
fn the_new_vegas_pair_shows_25_of_50_and_says_the_failure_line() {
    let plan = program("critter", Some(forms::GUARD));
    for (repair, label, line) in [
        (
            25,
            "[Repair 25/50] Let me fix the gate.",
            "You made it worse.",
        ),
        (60, "[Repair 50] Let me fix the gate.", "You fixed it."),
    ] {
        let mut world = world_for(plan);
        world.self_obj = object_of(forms::R_GUARD);
        world.skills[13] = repair;
        let mut guard = load(plan, &mut world);
        talk(&mut world, &mut guard);
        assert!(
            world.option_texts().contains(&label.to_owned()),
            "{:?}",
            world.option_texts()
        );
        guard.choose_text(&mut world, label);
        assert_eq!(world.replies().last().unwrap(), line);
    }
}

#[test]
fn quest_stages_run_in_the_dispatcher_and_objectives_complete() {
    let plan = program("dispatcher", None);
    let mut world = world_for(plan);
    let mut dispatcher = load(plan, &mut world);
    let q = quest();
    let stage = global(&SimId::quest_state(&q, quest_sub::STAGE));
    let pend = global(&SimId::quest_state(&q, quest_sub::PEND));
    let done = global(&SimId::quest_state(&q, quest_sub::DONE));
    let flags = global(&SimId::quest_state(&q, quest_sub::FLAGS));
    let objective = global(&SimId::objective(&q, 10));
    let count = global(&SimId::new(SimKind::QuestVar, q.clone(), 1));
    assert_eq!(world.globals[flags] & 1, 1, "start enabled");
    // Stage 10 was set elsewhere: stage global, done and pending bits
    // (stage 10 is the second stage by index).
    let (word, bit) =
        transpile::quest::stage_bit(&town().module.quests[&SimId::of(SimKind::Quest, &q)], 10)
            .unwrap();
    assert_eq!(word, 0);
    world.globals[stage] = 10;
    world.globals[done] |= 1 << bit;
    world.globals[pend] |= 1 << bit;
    dispatcher.call(&mut world, "start");
    assert_eq!(world.globals[pend], 0, "the pending bit is cleared");
    assert_eq!(
        world.globals[objective], 1,
        "the stage script displays objective 10"
    );
    assert_eq!(world.globals[count], 1);
    // The quest script completes it once qCount > 3, by game time.
    world.globals[count] = 5;
    world.game_time += 100;
    dispatcher.call(&mut world, "start");
    assert_eq!(world.globals[objective], 2, "completed");
}

#[test]
fn the_door_switches_the_group_and_the_map_script_applies_it() {
    let map = program("map", None);
    let door = program("object", Some(forms::DOOR));
    let mut world = world_for(door);
    let mut map_script = load(map, &mut world);
    map_script.call(&mut world, "map_enter_p_proc");
    let child = object_of(forms::R_CHILD);
    let opposite = object_of(forms::R_OPPOSITE);
    assert!(world.objects[&child].hidden, "the parent starts disabled");
    assert!(!world.objects[&opposite].hidden);
    world.self_obj = object_of(forms::R_DOOR);
    world.source_obj = DUDE;
    let mut door_program = load(door, &mut world);
    door_program.call(&mut world, "use_p_proc");
    assert!(!world.objects[&child].hidden, "enabled at once");
    assert!(
        world.objects[&opposite].hidden,
        "the opposite child is hidden"
    );
    assert!(
        !world.transcript.contains(&Event::Overrides),
        "Activate ran"
    );
    let group = global(&SimId::of(SimKind::Group, &testkit::key(forms::R_PARENT)));
    assert_eq!(world.globals[group], 1);
}

#[test]
fn the_lock_opens_with_the_key_or_the_skill() {
    let door = program("object", Some(forms::DOOR));
    // With the key.
    let mut world = world_for(door);
    world.self_obj = object_of(forms::R_DOOR);
    world.source_obj = 0;
    world
        .objects
        .get_mut(&DUDE)
        .unwrap()
        .inventory
        .push(town_pid(forms::KEY) as i32);
    let mut program = load(door, &mut world);
    program.call(&mut world, "use_p_proc");
    assert!(!world.objects[&world.self_obj].locked);
    assert!(
        world
            .transcript
            .contains(&Event::Display("Unlocked with the key.".into()))
    );
    // With Lockpick 50 (level 50), and without.
    for (skill, opens) in [(50, true), (40, false)] {
        let mut world = world_for(door);
        world.self_obj = object_of(forms::R_DOOR);
        world.action = 9;
        world.skills[9] = skill;
        let mut program = load(door, &mut world);
        program.call(&mut world, "use_skill_on_p_proc");
        assert_eq!(
            !world.objects[&world.self_obj].locked, opens,
            "skill {skill}"
        );
        assert!(world.transcript.contains(&Event::Overrides));
        if opens {
            assert!(world.transcript.contains(&Event::Xp(40)));
        } else {
            assert!(
                world
                    .transcript
                    .contains(&Event::Display("The lock is too hard.".into()))
            );
        }
    }
}

/// The terminal's readers in the plan, by id.
fn reader(id: &str) -> &'static transpile::lowered::ReaderSpec {
    town()
        .out
        .plan
        .readers
        .iter()
        .find(|r| r.id == id)
        .unwrap_or_else(|| panic!("no reader {id}"))
}

fn lines(menu: &[emit::ReaderEntry]) -> Vec<String> {
    menu.iter()
        .map(|e| String::from_utf8_lossy(&e.text).into_owned())
        .collect()
}

#[test]
fn the_terminal_is_a_locked_reader_whose_sub_menu_goes_back() {
    let plan = program("terminal", Some(forms::TERMINAL));
    let top = format!("r{}-1", plan.row);
    let sub = format!("r{}-2", plan.row);
    let terminal_id = SimId::of(SimKind::Terminal, &testkit::key(forms::TERMINAL));
    let unlocked = global(&terminal_id.with_sub(transpile::terminals::TERMINAL_UNLOCKED));
    let attempts = global(&terminal_id.with_sub(transpile::terminals::TERMINAL_ATTEMPTS));
    let emit::Reader::Terminal(t) = &reader(&top).reader else {
        panic!("a terminal")
    };
    assert_eq!(t.header, [b"WELCOME, CITIZEN".to_vec()]);
    assert_eq!(
        t.skill_lock,
        Some(emit::SkillLock {
            skill: 12,
            modifier: 75
        }),
        "Science, at 25 the check passes"
    );
    assert_eq!(t.attempts, 4);
    assert_eq!(t.attempts_gvar, Some(attempts as u32));
    assert_eq!(t.unlocked_gvar, Some(unlocked as u32));
    assert_eq!(
        lines(&t.menu),
        ["Read the log", "Unlock the door", "Maintenance"]
    );
    // The door item shows from stage 10 on: its visibility global.
    let door = t.menu[1].condition.expect("a conditioned entry");
    assert_eq!(door.min, 1);
    let emit::Reader::Terminal(m) = &reader(&sub).reader else {
        panic!("a terminal")
    };
    assert_eq!(m.header, [b"MAINTENANCE".to_vec()]);
    assert_eq!(lines(&m.menu), ["Run diagnostics"]);
    assert!(matches!(&m.menu[0].action, emit::ReaderAction::Page(_)));
    assert!(m.skill_lock.is_none());

    // Hacked open on the first open (the engine's skill check), then the
    // sub-terminal, Esc back to the top, Esc out.
    let maintenance = match t.menu[2].action {
        emit::ReaderAction::Result(n) => n,
        ref other => panic!("{other:?}"),
    };
    let mut world = world_for(plan);
    world.self_obj = object_of(forms::R_TERMINAL);
    let mut terminal = load(plan, &mut world);
    world.reader_effects = [vec![(unlocked, 1)]].into();
    world.reader_results = [maintenance, 0, 0].into();
    terminal.call(&mut world, "use_p_proc");
    let opened: Vec<(&str, u32)> = world
        .readers_opened
        .iter()
        .map(|(id, o)| (id.as_str(), *o))
        .collect();
    let me = world.self_obj;
    assert_eq!(
        opened,
        [(top.as_str(), me), (sub.as_str(), me), (top.as_str(), me)]
    );
    assert!(world.transcript.contains(&Event::Xp(30)), "the hack's XP");
    assert!(world.transcript.contains(&Event::Overrides));
    // The door entry is hidden before stage 10, shown from it.
    assert_eq!(world.reader_globals[0][door.gvar as usize], 0);
    let stage = global(&SimId::quest_state(&quest(), quest_sub::STAGE));
    world.globals[stage] = 10;
    world.readers_opened.clear();
    world.reader_globals.clear();
    world.reader_results = [0].into();
    world.transcript.clear();
    terminal.call(&mut world, "use_p_proc");
    assert_eq!(world.reader_globals[0][door.gvar as usize], 1);
    assert!(!world.transcript.contains(&Event::Xp(30)), "no XP twice");
}

#[test]
fn the_password_note_unlocks_the_terminal_before_it_opens() {
    let plan = program("terminal", Some(forms::TERMINAL));
    let mut world = world_for(plan);
    world.self_obj = object_of(forms::R_TERMINAL);
    let note = global(&SimId::of(SimKind::Note, &testkit::key(forms::NOTE)));
    let terminal_id = SimId::of(SimKind::Terminal, &testkit::key(forms::TERMINAL));
    let unlocked = global(&terminal_id.with_sub(transpile::terminals::TERMINAL_UNLOCKED));
    world.globals[note] = 1;
    let mut terminal = load(plan, &mut world);
    world.reader_results = [0].into();
    terminal.call(&mut world, "use_p_proc");
    assert_eq!(world.reader_globals[0][unlocked], 1, "unlocked as it opens");
    assert!(!world.transcript.contains(&Event::Xp(30)), "no hack, no XP");
}

#[test]
fn picking_up_the_note_adds_it() {
    let plan = program("note", Some(forms::NOTE));
    let mut world = world_for(plan);
    world.self_obj = object_of(forms::R_NOTE);
    let mut note = load(plan, &mut world);
    note.call(&mut world, "pickup_p_proc");
    let g = global(&SimId::of(SimKind::Note, &testkit::key(forms::NOTE)));
    assert_eq!(world.globals[g], 1);
    assert!(
        world
            .transcript
            .contains(&Event::Display("Note added: Mayor's Log".into()))
    );
}

#[test]
fn a_voice_note_runs_its_info_s_result_script_when_it_has_played() {
    use transpile::ir::{
        Block, Call, CmpOp, Cond, Event as IrEvent, Expr, Func, FuncId, Info, InfoFlags, NoteBody,
        SpeakerSet, Stmt, Topic, TopicKind, VarRef,
    };
    // The town's note becomes a holotape: its topic's one INFO, said by
    // the mayor's voice (`GetIsID` on the subject), sets the quest's stage
    // global to 20 in its end result script.
    let mut module = testkit::town();
    let note = SimId::of(SimKind::Note, &testkit::key(forms::NOTE));
    let topic = SimId::of(SimKind::Topic, &testkit::key(0x8F0));
    let info = SimId::of(SimKind::Info, &testkit::key(0x8F1));
    let stage = SimId::quest_state(&quest(), quest_sub::STAGE);
    module.notes.get_mut(&note).unwrap().body = NoteBody::Voice {
        topic: Some(topic.clone()),
    };
    module.topics.insert(
        topic.clone(),
        Topic {
            id: topic.clone(),
            editor_id: "TownHolotape".into(),
            kind: TopicKind::Topic,
            name: None,
            priority: 0.0,
            top_level: false,
            infos: vec![info.clone()],
        },
    );
    module.infos.insert(
        info.clone(),
        Info {
            id: info.clone(),
            topic: topic.clone(),
            quest: SimId::of(SimKind::Quest, &quest()),
            speakers: SpeakerSet::Bases(vec![testkit::key(forms::MAYOR)]),
            condition: Cond::Cmp {
                lhs: Expr::Call(Box::new(Call {
                    func: Func::Known(FuncId::named("GetIsID").unwrap()),
                    on: None,
                    args: vec![Expr::Form(testkit::key(forms::MAYOR))],
                })),
                op: CmpOp::Eq,
                rhs: Expr::Int(1),
            },
            flags: InfoFlags::default(),
            responses: Vec::new(),
            prompt: None,
            choices: Vec::new(),
            link_from: Vec::new(),
            add_topics: Vec::new(),
            follow_ups: Vec::new(),
            begin: None,
            end: Some(Block {
                event: IrEvent::Result,
                body: vec![Stmt::Set(VarRef::Global(stage.clone()), Expr::Int(20))],
            }),
            check: None,
        },
    );
    let out = lower_layer(
        &module,
        &town_facts(false),
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .expect("the town lowers");
    let plan = out
        .plan
        .programs
        .iter()
        .find(|p| p.kind == "note" && p.owner == testkit::key(forms::NOTE).to_string())
        .expect("the note's program");
    let bytes = &out.lowered.files[&format!("scripts/{}.int", plan.stem)];
    support::assert_program_ok(&plan.stem, bytes);
    let index = module
        .globals_in_allocation_order()
        .iter()
        .position(|g| g.id == stage)
        .unwrap();
    let play = |result: i32| -> i32 {
        let mut world = World::new(module.globals.len(), plan.local_vars as usize);
        for (i, g) in module.globals_in_allocation_order().iter().enumerate() {
            world.globals[i] = g.initial;
        }
        town_objects(&mut world, &town_facts(false));
        world.self_obj = object_of(forms::R_NOTE);
        world.reader_results = [result].into();
        let mut program = Instance::load(&plan.stem, bytes, &mut world);
        program.call(&mut world, "use_p_proc");
        assert_eq!(world.readers_opened.len(), 1, "the note opens as a reader");
        world.globals[index]
    };
    // Played to its last page: the result script runs; stopped early or
    // not opened: it does not.
    assert_eq!(play(1), 20);
    assert_eq!(play(2), 20);
    assert_ne!(play(0), 20);
    assert_ne!(play(-1), 20);
}

#[test]
fn the_raider_attacks_on_sight_and_the_mayor_walks_her_package() {
    let plan = program("critter", Some(forms::RAIDER));
    let mut world = world_for(plan);
    world.self_obj = object_of(forms::R_RAIDER);
    let mut raider = load(plan, &mut world);
    world.can_see = true;
    raider.call(&mut world, "critter_p_proc");
    assert!(world.transcript.contains(&Event::Attack));

    let plan = program("critter", Some(forms::MAYOR));
    let mut world = world_for(plan);
    world.self_obj = object_of(forms::R_MAYOR);
    world.game_time = 9 * 36_000;
    let mut mayor = load(plan, &mut world);
    // Her sandbox starts: she stands first.
    world.randoms.extend([200, 1]);
    mayor.call(&mut world, "critter_p_proc");
    assert!(
        !world.transcript.iter().any(|e| matches!(e, Event::Move(_))),
        "{:?}",
        world.transcript
    );
    // Then, the player near her (the test host's 5 hexes): she holds
    // still for a talk.
    world.game_time += 300;
    world.randoms.extend([200, 1]);
    mayor.call(&mut world, "critter_p_proc");
    assert!(!world.transcript.iter().any(|e| matches!(e, Event::Move(_))));
    // Taken far from her place, by a fight say: she goes back, however near
    // the player waits.
    let at = world.objects[&world.self_obj].hex;
    world.objects.get_mut(&world.self_obj).unwrap().hex = 2_000;
    world.game_time += 300;
    world.randoms.extend([200, 1]);
    mayor.call(&mut world, "critter_p_proc");
    assert!(world.transcript.iter().any(|e| matches!(e, Event::Move(_))));
    world.objects.get_mut(&world.self_obj).unwrap().hex = at;
    world.transcript.clear();
    // The player away: she walks to one of her candidates.
    world.objs_distance = Some(20);
    world.game_time += 300;
    world.randoms.extend([200, 1]);
    mayor.call(&mut world, "critter_p_proc");
    assert!(
        world.transcript.iter().any(|e| matches!(e, Event::Move(_))),
        "{:?}",
        world.transcript
    );
}

#[test]
fn a_travel_to_another_elevation_moves_the_actor_and_one_on_its_own_walks() {
    use transpile::ir::{Anchor, Cond, HexAt};
    const UPSTAIRS: u32 = 10_210;
    const DOWNSTAIRS: u32 = 10_230;
    let slot_map = |module: &transpile::ir::Module| {
        module.runs[&testkit::key(forms::GUARD)].slots[0].places[0]
            .map
            .clone()
    };
    // The guard, placed on elevation 0 and standing on `from`, with a
    // travel, always selected, to a hex on elevation `to`; with `second`,
    // its run also anchors a place on elevation 0 of the map; with `moved`,
    // a script moves it to elevation 1; with `linked`, the place is the
    // linked reference's, and a second guard has a link of its own.
    let guard_ticks = |from: i32, to: u8, second: bool, moved: bool| -> (World, (i32, i32)) {
        let mut module = testkit::town();
        let run = module
            .runs
            .get_mut(&testkit::key(forms::GUARD))
            .expect("the guard's run");
        let slot = &mut run.slots[0];
        slot.condition = Cond::True;
        slot.places.truncate(1);
        slot.places[0].anchor = Anchor::Hex(HexAt {
            elevation: to,
            hex: UPSTAIRS,
        });
        if second {
            let mut other = run.slots[0].clone();
            other.places[0].anchor = Anchor::Hex(HexAt {
                elevation: 0,
                hex: DOWNSTAIRS,
            });
            run.slots.push(other);
        }
        if moved {
            let map = slot_map(&module);
            module
                .moved
                .insert(testkit::key(forms::R_GUARD), [(map, 1)].into());
        }
        let facts = town_facts(false);
        let out = lower_layer(
            &module,
            &facts,
            &BaseFiles::default(),
            &SimConfig::default(),
        )
        .expect("the town lowers");
        let find = |kind: &str, owner: Option<u32>| {
            out.plan
                .programs
                .iter()
                .find(|p| {
                    p.kind == kind && owner.is_none_or(|o| p.owner == testkit::key(o).to_string())
                })
                .unwrap_or_else(|| panic!("no {kind} program"))
                .clone()
        };
        let plan = find("critter", Some(forms::GUARD));
        let map = find("map", None);
        let mut world = World::new(module.globals.len(), plan.local_vars as usize);
        for (i, g) in module.globals_in_allocation_order().iter().enumerate() {
            world.globals[i] = g.initial;
        }
        town_objects(&mut world, &town_facts(false));
        world.self_obj = 0;
        let bytes = &out.lowered.files[&format!("scripts/{}.int", map.stem)];
        Instance::load(&map.stem, bytes, &mut world).call(&mut world, "map_enter_p_proc");
        let guard = object_of(forms::R_GUARD);
        world.self_obj = guard;
        world.objects.get_mut(&guard).expect("the guard").elevation = from;
        let bytes = &out.lowered.files[&format!("scripts/{}.int", plan.stem)];
        let mut program = Instance::load(&plan.stem, bytes, &mut world);
        program.call(&mut world, "critter_p_proc");
        let o = &world.objects[&guard];
        let at = (o.elevation, o.hex);
        (world, at)
    };
    // On another elevation than its place, the guard is moved there,
    // whether its places lie on two or its own spot is on the other one.
    for second in [true, false] {
        let (world, at) = guard_ticks(0, 1, second, false);
        assert_eq!(at, (1, UPSTAIRS as i32), "{:?}", world.transcript);
        assert!(
            !world.transcript.iter().any(|e| matches!(e, Event::Move(_))),
            "{:?}",
            world.transcript
        );
    }
    // Its place on its own elevation: the plain walk.
    let (world, at) = guard_ticks(0, 0, false, false);
    assert_eq!(at.0, 0);
    assert!(
        world.transcript.contains(&Event::Move(UPSTAIRS as i32)),
        "{:?}",
        world.transcript
    );
    // Moved upstairs by a script, it goes back down to its place.
    let (world, at) = guard_ticks(1, 0, false, true);
    assert_eq!(at, (0, UPSTAIRS as i32), "{:?}", world.transcript);
}

#[test]
fn cached_cross_elevation_slot_re_evaluates_instead_of_undoing_moveto() {
    use transpile::ir::{Anchor, CmpOp, Cond, Expr, HexAt, SimId, SimKind, VarRef};
    const UPSTAIRS: u32 = 10_210;
    const DOWNSTAIRS: u32 = 10_230;
    const MOVED_TO: i32 = 10_215;

    let mut module = testkit::town();
    let quest = testkit::key(forms::QUEST);
    let stage_id = SimId::new(SimKind::Quest, quest, transpile::ir::quest_sub::STAGE);
    let run = module
        .runs
        .get_mut(&testkit::key(forms::GUARD))
        .expect("the guard's run");
    // Slot 0 (higher priority): travel to UPSTAIRS on elevation 1 when quest stage >= 42.
    let mut upper = run.slots[0].clone();
    upper.condition = Cond::Cmp {
        lhs: Expr::Var(VarRef::Global(stage_id.clone())),
        op: CmpOp::Ge,
        rhs: Expr::Int(42),
    };
    upper.places.truncate(1);
    upper.places[0].anchor = Anchor::Hex(HexAt {
        elevation: 1,
        hex: UPSTAIRS,
    });
    // Slot 1 (fallback): travel to DOWNSTAIRS on elevation 0.
    let mut lower = run.slots[0].clone();
    lower.condition = Cond::True;
    lower.places.truncate(1);
    lower.places[0].anchor = Anchor::Hex(HexAt {
        elevation: 0,
        hex: DOWNSTAIRS,
    });
    run.slots = vec![upper, lower];

    let out = lower_layer(
        &module,
        &town_facts(false),
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .expect("the town lowers");
    let find = |kind: &str, owner: Option<u32>| {
        out.plan
            .programs
            .iter()
            .find(|p| {
                p.kind == kind && owner.is_none_or(|o| p.owner == testkit::key(o).to_string())
            })
            .unwrap_or_else(|| panic!("no {kind} program"))
            .clone()
    };
    let plan = find("critter", Some(forms::GUARD));
    let map = find("map", None);
    let globals = module.globals_in_allocation_order();
    let stage_global = globals
        .iter()
        .position(|g| g.id == stage_id)
        .expect("quest stage global");
    let mut world = World::new(globals.len(), plan.local_vars as usize);
    for (i, g) in globals.iter().enumerate() {
        world.globals[i] = g.initial;
    }
    town_objects(&mut world, &town_facts(false));
    world.self_obj = 0;
    let bytes = &out.lowered.files[&format!("scripts/{}.int", map.stem)];
    Instance::load(&map.stem, bytes, &mut world).call(&mut world, "map_enter_p_proc");
    let guard = object_of(forms::R_GUARD);
    world.self_obj = guard;
    world.objects.get_mut(&guard).expect("the guard").elevation = 0;
    world.objects.get_mut(&guard).expect("the guard").hex = DOWNSTAIRS as i32;
    let bytes = &out.lowered.files[&format!("scripts/{}.int", plan.stem)];
    let mut program = Instance::load(&plan.stem, bytes, &mut world);

    // Tick 1 (stage 0): selects lower slot on elevation 0.
    program.call(&mut world, "critter_p_proc");
    assert_eq!(world.objects[&guard].elevation, 0);

    // Stage advances to 42 and a script MoveTos the guard to elevation 1 WITHOUT evp.
    world.globals[stage_global] = 42;
    world.objects.get_mut(&guard).expect("the guard").elevation = 1;
    world.objects.get_mut(&guard).expect("the guard").hex = MOVED_TO;
    world.game_time += 10; // well before the 300-tick periodic re-eval

    // Tick 2 (cached lower slot): must NOT yank the guard back to elevation 0;
    // instead it requests re-evaluation (L_EVP = 1).
    program.call(&mut world, "critter_p_proc");
    assert_eq!(
        world.objects[&guard].elevation, 1,
        "cached slot must not undo script MoveTo onto elevation 1"
    );
    assert_eq!(world.objects[&guard].hex, MOVED_TO);

    // Tick 3: re-evaluates, selects upper slot, and walks on elevation 1.
    world.game_time += 10;
    program.call(&mut world, "critter_p_proc");
    assert_eq!(world.objects[&guard].elevation, 1);
    assert!(
        world.transcript.contains(&Event::Move(UPSTAIRS as i32)),
        "expected walk on elevation 1 to UPSTAIRS: {:?}",
        world.transcript
    );
}
