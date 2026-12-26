//! Spawns, non-HP actor values, map markers, barter and object state
//! (contracts 11.11): `PlaceAtMe` and `PlaceLeveledActorAtMe` through
//! `create_object_sid`; `SetActorValue`, `ModActorValue` of SPECIAL stats,
//! skills, Health and the script variables, read back by `GetActorValue`;
//! `ShowMap` and `GetMapMarkerVisible`; `ShowBarterMenu` in and out of
//! dialogue; `GetOpenState` and `GetLevel`. Synthetic data, run in the VM.

mod rt_support;

use rt_support::{DUDE, build, build_with, f, key, object, pid};
use transpile::ir::{SimId, SimKind};
use transpile::runtime_state as rt;
use transpile::source::{SourceInfo, SourceResponse, SourceTopic};

#[test]
fn place_at_me_spawns_items_actors_and_leveled_lists() {
    let built = build(
        "if RtResult == 0\n\
         set RtResult to 1\n\
         PlaceAtMe RtMisc 2\n\
         PlaceLeveledActorAtMe RtLeveledGuard\n\
         PlaceAtMe RtMerchant 1\n\
         endif\n",
    );
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    let here = (20_100, 0);
    // The word counts the scripts from 1.
    let merchant_row = built.program("critter", f::MERCHANT).row as i32 + 1;
    let created: Vec<(i32, i32)> = world.created.iter().map(|c| (c.0, c.3)).collect();
    assert_eq!(
        created,
        vec![
            (pid(f::MISC) as i32, -1),
            (pid(f::MISC) as i32, -1),
            // The list's level-1 entry, its count 2, no program.
            (pid(f::GUARD) as i32, -1),
            (pid(f::GUARD) as i32, -1),
            // An actor with a program gets it attached.
            (pid(f::MERCHANT) as i32, merchant_row),
        ]
    );
    assert!(world.created.iter().all(|c| (c.1, c.2) == here));
    assert_eq!(
        built.module.runtime.spawns[&key(f::LEVELED)],
        vec![(key(f::GUARD), 2)]
    );
}

#[test]
fn actor_values_write_stats_skills_and_state_and_read_back() {
    let built = build(
        "if RtResult == 0\n\
         player.SetActorValue Strength 8\n\
         player.ModActorValue Perception 2\n\
         player.SetActorValue Speech 40\n\
         player.ModActorValue Guns 5\n\
         SetActorValue Variable01 7\n\
         SetActorValue Health 50\n\
         endif\n\
         set RtResult to player.GetActorValue Strength\n\
         set RtResult2 to player.GetActorValue Speech\n\
         set s to GetActorValue Variable01\n",
    );
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.stats[&0], 8, "Strength set to 8");
    assert_eq!(world.stats[&1], 7, "Perception raised by 2");
    assert_eq!(world.globals[built.result(1)], 8);
    // Speech is Fallout 2 skill 14, small guns 0.
    assert_eq!(world.skills[&14], 40);
    assert_eq!(world.skills[&0], 15);
    assert_eq!(world.globals[built.result(2)], 40);
    let v01 = built.global(&transpile::actor_state::av_global(&key(f::R_MERCHANT), 62));
    assert_eq!(world.globals[v01], 7);
    assert!(
        !world.calls_of("critter_heal").is_empty(),
        "Health keeps critter_heal"
    );
    // A critter's stat: Fallout 2 changes the player's only.
    let npc = build("SetActorValue Strength 3\n");
    assert!(
        npc.fallbacks()
            .iter()
            .any(|r| r.contains("stat or skill of a critter"))
    );
}

#[test]
fn show_map_records_visibility_and_marks_a_built_area() {
    let built = build_with(
        "ShowMap RtMarkerRef\n\
         set RtResult to RtMarkerRef.GetMapMarkerVisible\n\
         set RtResult2 to RtHiddenMarkerRef.GetMapMarkerVisible\n",
        |_, facts| {
            facts.marker_areas.insert(key(f::R_MARKER), 7);
        },
    );
    let g = built.global(&rt::marker_global(&key(f::R_MARKER)));
    let hidden = built.global(&rt::marker_global(&key(f::R_HIDDEN_MARKER)));
    assert_eq!(
        built.module.globals_in_allocation_order()[hidden].initial,
        1
    );
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[g], 1);
    assert_eq!(world.globals[built.result(1)], 1);
    assert_eq!(world.globals[built.result(2)], 1);
    assert_eq!(world.areas, vec![(7, 1)]);
    // Travel: 2, and never lowered by a later plain `ShowMap`.
    let travel = build("ShowMap RtMarkerRef 1\nShowMap RtMarkerRef\n");
    let g = travel.global(&rt::marker_global(&key(f::R_MARKER)));
    let (mut world, mut merchant) = travel.run_merchant();
    travel.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[g], 2);
    assert!(world.areas.is_empty(), "no built area: visibility only");
}

#[test]
fn a_displayed_objective_marks_its_target_s_area_known() {
    // Objective 10 targets the guard (area 9) and the marker (area 7, its
    // map's); objective 20 targets nothing. Hiding an objective marks
    // nothing.
    let built = build_with(
        "SetObjectiveDisplayed RtQuest 10 1\n\
         SetObjectiveDisplayed RtQuest 20 1\n\
         SetObjectiveDisplayed RtQuest 10 0\n",
        |source, facts| {
            if let Some(q) = source.quests.get_mut(&key(f::QUEST))
                && let Some(o) = q.objectives.iter_mut().find(|o| o.index == 10)
            {
                o.targets = vec![
                    (key(f::R_GUARD), Vec::new()),
                    (key(f::R_MARKER), Vec::new()),
                ];
            }
            facts.reference_areas.insert(key(f::R_GUARD), 9);
            facts.reference_areas.insert(key(f::R_MARKER), 7);
        },
    );
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.areas, vec![(7, 1), (9, 1)]);
    // Without the table (any layer but a whole world): nothing marked.
    let plain = build("SetObjectiveDisplayed RtQuest 10 1\n");
    let (mut world, mut merchant) = plain.run_merchant();
    plain.tick(&mut world, &mut merchant);
    assert!(world.areas.is_empty());
}

const CHAIR: u32 = 0x880;
const CHAIR_SCRIPT: u32 = 0x881;
const R_CHAIR: u32 = 0xC10;
const CHAIR_OBJECT: u32 = 110;

/// The merchant reads the player's sitting state; a chair, or the player's
/// own bed, whose `OnActivate` block lets its default action run.
fn chair_layer(bed: bool) -> rt_support::Built {
    use transpile::ir::{BaseFiles, PlacedKind, PlacedObject, SimConfig};
    use transpile::source::{SourceBase, SourceBody, SourceName, SourceRef, SourceScript};
    let (mut source, mut slice) = rt_support::source("set RtResult to player.GetSitting\n");
    for (form, sig, name) in [
        (CHAIR, "FURN", "RtChair"),
        (CHAIR_SCRIPT, "SCPT", "RtChairScript"),
        (R_CHAIR, "REFR", "RtChairRef"),
    ] {
        source.names.push(SourceName {
            form: key(form),
            sig: sig.to_owned(),
            editor_id: name.to_owned(),
        });
    }
    source.names.sort();
    source.bases.insert(
        key(CHAIR),
        SourceBase {
            sig: "FURN".to_owned(),
            editor_id: Some("RtChair".to_owned()),
            script: Some(key(CHAIR_SCRIPT)),
        },
    );
    source.base_scripts.insert(key(CHAIR), key(CHAIR_SCRIPT));
    source.scripts.insert(
        key(CHAIR_SCRIPT),
        SourceScript {
            editor_id: Some("RtChairScript".to_owned()),
            script_type: 0,
            body: SourceBody {
                source: "scn RtChairScript\nbegin OnActivate\nActivate\nend\n".to_owned(),
                vars: Vec::new(),
                references: Vec::new(),
            },
        },
    );
    source.refs.insert(
        key(R_CHAIR),
        SourceRef {
            sig: "REFR".to_owned(),
            editor_id: Some("RtChairRef".to_owned()),
            base: Some(key(CHAIR)),
            linked_ref: None,
            enable_parent: None,
            initially_disabled: false,
            persistent: false,
            lock: None,
            cell: None,
            grid_cell: None,
        },
    );
    source.ref_bases.insert(key(R_CHAIR), key(CHAIR));
    slice.placement.objects.push(PlacedObject {
        map: rt_support::MAP.to_owned(),
        map_number: 1,
        elevation: 0,
        hex: 20_110,
        kind: PlacedKind::Scenery,
        object_id: Some(CHAIR_OBJECT),
        pid: Some(0x0200_0010),
        reference: Some(key(R_CHAIR)),
        base: Some(key(CHAIR)),
        ..PlacedObject::default()
    });
    let mut facts = rt_support::facts(&slice);
    facts.base_scripts.insert(
        key(CHAIR),
        transpile::ir::SimId::of(transpile::ir::SimKind::Script, &key(CHAIR_SCRIPT)),
    );
    if bed {
        source.own_beds.insert(key(R_CHAIR));
    }
    let module =
        transpile::build_module(&source, &slice, &SimConfig::default()).expect("the world builds");
    let out = transpile::lower_layer(
        &module,
        &facts,
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .expect("the world lowers");
    rt_support::Built { module, out }
}

#[test]
fn a_seat_s_default_action_seats_the_player_and_get_sitting_reads_it() {
    let built = chair_layer(false);
    assert!(built.module.furniture.contains(&key(R_CHAIR)));
    assert!(built.module.beds.is_empty());
    let chair = built
        .out
        .plan
        .programs
        .iter()
        .find(|p| p.owner.contains("RtChair") || p.owner == key(CHAIR).to_string())
        .unwrap_or_else(|| panic!("no chair program: {:?}", built.out.plan.programs));
    let bytes = built.bytes(chair).to_vec();
    rt_support::assert_program_ok(&chair.stem, &bytes);
    let seat = built.global(&transpile::actor_state::sit_global());
    let (mut world, mut merchant) = built.run_merchant();
    assert_eq!(world.globals[seat], -1, "not seated at the start");
    world.objects.insert(
        CHAIR_OBJECT,
        rt_support::Obj {
            hex: 20_110,
            ..rt_support::Obj::default()
        },
    );
    // Not seated: 0.
    world.objects.get_mut(&DUDE).unwrap().hex = 20_111;
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[built.result(1)], 0);
    // The player uses the chair: seated on it (map 1, hex 20110, 0).
    world.self_obj = CHAIR_OBJECT;
    world.source_obj = DUDE;
    let mut program = rt_support::Instance::load(&chair.stem, &bytes, &mut world);
    program.call(&mut world, "use_p_proc");
    assert_eq!(world.globals[seat], 262_144 + 20_110 * 4);
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[built.result(1)], 3, "seated beside the chair");
    // Walking away is standing up.
    world.objects.get_mut(&DUDE).unwrap().hex = 20_150;
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[built.result(1)], 0);
    // Without a reader of GetSitting the layer has no seat and no global.
    let plain = build("set RtResult to 1\n");
    assert!(plain.module.furniture.is_empty());
    assert!(!plain.has_global(&transpile::actor_state::sit_global()));
}

#[test]
fn a_scripted_door_used_by_the_player_shows_its_message_box() {
    use transpile::ir::{BaseFiles, PlacedKind, PlacedObject, SimConfig};
    use transpile::obscript::DeclaredVar;
    use transpile::source::{
        CondValue, SourceBase, SourceBody, SourceCondition, SourceMessage, SourceName, SourceRef,
        SourceScript,
    };
    const DOOR: u32 = 0x890;
    const DOOR_SCRIPT: u32 = 0x891;
    const R_DOOR: u32 = 0xC20;
    const MSG: u32 = 0x892;
    const DOOR_OBJECT: u32 = 120;
    // An invented lift door: its `OnActivate` shows a floor menu (a
    // message box with buttons) to the player instead of opening, under a
    // quest condition or-ed with a reference test, as script lifts do.
    let (mut source, mut slice) = rt_support::source("set s to 0\n");
    for (form, sig, name) in [
        (DOOR, "DOOR", "RtLiftDoor"),
        (DOOR_SCRIPT, "SCPT", "RtLiftDoorScript"),
        (R_DOOR, "REFR", "RtLiftDoorRef"),
        (MSG, "MESG", "RtLiftMessage"),
    ] {
        source.names.push(SourceName {
            form: key(form),
            sig: sig.to_owned(),
            editor_id: name.to_owned(),
        });
    }
    source.names.sort();
    source.messages.insert(
        key(MSG),
        SourceMessage {
            editor_id: Some("RtLiftMessage".to_owned()),
            title: None,
            text: Some("Which floor?".to_owned()),
            flags: 1,
            buttons: vec![
                ("Stay here".to_owned(), Vec::new()),
                // Shown while the player carries the item: the data's
                // shape, `GetItemCount` run on the player's reference
                // (`0x14`, no record of the plugin list).
                (
                    "Basement".to_owned(),
                    vec![SourceCondition {
                        function: 47,
                        comparison: ">".to_owned(),
                        value: CondValue::Literal(0.0),
                        param1: f::MISC,
                        param2: 0,
                        param1_form: Some(key(f::MISC)),
                        param2_form: None,
                        run_on: 2,
                        reference: Some(key(0x14)),
                        is_or: false,
                    }],
                ),
            ],
        },
    );
    source.bases.insert(
        key(DOOR),
        SourceBase {
            sig: "DOOR".to_owned(),
            editor_id: Some("RtLiftDoor".to_owned()),
            script: Some(key(DOOR_SCRIPT)),
        },
    );
    source.base_scripts.insert(key(DOOR), key(DOOR_SCRIPT));
    source.scripts.insert(
        key(DOOR_SCRIPT),
        SourceScript {
            editor_id: Some("RtLiftDoorScript".to_owned()),
            script_type: 0,
            body: SourceBody {
                source: "scn RtLiftDoorScript\r\n\r\nint Button\r\n\r\nref ThisDoor\r\n\r\nbegin OnActivate\r\n\r\n\tSet ThisDoor to GetSelf\r\n\t\r\n\tif IsActionRef Player == 1\r\n\t\tif (getStage RtQuest == 0) || (ThisDoor == RtMerchantRef)\r\n\t\t\tshowmessage RtLiftMessage\r\n\t\telse\r\n\t\t\t;Activate\r\n\t\tendif\r\n\telse\r\n\t\tActivate\r\n\tendif\r\nend\r\n\r\nbegin GameMode\r\n\tset Button to GetButtonPressed\r\n\tif Button == 1\r\n\t\tset RtResult to 5\r\n\tendif\r\nend\r\n"
                    .to_owned(),
                vars: vec![
                    DeclaredVar {
                        index: 1,
                        name: "Button".to_owned(),
                        flags: 1,
                    },
                    DeclaredVar {
                        index: 2,
                        name: "ThisDoor".to_owned(),
                        flags: 1,
                    },
                ],
                references: Vec::new(),
            },
        },
    );
    source.refs.insert(
        key(R_DOOR),
        SourceRef {
            sig: "REFR".to_owned(),
            editor_id: Some("RtLiftDoorRef".to_owned()),
            base: Some(key(DOOR)),
            linked_ref: None,
            enable_parent: None,
            initially_disabled: false,
            persistent: true,
            lock: None,
            cell: None,
            grid_cell: None,
        },
    );
    source.ref_bases.insert(key(R_DOOR), key(DOOR));
    slice.placement.objects.push(PlacedObject {
        map: rt_support::MAP.to_owned(),
        map_number: 1,
        elevation: 0,
        hex: 20_120,
        kind: PlacedKind::Door,
        object_id: Some(DOOR_OBJECT),
        pid: Some(0x0200_0020),
        reference: Some(key(R_DOOR)),
        base: Some(key(DOOR)),
        ..PlacedObject::default()
    });
    let mut facts = rt_support::facts(&slice);
    facts.base_scripts.insert(
        key(DOOR),
        transpile::ir::SimId::of(transpile::ir::SimKind::Script, &key(DOOR_SCRIPT)),
    );
    let module =
        transpile::build_module(&source, &slice, &SimConfig::default()).expect("the world builds");
    let out = transpile::lower_layer(
        &module,
        &facts,
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .expect("the world lowers");
    let built = rt_support::Built { module, out };
    let door = built
        .out
        .plan
        .programs
        .iter()
        .find(|p| p.owner.contains("RtLiftDoor") || p.owner == key(DOOR).to_string())
        .unwrap_or_else(|| panic!("no door program: {:?}", built.out.plan.programs));
    let bytes = built.bytes(door).to_vec();
    rt_support::assert_program_ok(&door.stem, &bytes);
    let (mut world, _merchant) = built.run_merchant();
    world.objects.insert(
        DOOR_OBJECT,
        rt_support::Obj {
            hex: 20_120,
            ..rt_support::Obj::default()
        },
    );
    world.self_obj = DOOR_OBJECT;
    world.source_obj = DUDE;
    let gate = built.global(&SimId::of(SimKind::Message, &key(MSG)).with_sub(2));
    let mut program = rt_support::Instance::load(&door.stem, &bytes, &mut world);
    program.call(&mut world, "use_p_proc");
    assert_eq!(
        world.calls_of("mod_reader_open").len(),
        1,
        "the floor menu opens: {}",
        built.asm(door)
    );
    assert_eq!(
        world.globals[gate], 0,
        "no item carried: the button is hidden"
    );
    // The player carries the item: the button is shown.
    let item = 130;
    world.objects.insert(
        item,
        rt_support::Obj {
            pid: pid(f::MISC) as i32,
            ..rt_support::Obj::default()
        },
    );
    world.objects.get_mut(&DUDE).unwrap().inventory.push(item);
    program.call(&mut world, "use_p_proc");
    assert_eq!(
        world.globals[gate],
        1,
        "the item is carried: the button is shown: {}",
        built.asm(door)
    );
}

#[test]
fn a_talking_activator_named_as_a_speaker_talks_from_its_object_program() {
    use transpile::ir::{ActorKind, BaseFiles, PlacedKind, PlacedObject, SimConfig};
    use transpile::source::{SourceBase, SourceCondition, SourceRef};
    let (mut source, mut slice) = rt_support::source("");
    with_topic("GREETING", "")(&mut source, &mut transpile::lowered::LowerFacts::default());
    // An invented console that speaks: a `TACT` base placed once, the
    // greeting's speaker by `GetIsID`.
    let speaker = key(0x8a0);
    let placed = key(0x8a1);
    source.bases.insert(
        speaker.clone(),
        SourceBase {
            sig: "TACT".to_owned(),
            editor_id: Some("RtConsole".to_owned()),
            script: None,
        },
    );
    source.refs.insert(
        placed.clone(),
        SourceRef {
            sig: "REFR".to_owned(),
            editor_id: None,
            base: Some(speaker.clone()),
            linked_ref: None,
            enable_parent: None,
            initially_disabled: false,
            persistent: true,
            lock: None,
            cell: None,
            grid_cell: None,
        },
    );
    source.ref_bases.insert(placed.clone(), speaker.clone());
    let info = source.infos.get_mut(&key(0x871)).expect("the greeting");
    info.speaker = None;
    info.conditions = vec![SourceCondition::literal(72, "==", 1.0).with_form(speaker.clone())];
    slice.placement.objects.push(PlacedObject {
        map: rt_support::MAP.to_owned(),
        map_number: 1,
        elevation: 0,
        hex: 20_108,
        kind: PlacedKind::Scenery,
        object_id: Some(60),
        pid: Some(0x0200_0060),
        reference: Some(placed.clone()),
        base: Some(speaker.clone()),
        ..PlacedObject::default()
    });
    let facts = rt_support::facts(&slice);
    let module = transpile::build_module(&source, &slice, &SimConfig::default()).expect("builds");
    assert_eq!(module.actors[&speaker].kind, ActorKind::Talking);
    assert!(module.dialogues.contains_key(&speaker), "its own dialogue");
    let out = transpile::lower_layer(
        &module,
        &facts,
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .expect("lowers");
    let programs: Vec<_> = out
        .plan
        .programs
        .iter()
        .filter(|p| p.owner == speaker.to_string())
        .collect();
    assert_eq!(programs.len(), 1, "one program: {programs:?}");
    assert_eq!(programs[0].kind, "object", "no critter program");
    for procedure in ["use_p_proc", "talk_p_proc", "say"] {
        assert!(
            programs[0].procedures.iter().any(|p| p == procedure),
            "{procedure} in {:?}",
            programs[0].procedures
        );
    }
    for (path, bytes) in &out.lowered.files {
        if path.ends_with(".int") {
            rt_support::assert_program_ok(path, bytes);
        }
    }
}

#[test]
fn a_talking_activator_that_says_a_topic_has_its_float_procedure() {
    use transpile::ir::{BaseFiles, PlacedKind, PlacedObject, SimConfig};
    use transpile::obscript::DeclaredVar;
    use transpile::source::{
        SourceBase, SourceBody, SourceCondition, SourceName, SourceRef, SourceScript,
    };
    let (mut source, mut slice) = rt_support::source("");
    with_topic("GREETING", "")(&mut source, &mut transpile::lowered::LowerFacts::default());
    // An invented speaking console whose own script says the greeting
    // once (`Say` on self: a floated line, `fl_<t>`).
    let speaker = key(0x8a0);
    let placed = key(0x8a1);
    let script = key(0x8a2);
    source.names.push(SourceName {
        form: script.clone(),
        sig: "SCPT".to_owned(),
        editor_id: "RtConsoleScript".to_owned(),
    });
    source.names.sort();
    source.scripts.insert(
        script.clone(),
        SourceScript {
            editor_id: Some("RtConsoleScript".to_owned()),
            script_type: 0,
            body: SourceBody {
                source: "scn RtConsoleScript\nshort s\nbegin GameMode\nif s == 0\nset s to 1\nSay GREETING\nendif\nend\n"
                    .to_owned(),
                vars: vec![DeclaredVar {
                    index: 1,
                    name: "s".to_owned(),
                    flags: 1,
                }],
                references: Vec::new(),
            },
        },
    );
    source.bases.insert(
        speaker.clone(),
        SourceBase {
            sig: "TACT".to_owned(),
            editor_id: Some("RtConsole".to_owned()),
            script: Some(script.clone()),
        },
    );
    source.base_scripts.insert(speaker.clone(), script.clone());
    source.refs.insert(
        placed.clone(),
        SourceRef {
            sig: "REFR".to_owned(),
            editor_id: None,
            base: Some(speaker.clone()),
            linked_ref: None,
            enable_parent: None,
            initially_disabled: false,
            persistent: true,
            lock: None,
            cell: None,
            grid_cell: None,
        },
    );
    source.ref_bases.insert(placed.clone(), speaker.clone());
    let info = source.infos.get_mut(&key(0x871)).expect("the greeting");
    info.speaker = None;
    info.conditions = vec![SourceCondition::literal(72, "==", 1.0).with_form(speaker.clone())];
    slice.placement.objects.push(PlacedObject {
        map: rt_support::MAP.to_owned(),
        map_number: 1,
        elevation: 0,
        hex: 20_108,
        kind: PlacedKind::Scenery,
        object_id: Some(60),
        pid: Some(0x0200_0060),
        reference: Some(placed.clone()),
        base: Some(speaker.clone()),
        ..PlacedObject::default()
    });
    let mut facts = rt_support::facts(&slice);
    facts.base_scripts.insert(
        speaker.clone(),
        transpile::ir::SimId::of(transpile::ir::SimKind::Script, &script),
    );
    let module = transpile::build_module(&source, &slice, &SimConfig::default()).expect("builds");
    let out = transpile::lower_layer(
        &module,
        &facts,
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .expect("lowers");
    let program = out
        .plan
        .programs
        .iter()
        .find(|p| p.owner == speaker.to_string())
        .expect("its program");
    assert_eq!(program.kind, "object");
    assert!(
        program.procedures.iter().any(|p| p.starts_with("fl_")),
        "the floated line's procedure: {:?}",
        program.procedures
    );
    assert!(
        out.plan.fallbacks.is_empty(),
        "no program falls back: {:?}",
        out.plan.fallbacks
    );
    for (path, bytes) in &out.lowered.files {
        if path.ends_with(".int") {
            rt_support::assert_program_ok(path, bytes);
        }
    }
}

/// Another script asks a talking activator to speak: its object program
/// reads the say mailbox on its tick, floats the line, runs the line's
/// result script and, one tick later, its own `SayToDone` block.
#[test]
fn a_talking_activator_says_what_another_script_asks_of_it() {
    use transpile::ir::{BaseFiles, PlacedKind, PlacedObject, SimConfig};
    use transpile::source::{
        SourceBase, SourceBody, SourceCondition, SourceName, SourceRef, SourceScript,
    };
    const OBJECT: u32 = 60;
    let (mut source, mut slice) =
        rt_support::source("if RtResult == 0\nset RtResult to 1\nRtConsoleRef.Say RtNews\nendif\n");
    with_topic("RtNews", "set RtResult to 5\n")(
        &mut source,
        &mut transpile::lowered::LowerFacts::default(),
    );
    let speaker = key(0x8a0);
    let placed = key(0x8a1);
    let script = key(0x8a2);
    for (form, sig, editor_id) in [
        (&script, "SCPT", "RtConsoleScript"),
        (&placed, "REFR", "RtConsoleRef"),
    ] {
        source.names.push(SourceName {
            form: form.clone(),
            sig: sig.to_owned(),
            editor_id: editor_id.to_owned(),
        });
    }
    source.names.sort();
    source.scripts.insert(
        script.clone(),
        SourceScript {
            editor_id: Some("RtConsoleScript".to_owned()),
            script_type: 0,
            body: SourceBody {
                source:
                    "scn RtConsoleScript\nbegin SayToDone RtNews\nset RtResult2 to RtResult2 + 1\nend\n"
                        .to_owned(),
                vars: Vec::new(),
                references: Vec::new(),
            },
        },
    );
    source.bases.insert(
        speaker.clone(),
        SourceBase {
            sig: "TACT".to_owned(),
            editor_id: Some("RtConsole".to_owned()),
            script: Some(script.clone()),
        },
    );
    source.base_scripts.insert(speaker.clone(), script.clone());
    source.refs.insert(
        placed.clone(),
        SourceRef {
            sig: "REFR".to_owned(),
            editor_id: Some("RtConsoleRef".to_owned()),
            base: Some(speaker.clone()),
            linked_ref: None,
            enable_parent: None,
            initially_disabled: false,
            persistent: true,
            lock: None,
            cell: None,
            grid_cell: None,
        },
    );
    source.ref_bases.insert(placed.clone(), speaker.clone());
    let info = source.infos.get_mut(&key(0x871)).expect("the line");
    info.speaker = None;
    info.conditions = vec![SourceCondition::literal(72, "==", 1.0).with_form(speaker.clone())];
    slice.placement.objects.push(PlacedObject {
        map: rt_support::MAP.to_owned(),
        map_number: 1,
        elevation: 0,
        hex: 20_108,
        kind: PlacedKind::Scenery,
        object_id: Some(OBJECT),
        pid: Some(0x0200_0060),
        reference: Some(placed),
        base: Some(speaker.clone()),
        ..PlacedObject::default()
    });
    let mut facts = rt_support::facts(&slice);
    facts.base_scripts.insert(
        speaker.clone(),
        transpile::ir::SimId::of(transpile::ir::SimKind::Script, &script),
    );
    let module = transpile::build_module(&source, &slice, &SimConfig::default()).expect("builds");
    let out = transpile::lower_layer(
        &module,
        &facts,
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .expect("lowers");
    let built = rt_support::Built { module, out };
    let mailbox = built.global(&rt::say_global(&speaker));
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[mailbox], 1, "requested");

    let plan = built.program("object", 0x8a0);
    rt_support::assert_program_ok(&plan.stem, built.bytes(plan));
    world.locals = vec![0; plan.local_vars as usize];
    world.self_obj = OBJECT;
    world.fixed_param = 1;
    let mut console = rt_support::Instance::load(&plan.stem, built.bytes(plan), &mut world);
    // Its clock starts with the map.
    let timers = world.calls_of("add_timer_event").len();
    console.call(&mut world, "map_enter_p_proc");
    assert_eq!(world.calls_of("add_timer_event").len(), timers + 1);
    let said = world.calls_of("float_msg").len();
    let mut tick = |world: &mut rt_support::World| {
        console.call(world, "timed_event_p_proc");
        (
            world.globals[mailbox],
            world.calls_of("float_msg").len() - said,
            world.globals[built.result(1)],
            world.globals[built.result(2)],
        )
    };
    assert_eq!(tick(&mut world), (0, 1, 5, 0), "the line and its script");
    assert_eq!(tick(&mut world), (0, 1, 5, 1), "said: its own block");
    assert_eq!(tick(&mut world), (0, 1, 5, 1), "once");
}

/// Contracts 14.45: a line kept for one listener (`GetIsID` on the target)
/// is said when a script says it to that person, by the speaker's own
/// `SayTo` or asked of it by a request, and not to the player.
#[test]
fn a_line_for_one_listener_is_said_to_that_listener() {
    use transpile::source::SourceCondition;
    for (call, asked, said) in [
        ("SayTo RtGuardRef RtNews", false, true),
        ("RtMerchantRef.SayTo RtGuardRef RtNews", true, true),
        ("SayTo player RtNews", false, false),
    ] {
        let script = format!("if RtResult == 0\nset RtResult to 1\n{call}\nendif\n");
        let built = rt_support::build_with(&script, |source, facts| {
            with_topic("RtNews", "set RtResult to 5\n")(source, facts);
            source
                .infos
                .get_mut(&key(0x871))
                .expect("the line")
                .conditions = vec![
                SourceCondition::literal(72, "==", 1.0)
                    .with_form(key(f::GUARD))
                    .on(1, None),
            ];
        });
        let mailbox = rt::say_global(&key(f::MERCHANT));
        assert_eq!(built.has_global(&mailbox), asked, "{call}: its mailbox");
        let (mut world, mut merchant) = built.run_merchant();
        built.tick(&mut world, &mut merchant);
        if asked {
            assert_eq!(
                world.globals[built.global(&mailbox)],
                1,
                "{call}: requested"
            );
            assert_eq!(world.calls_of("float_msg").len(), 0, "{call}: not yet");
            built.tick(&mut world, &mut merchant);
            assert_eq!(world.globals[built.global(&mailbox)], 0, "{call}: read");
        }
        assert_eq!(
            (
                world.calls_of("float_msg").len(),
                world.globals[built.result(1)]
            ),
            if said { (1, 5) } else { (0, 1) },
            "{call}"
        );
    }
}

/// Gives the merchant a greeting INFO whose result script is `script`.
fn with_dialogue(
    script: &'static str,
) -> impl FnOnce(&mut transpile::source::SimSource, &mut transpile::lowered::LowerFacts) {
    with_topic("GREETING", script)
}

/// Gives the merchant a topic `editor_id` with one INFO (result script
/// `script`).
fn with_topic(
    editor_id: &'static str,
    script: &'static str,
) -> impl FnOnce(&mut transpile::source::SimSource, &mut transpile::lowered::LowerFacts) {
    move |source, _| {
        // The INFO's quest runs from the start.
        if let Some(q) = source.quests.get_mut(&key(f::QUEST)) {
            q.flags = 1;
        }
        let topic = key(0x870);
        source.names.push(transpile::source::SourceName {
            form: topic.clone(),
            sig: "DIAL".to_owned(),
            editor_id: editor_id.to_owned(),
        });
        source.names.sort();
        source.topics.insert(
            topic.clone(),
            SourceTopic {
                editor_id: Some(editor_id.to_owned()),
                name: Some("Greeting".to_owned()),
                topic_type: 0,
                flags: 0,
                priority: 50.0,
            },
        );
        source.infos.insert(
            key(0x871),
            SourceInfo {
                topic,
                quest: Some(key(f::QUEST)),
                order: (0, 0),
                info_type: 0,
                next_speaker: 0,
                flags: 0,
                speaker: Some(key(f::MERCHANT)),
                prompt: None,
                responses: vec![SourceResponse {
                    number: 1,
                    emotion_type: 0,
                    emotion_value: 0,
                    text: "Hello.".to_owned(),
                }],
                conditions: Vec::new(),
                choices: Vec::new(),
                link_from: Vec::new(),
                add_topics: Vec::new(),
                begin: (!script.is_empty()).then(|| transpile::source::SourceBody {
                    source: script.to_owned(),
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
    }
}

#[test]
fn show_barter_menu_outside_dialogue_opens_at_the_next_talk() {
    let built = build_with("RtMerchantRef.ShowBarterMenu\n", with_dialogue(""));
    let g = built.global(&rt::barter_global(&key(f::MERCHANT)));
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[g], 1, "deferred");
    assert_eq!(world.barters, 0);
    assert!(merchant.has("talk_p_proc"));
    world.self_obj = object(f::R_MERCHANT);
    merchant.call(&mut world, "talk_p_proc");
    assert_eq!(world.barters, 1, "opened by the talk");
    assert_eq!(world.globals[g], 0, "consumed");
}

#[test]
fn a_talk_runs_on_activate_with_the_player_as_the_action_reference() {
    // The engine runs `talk_p_proc` with no source object; an `OnActivate`
    // block that checks `IsActionRef player` before `Activate` still opens
    // the dialogue.
    let built = build_with(
        "set s to 0\n\
         end\n\
         begin OnActivate\n\
         if IsActionRef player\n\
         set RtResult to 7\n\
         Activate\n\
         endif",
        with_dialogue(""),
    );
    let (mut world, mut merchant) = built.run_merchant();
    world.self_obj = object(f::R_MERCHANT);
    merchant.call(&mut world, "talk_p_proc");
    assert_eq!(
        world.globals[built.result(1)],
        7,
        "the player is the action reference"
    );
    assert!(
        !world.calls_of("start_gdialog").is_empty(),
        "Activate opened the dialogue"
    );
}

/// Runs the merchant's `use_p_proc` for `user` and returns the results.
fn used_by(source: &str, user: u32) -> (i32, i32) {
    let built = build_with(source, with_dialogue("RtMerchantRef.Activate player\n"));
    let (mut world, mut merchant) = built.run_merchant();
    world.self_obj = object(f::R_MERCHANT);
    world.source_obj = user;
    if user == DUDE {
        merchant.call(&mut world, "talk_p_proc");
    } else {
        merchant.call(&mut world, "use_p_proc");
    }
    built.tick(&mut world, &mut merchant);
    (
        world.globals[built.result(1)],
        world.globals[built.result(2)],
    )
}

#[test]
fn a_variable_set_to_the_action_reference_holds_who_acted() {
    // Set and read in one block: the object itself, whoever it is.
    let source = "set s to 0\n\
         end\n\
         ref who\n\
         begin OnActivate\n\
         set who to GetActionRef\n\
         if who.GetIsReference player\n\
         set RtResult to 7\n\
         elseif who.GetIsReference RtMerchantRef\n\
         set RtResult to 8\n\
         else\n\
         set RtResult2 to 9\n\
         endif";
    assert_eq!(used_by(source, DUDE), (7, 0), "the player");
    assert_eq!(used_by(source, object(f::R_MERCHANT)), (8, 0), "another");
}

#[test]
fn factions_and_perks_are_answered_for_whoever_acted() {
    // The guard is in the gang by its record; the merchant is not.
    let source = "set s to 0\n\
         end\n\
         ref who\n\
         begin OnActivate\n\
         set who to GetActionRef\n\
         if who.GetInFaction PlayerFaction\n\
         set RtResult to 7\n\
         elseif who.GetInFaction RtGangFaction\n\
         set RtResult to 8\n\
         else\n\
         set RtResult to 9\n\
         endif\n\
         set RtResult2 to who.GetFactionRank RtGangFaction";
    assert_eq!(used_by(source, DUDE), (7, -1), "the player");
    assert_eq!(used_by(source, object(f::R_GUARD)), (8, 0), "the guard");
    assert_eq!(used_by(source, object(f::R_MERCHANT)), (9, -1), "neither");
}

#[test]
fn an_action_reference_read_by_a_later_block_is_kept_for_the_player() {
    // Read in another block: a stored code, which knows the player only.
    let source = "if who.GetIsReference player\n\
         set RtResult to 7\n\
         endif\n\
         if who == 0\n\
         set RtResult2 to 1\n\
         endif\n\
         end\n\
         ref who\n\
         begin OnActivate\n\
         set who to GetActionRef";
    assert_eq!(used_by(source, DUDE), (7, 0), "the player");
    assert_eq!(used_by(source, object(f::R_MERCHANT)), (0, 1), "no code");
}

#[test]
fn show_barter_menu_inside_dialogue_opens_at_once() {
    let built = build_with("set RtResult to 0\n", with_dialogue("ShowBarterMenu\n"));
    assert!(!built.has_global(&rt::barter_global(&key(f::MERCHANT))));
    let plan = built.program("critter", f::MERCHANT);
    assert!(built.asm(plan).contains("gdialog_barter"));
}

#[test]
fn open_state_and_level_read_engine_state() {
    let built = build(
        "set RtResult to GetOpenState\n\
         set RtResult2 to player.GetLevel\n",
    );
    let (mut world, mut merchant) = built.run_merchant();
    world.level = 7;
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[built.result(1)], 3, "closed");
    assert_eq!(world.globals[built.result(2)], 7);
    world.objects.get_mut(&object(f::R_MERCHANT)).unwrap().open = true;
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[built.result(1)], 1, "open");
    let _ = (DUDE, SimId::of(SimKind::Global, &key(f::RESULT)));
}

#[test]
fn a_script_opens_and_closes_a_locked_object_and_leaves_it_locked() {
    let built = build(
        "RtMerchantRef.SetOpenState 1\n\
         set RtResult to GetOpenState\n\
         RtMerchantRef.SetOpenState 0\n\
         set RtResult2 to GetOpenState\n",
    );
    for locked in [true, false] {
        let (mut world, mut merchant) = built.run_merchant();
        let me = object(f::R_MERCHANT);
        world.objects.get_mut(&me).unwrap().locked = locked;
        built.tick(&mut world, &mut merchant);
        assert_eq!(world.globals[built.result(1)], 1, "open, locked {locked}");
        assert_eq!(world.globals[built.result(2)], 3, "closed, locked {locked}");
        assert_eq!(world.objects[&me].locked, locked, "the lock is as before");
    }
}

#[test]
fn open_state_of_a_reference_with_no_object_is_kept_in_a_global() {
    // The marker reference has no object in the build (as a desk painted
    // into the floor): its open state starts closed and `SetOpenState`
    // changes what `GetOpenState` reads. The merchant, placed, keeps its
    // object's state and gets no global.
    let built = build(
        "set RtResult to RtMarkerRef.GetOpenState\n\
         RtMarkerRef.SetOpenState 1\n\
         set RtResult2 to RtMarkerRef.GetOpenState\n\
         RtMerchantRef.SetOpenState 1\n",
    );
    let g = built.global(&rt::open_state_global(&key(f::R_MARKER)));
    assert_eq!(built.module.globals_in_allocation_order()[g].initial, 3);
    assert!(!built.has_global(&rt::open_state_global(&key(f::R_MERCHANT))));
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[built.result(1)], 3, "closed at the start");
    assert_eq!(world.globals[built.result(2)], 1, "open once set");
    assert_eq!(world.globals[g], 1);
}

#[test]
fn open_state_of_a_placed_activator_is_kept_in_a_global() {
    // The marker reference placed as scenery (an activator: a desk that
    // slides aside): the engine opens no scenery, so its state is the
    // global's, and `SetOpenState` changes what `GetOpenState` reads.
    let desk = transpile::ir::PlacedObject {
        map: rt_support::MAP.to_owned(),
        map_number: 1,
        elevation: 0,
        hex: 20_108,
        kind: transpile::ir::PlacedKind::Scenery,
        object_id: Some(object(f::R_MARKER) - 100),
        pid: Some(0x0200_0001),
        reference: Some(key(f::R_MARKER)),
        ..transpile::ir::PlacedObject::default()
    };
    let built = rt_support::build_placing(
        "set RtResult to RtMarkerRef.GetOpenState\n\
         RtMarkerRef.SetOpenState 1\n\
         set RtResult2 to RtMarkerRef.GetOpenState\n",
        desk,
    );
    let g = built.global(&rt::open_state_global(&key(f::R_MARKER)));
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[built.result(1)], 3, "closed at the start");
    assert_eq!(world.globals[built.result(2)], 1, "open once set");
    assert_eq!(world.globals[g], 1);
}

#[test]
fn another_references_variable_of_a_shared_script_stays_its_own() {
    // The guard's base gets the merchant's script too. Code sets the
    // guard's `s` (hoisted into a global of the guard's); the merchant's
    // program reads its own `s`, an instance local, not the guard's.
    let built = build_with("set RtGuardRef.s to 5\nset RtResult to s\n", |source, _| {
        let script = key(f::MERCHANT_SCRIPT);
        source.actors.get_mut(&key(f::GUARD)).unwrap().script = Some(script.clone());
        source.bases.get_mut(&key(f::GUARD)).unwrap().script = Some(script.clone());
        source.base_scripts.insert(key(f::GUARD), script);
    });
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[built.result(1)], 0, "the merchant's own s");
    let guard_s = built
        .module
        .globals_in_allocation_order()
        .iter()
        .position(|g| g.name.contains("RTGUARDREF"))
        .expect("the guard's hoisted s");
    assert_eq!(world.globals[guard_s], 5);
}

#[test]
fn get_distance_to_a_marker_reads_its_hex() {
    // The marker reference has no object: a marker of the index on hex
    // 20,110 (the merchant stands on 20,100), then on another elevation.
    let marker = |elevation: u8| transpile::ir::PlacedObject {
        map: rt_support::MAP.to_owned(),
        map_number: 1,
        elevation,
        hex: 20_110,
        kind: transpile::ir::PlacedKind::Scenery,
        marker: true,
        reference: Some(key(f::R_MARKER)),
        ..transpile::ir::PlacedObject::default()
    };
    let run = |elevation: u8| {
        let built = rt_support::build_placing(
            "set RtResult to GetDistance RtMarkerRef\n",
            marker(elevation),
        );
        let (mut world, mut merchant) = built.run_merchant();
        built.tick(&mut world, &mut merchant);
        world.globals[built.result(1)]
    };
    let near = run(0);
    assert!(near > 0 && near < 1_000_000, "{near}");
    assert_eq!(near % 10, 0, "ten hexes times the spacing: {near}");
    let storey = transpile::packages::UNITS_PER_STOREY;
    assert_eq!(run(1), near + storey, "one floor up");
    assert_eq!(run(2), near + 2 * storey, "two floors up");
}

#[test]
fn get_distance_reaches_across_floors() {
    let built = rt_support::build("set RtResult to GetDistance player\n");
    // The merchant stands on hex 20,100, elevation 0.
    let run = |hex: i32, elevation: i32, hidden: bool| {
        let (mut world, mut merchant) = built.run_merchant();
        let dude = world.objects.get_mut(&rt_support::DUDE).unwrap();
        dude.hex = hex;
        dude.elevation = elevation;
        if hidden {
            world.hidden.insert(rt_support::DUDE);
        }
        built.tick(&mut world, &mut merchant);
        world.globals[built.result(1)]
    };
    let storey = transpile::packages::UNITS_PER_STOREY;
    let near = run(20_102, 0, false);
    let far = run(20_170, 0, false);
    assert_eq!(near, 2 * transpile::packages::UNITS_PER_HEX);
    assert_eq!(run(20_102, 0, true), near, "one floor: as before");
    assert_eq!(run(20_102, 1, false), near + storey);
    assert_eq!(run(20_102, 2, false), near + 2 * storey);
    assert_eq!(run(20_170, 1, false), far + storey, "far stays far");
    assert_eq!(run(20_102, 1, true), 1_000_000, "hidden there");
    assert_eq!(run(-1, 1, false), 1_000_000, "carried");
}

#[test]
fn the_runtime_words_are_the_engines() {
    use vault_vm::WordSet;
    use vault_vm::extensions::{self, PushKind};
    for word in transpile::codegen::runtime::words::ALL {
        let number = emit::int::Words::FALLOUT2
            .word_named(word.name)
            .unwrap_or_else(|| panic!("{} does not assemble under Fallout 2", word.name));
        // Below the overlap the engine's sfall mode gives to its own words.
        assert!(number < 0x8156, "{} is in the sfall overlap", word.name);
        let spec = extensions::opcode_in(&WordSet::FALLOUT2, number)
            .unwrap_or_else(|| panic!("{} has no Fallout 2 row", word.name));
        assert!(spec.registered && !spec.variable, "{}", word.name);
        assert_eq!(spec.name, word.name);
        assert_eq!(spec.operands.len(), usize::from(word.args), "{}", word.name);
        assert_eq!(spec.push != PushKind::None, word.push, "{}", word.name);
    }
}

#[test]
fn place_at_me_read_as_a_value_is_stack_correct() {
    // A store pushes its operands before the value: the spawn must leave the
    // stack as it found it (the stack model and the VM both check).
    let built = build(
        "if RtResult2 == 0\n\
         set RtResult2 to 1\n\
         set RtResult to PlaceAtMe RtMisc 1\n\
         set s to RtMerchantRef.PlaceLeveledActorAtMe RtLeveledGuard\n\
         endif\n",
    );
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    assert_eq!(
        world.globals[built.result(1)],
        0,
        "the new reference is not kept"
    );
    assert_eq!(world.created.len(), 3, "{:?}", world.created);
    assert!(
        built
            .fallbacks()
            .iter()
            .any(|r| r.contains("as a value: spawned"))
    );
}

#[test]
fn say_on_another_actor_is_floated_by_its_own_program() {
    let built = build_with(
        "if RtResult == 0\n\
         set RtResult to 1\n\
         RtMerchantRef.SayTo player RtNews\n\
         endif\n",
        with_topic("RtNews", ""),
    );
    let g = built.global(&rt::say_global(&key(f::MERCHANT)));
    assert_eq!(
        built.module.runtime.says[&key(f::MERCHANT)],
        vec![key(0x870)]
    );
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[g], 1, "requested");
    let before = world.calls_of("float_msg").len();
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[g], 0, "consumed");
    assert_eq!(
        world.calls_of("float_msg").len(),
        before + 1,
        "floated once"
    );
}

#[test]
fn stop_combat_teammates_and_equipment_run() {
    let built = build(
        "if RtResult == 0\n\
         set RtResult to 1\n\
         RtGuardRef.StopCombat player\n\
         RtGuardRef.SetPlayerTeammate 1\n\
         SetPlayerTeammate 1\n\
         SetPlayerTeammate 0\n\
         EquipItem RtRifle\n\
         RtGuardRef.EquipItem RtArmor\n\
         endif\n",
    );
    let (mut world, mut merchant) = built.run_merchant();
    world
        .exports
        .insert(b"r2".to_vec(), object(f::R_GUARD) as i32);
    world
        .exports
        .insert(b"r1".to_vec(), object(f::R_MERCHANT) as i32);
    let rifle = world.give(object(f::R_MERCHANT), f::RIFLE);
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.stopped, vec![object(f::R_GUARD)]);
    assert!(world.party.contains(&object(f::R_GUARD)));
    assert!(
        !world.party.contains(&object(f::R_MERCHANT)),
        "added, then removed"
    );
    // The rifle it carries is wielded; the guard is given armour and wears it.
    assert_eq!(world.objects[&object(f::R_MERCHANT)].slots[1], rifle);
    let worn = world.objects[&object(f::R_GUARD)].slots[0];
    assert_ne!(worn, 0);
    assert_eq!(world.objects[&worn].pid, pid(f::ARMOR) as i32);
}

#[test]
fn remove_all_typed_items_moves_every_item_of_the_type_by_prototype() {
    // No inventory walk (`inven_cmds` is in the sfall overlap): every
    // weapon base the layer has a prototype for is checked by PID, and each
    // carried stack moves to the target; other types stay.
    let built = build(
        "if RtResult == 0\n\
         set RtResult to 1\n\
         RemoveAllTypedItems RtGuardRef 1 0 40\n\
         endif\n",
    );
    assert!(
        !built
            .fallbacks()
            .iter()
            .any(|r| r.contains("RemoveAllTypedItems")),
        "{:?}",
        built.fallbacks()
    );
    let (mut world, mut merchant) = built.run_merchant();
    world
        .exports
        .insert(b"r2".to_vec(), object(f::R_GUARD) as i32);
    let me = object(f::R_MERCHANT);
    world.give(me, f::RIFLE);
    world.give(me, f::MISC);
    world.give(me, f::PISTOL);
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[built.result(1)], 1, "the program ran");
    assert_eq!(world.carried(me), vec![pid(f::MISC) as i32]);
    let mut moved = world.carried(object(f::R_GUARD));
    moved.sort_unstable();
    let mut weapons = vec![pid(f::RIFLE) as i32, pid(f::PISTOL) as i32];
    weapons.sort_unstable();
    assert_eq!(moved, weapons);
    // The check by PID grows with the item table, so it is one procedure
    // per type in the program, however many calls name the type.
    let twice = build(
        "if RtResult == 0\n\
         set RtResult to 1\n\
         RemoveAllTypedItems RtGuardRef 1 0 40\n\
         RtGuardRef.RemoveAllTypedItems player 1 0 40\n\
         endif\n",
    );
    let asm = twice.asm(twice.program("critter", f::MERCHANT));
    let checks = |text: &str| text.matches("obj_is_carrying_obj_pid").count();
    assert_eq!(asm.matches(".procedure rti_40\n").count(), 1, "{asm}");
    assert_eq!(
        checks(asm),
        checks(built.asm(built.program("critter", f::MERCHANT)))
    );
    let (mut world, mut merchant) = twice.run_merchant();
    world
        .exports
        .insert(b"r2".to_vec(), object(f::R_GUARD) as i32);
    world.give(me, f::RIFLE);
    world.give(me, f::MISC);
    twice.tick(&mut world, &mut merchant);
    assert_eq!(world.carried(me), vec![pid(f::MISC) as i32]);
    assert!(world.carried(object(f::R_GUARD)).is_empty(), "passed on");
    assert_eq!(world.carried(DUDE), vec![pid(f::RIFLE) as i32]);
    // A form type no Fallout 2 subtype holds: a reported fallback.
    let other = build("RemoveAllTypedItems RtGuardRef 1 0 33\n");
    assert!(other.fallbacks().iter().any(|r| r.contains("form type 33")));
}

#[test]
fn in_same_cell_services_exists_and_body_conditions_read() {
    let built = build(
        "set RtResult to GetInSameCell RtGuardRef\n\
         set RtResult2 to player.GetActorValue LeftMobilityCondition\n\
         set s to GetOffersServicesNow\n",
    );
    let (mut world, mut merchant) = built.run_merchant();
    world
        .exports
        .insert(b"r2".to_vec(), object(f::R_GUARD) as i32);
    built.tick(&mut world, &mut merchant);
    assert_eq!(
        world.globals[built.result(1)],
        1,
        "both here, one elevation"
    );
    assert_eq!(world.globals[built.result(2)], 100);
    world.objects.get_mut(&DUDE).unwrap().damage = 0x04;
    world
        .objects
        .get_mut(&object(f::R_GUARD))
        .unwrap()
        .elevation = 1;
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[built.result(1)], 0);
    assert_eq!(world.globals[built.result(2)], 0, "left leg crippled");
    assert!(
        built
            .fallbacks()
            .iter()
            .any(|r| r.contains("GetOffersServicesNow on the speaker"))
    );
}

#[test]
fn unconscious_and_exists_read() {
    let built = build(
        "SetUnconscious 1\n\
         set RtResult to GetUnconscious\n\
         set RtResult2 to Exists RtGuardRef\n",
    );
    let (mut world, mut merchant) = built.run_merchant();
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[built.result(1)], 1);
    assert_eq!(world.globals[built.result(2)], 1);
}

#[test]
fn limbs_damage_unequip_and_aliases_run() {
    let built = build(
        "if RtResult2 == 0\n\
         set RtResult2 to 1\n\
         player.SetActorValue LeftMobilityCondition 0\n\
         player.DamageActorValue RightAttackCondition 100\n\
         DamageActorValue Health 10\n\
         player.AddItemHealthPercent RtMisc 2 0.5\n\
         UnequipItem RtArmor\n\
         UnequipItem RtRifle\n\
         endif\n\
         set RtResult to player.GetActorValue LeftMobilityCondition\n\
         set s to GetQR RtQuest\n",
    );
    let (mut world, mut merchant) = built.run_merchant();
    let me = object(f::R_MERCHANT);
    world.equip(me, 0, f::ARMOR);
    world.equip(me, 1, f::RIFLE);
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.objects[&DUDE].damage, 0x04 | 0x20);
    assert_eq!(
        world.globals[built.result(1)],
        0,
        "the left leg reads crippled"
    );
    assert_eq!(
        world.calls_of("critter_heal"),
        vec![vec![me as i32, -10]],
        "no hit, so no `critter_damage`"
    );
    assert_eq!(world.calls_of("add_mult_objs_to_inven").len(), 1);
    assert_eq!(
        world.objects[&me].slots,
        [0, 0, 0],
        "armour off, rifle away"
    );
    // A restore of a condition heals that limb.
    let heal = build("player.RestoreActorValue LeftMobilityCondition 100\n");
    let (mut world, mut merchant) = heal.run_merchant();
    heal.tick(&mut world, &mut merchant);
    assert_eq!(
        world.calls_of("mod_critter_heal_injury").last(),
        Some(&vec![DUDE as i32, 0x04])
    );
}

/// Two placements of one scripted activator, both hidden at first, whose
/// script shows itself: each switches its own group, found by where it
/// stands, so the state holds past the map's next update.
#[test]
fn an_activator_with_two_placements_shows_and_reads_itself() {
    use transpile::ir::{BaseFiles, PlacedKind, PlacedObject, SimConfig};
    use transpile::source::{SourceBase, SourceBody, SourceName, SourceRef, SourceScript};
    const POST: u32 = 0x8A0;
    const POST_SCRIPT: u32 = 0x8A1;
    const POSTS: [(u32, u32, u32); 2] = [(0xC30, 140, 20_130), (0xC31, 141, 20_340)];
    let (mut source, mut slice) = rt_support::source("set s to 0\n");
    for (form, sig, name) in [
        (POST, "ACTI", "RtPost"),
        (POST_SCRIPT, "SCPT", "RtPostScript"),
        (POSTS[0].0, "REFR", "RtPostRef1"),
        (POSTS[1].0, "REFR", "RtPostRef2"),
    ] {
        source.names.push(SourceName {
            form: key(form),
            sig: sig.to_owned(),
            editor_id: name.to_owned(),
        });
    }
    source.names.sort();
    source.bases.insert(
        key(POST),
        SourceBase {
            sig: "ACTI".to_owned(),
            editor_id: Some("RtPost".to_owned()),
            script: Some(key(POST_SCRIPT)),
        },
    );
    source.base_scripts.insert(key(POST), key(POST_SCRIPT));
    source.scripts.insert(
        key(POST_SCRIPT),
        SourceScript {
            editor_id: Some("RtPostScript".to_owned()),
            script_type: 0,
            body: SourceBody {
                source: "scn RtPostScript\r\n\r\nbegin GameMode\r\n\tif GetDisabled\r\n\t\tset RtResult to 7\r\n\t\tenable\r\n\telse\r\n\t\tset RtResult to 3\r\n\tendif\r\nend\r\n"
                    .to_owned(),
                vars: Vec::new(),
                references: Vec::new(),
            },
        },
    );
    for (reference, object_id, hex) in POSTS {
        source.refs.insert(
            key(reference),
            SourceRef {
                sig: "REFR".to_owned(),
                editor_id: None,
                base: Some(key(POST)),
                linked_ref: None,
                enable_parent: None,
                initially_disabled: true,
                persistent: true,
                lock: None,
                cell: None,
                grid_cell: None,
            },
        );
        source.ref_bases.insert(key(reference), key(POST));
        slice.placement.objects.push(PlacedObject {
            map: rt_support::MAP.to_owned(),
            map_number: 1,
            elevation: 0,
            hex,
            kind: PlacedKind::Scenery,
            object_id: Some(object_id),
            pid: Some(0x0200_0021),
            reference: Some(key(reference)),
            base: Some(key(POST)),
            hidden: true,
            ..PlacedObject::default()
        });
    }
    let mut facts = rt_support::facts(&slice);
    facts
        .base_scripts
        .insert(key(POST), SimId::of(SimKind::Script, &key(POST_SCRIPT)));
    let module =
        transpile::build_module(&source, &slice, &SimConfig::default()).expect("the world builds");
    let out = transpile::lower_layer(
        &module,
        &facts,
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .expect("the world lowers");
    let built = rt_support::Built { module, out };
    let post = built
        .out
        .plan
        .programs
        .iter()
        .find(|p| p.owner.contains("RtPost") || p.owner == key(POST).to_string())
        .unwrap_or_else(|| panic!("no program: {:?}", built.out.plan.programs));
    let bytes = built.bytes(post).to_vec();
    rt_support::assert_program_ok(&post.stem, &bytes);
    let (mut world, _merchant) = built.run_merchant();
    for (_, object_id, hex) in POSTS {
        world.objects.insert(
            object_id,
            rt_support::Obj {
                hex: hex as i32,
                ..rt_support::Obj::default()
            },
        );
    }
    let group = |i: usize| built.global(&SimId::of(SimKind::Group, &key(POSTS[i].0)));
    world.globals[group(0)] = 0;
    world.globals[group(1)] = 0;
    // The post's own locals, not those of the merchant run before.
    world.locals = vec![0; post.local_vars as usize];
    world.self_obj = POSTS[1].1;
    world.fixed_param = 1;
    let mut program = rt_support::Instance::load(&post.stem, &bytes, &mut world);
    program.call(&mut world, "timed_event_p_proc");
    assert_eq!(
        (world.globals[group(0)], world.globals[group(1)]),
        (0, 1),
        "only the second one's own state: {}",
        built.asm(post)
    );
    assert_eq!(world.globals[built.result(1)], 7, "it read itself disabled");
    program.call(&mut world, "timed_event_p_proc");
    assert_eq!(world.globals[built.result(1)], 3, "and then enabled");
}

#[test]
fn a_talk_condition_on_the_players_health_counts_the_unanswered_as_lightly_hurt() {
    use transpile::source::SourceCondition;
    let plan_asm = |condition: bool| {
        let built = build_with("set RtResult to 0\n", |s, f| {
            with_dialogue("")(s, f);
            if condition {
                s.infos
                    .get_mut(&key(0x871))
                    .unwrap()
                    .conditions
                    .push(SourceCondition::literal(431, "<", 1.0).on(1, None));
            }
        });
        built.asm(built.program("critter", f::MERCHANT)).to_string()
    };
    assert!(
        plan_asm(true).contains("0.9"),
        "lightly hurt, 0.9, in a talk"
    );
    assert!(!plan_asm(false).contains("0.9"), "nowhere else");
}

/// The player's own bed (contracts 14.160): no word opens the engine's rest
/// page, so the bed asks by a reader of its own. The time passes, a sleep
/// of an hour or more makes the sleeper whole; a fight or "not now" changes
/// nothing.
#[test]
fn the_players_own_bed_asks_and_lets_the_night_pass() {
    let built = chair_layer(true);
    let bed = (built.out.plan.programs.iter())
        .find(|p| p.owner.contains("RtChair") || p.owner == key(CHAIR).to_string())
        .expect("the bed's program");
    let bytes = built.bytes(bed).to_vec();
    rt_support::assert_program_ok(&bed.stem, &bytes);
    let sleep = |answer: i32, hurt: i32, rate: i32, hour: i32, combat: bool| {
        let (mut world, _) = built.run_merchant();
        world
            .objects
            .insert(CHAIR_OBJECT, rt_support::Obj::default());
        world.objects.get_mut(&DUDE).unwrap().damage = 0x44;
        world.hp_max.insert(DUDE, 40);
        world.hp_now.insert(DUDE, 40 - hurt);
        world.stats.insert(14, rate);
        world.hour = Some(hour);
        world.combat = combat;
        world.self_obj = CHAIR_OBJECT;
        world.source_obj = DUDE;
        world.reader_results.push_back(answer);
        world.calls.clear();
        let mut program = rt_support::Instance::load(&bed.stem, &bytes, &mut world);
        program.call(&mut world, "use_p_proc");
        world
    };
    let ticks = |world: &rt_support::World| {
        let calls = world.calls_of("game_time_advance");
        calls.iter().map(|c| c[0]).collect::<Vec<_>>()
    };
    let hour = 36_000;
    // Until healed: three hours for each healing rate missing, one at
    // least, a day at most.
    for (hurt, rate, hours) in [(10, 2, 15), (0, 2, 1), (39, 1, 24), (4, 0, 12)] {
        let world = sleep(1, hurt, rate, 1200, false);
        assert_eq!(ticks(&world), [hours * hour], "{hurt} missing at {rate}");
        assert_eq!(world.calls_of("critter_heal"), [vec![DUDE as i32, 40]]);
        assert_eq!(world.objects[&DUDE].damage, 0, "the limbs are whole");
        assert_eq!(world.calls_of("gfade_out").len(), 1);
        assert_eq!(world.calls_of("gfade_in").len(), 1);
    }
    // Until morning, 06:00; less than an hour is no sleep.
    for (now, minutes) in [(1200, 18 * 60), (600, 24 * 60), (15, 345), (2359, 361)] {
        let world = sleep(2, 10, 1, now, false);
        assert_eq!(ticks(&world), [minutes * 600], "from {now}");
        assert_eq!(world.objects[&DUDE].damage, 0);
    }
    let nap = sleep(2, 10, 1, 530, false);
    assert_eq!(ticks(&nap), [30 * 600]);
    assert!(nap.calls_of("critter_heal").is_empty());
    assert_eq!(nap.objects[&DUDE].damage, 0x44);
    // Not now, and the reader that cannot open: nothing happens.
    for answer in [0, -1] {
        let world = sleep(answer, 10, 1, 1200, false);
        assert!(ticks(&world).is_empty());
        assert!(world.calls_of("gfade_out").is_empty());
        assert_eq!(world.objects[&DUDE].damage, 0x44);
    }
    // A fight: the bed does not even ask.
    let world = sleep(1, 10, 1, 1200, true);
    assert!(world.readers_opened.is_empty() && ticks(&world).is_empty());
    assert!(world.displayed.iter().any(|t| t.contains("during a fight")));
    // A chair that is no bed has no such procedure.
    let chair = chair_layer(false);
    assert!((chair.out.plan.readers.iter()).all(|r| r.what != transpile::lowered::ReaderWhat::Bed));
}
