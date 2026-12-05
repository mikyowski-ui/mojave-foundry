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
    let merchant_row = built.program("critter", f::MERCHANT).row as i32;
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

#[test]
fn a_seat_s_default_action_seats_the_player_and_get_sitting_reads_it() {
    use transpile::ir::{BaseFiles, PlacedKind, PlacedObject, SimConfig};
    use transpile::source::{SourceBase, SourceBody, SourceName, SourceRef, SourceScript};
    const CHAIR: u32 = 0x880;
    const CHAIR_SCRIPT: u32 = 0x881;
    const R_CHAIR: u32 = 0xC10;
    const CHAIR_OBJECT: u32 = 110;
    // The merchant reads the player's sitting state; a chair whose
    // `OnActivate` block lets its default action run.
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
    let module =
        transpile::build_module(&source, &slice, &SimConfig::default()).expect("the world builds");
    assert!(module.furniture.contains(&key(R_CHAIR)));
    let out = transpile::lower_layer(
        &module,
        &facts,
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .expect("the world lowers");
    let built = rt_support::Built { module, out };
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
fn remove_all_typed_items_is_a_reported_fallback_that_moves_nothing() {
    // Its inventory walk needs `inven_cmds`, which the engine's sfall mode
    // cannot reach (the overlap `0x8156..=0x8183`): dropped and counted, and
    // the program around it still runs.
    let built = build(
        "if RtResult == 0\n\
         set RtResult to 1\n\
         RemoveAllTypedItems RtGuardRef 1 0 40\n\
         endif\n",
    );
    assert!(
        built
            .fallbacks()
            .iter()
            .any(|r| r.contains("RemoveAllTypedItems needs an inventory walk")),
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
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[built.result(1)], 1, "the program ran");
    assert_eq!(
        world.carried(me),
        vec![pid(f::RIFLE) as i32, pid(f::MISC) as i32]
    );
    assert!(world.carried(object(f::R_GUARD)).is_empty());
    // A form type no Fallout 2 subtype holds: its own reported fallback.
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
        world.calls_of("critter_damage"),
        vec![vec![me as i32, 10, 0]]
    );
    assert_eq!(world.calls_of("add_mult_objs_to_inven").len(), 1);
    assert_eq!(
        world.objects[&me].slots,
        [0, 0, 0],
        "armour off, rifle away"
    );
    // A raise of a condition is a reported fallback: no word heals a limb.
    let heal = build("player.RestoreActorValue LeftMobilityCondition 100\n");
    assert!(
        heal.fallbacks()
            .iter()
            .any(|r| r.contains("heals a crippled limb"))
    );
}
