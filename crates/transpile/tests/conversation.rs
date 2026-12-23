//! Scripted conversations (`transpile::conversation`): dialogue packages
//! with another actor and with the player, and `StartConversation`,
//! lowered and run in the engine's VM with the runtime test host.
//!
//! The merchant's topic `RtConvTopic` has three lines: the merchant's
//! opening (step 0), the guard's answer (step 1) and the merchant's
//! goodbye (step 2). Each begin script appends its number to `RtResult2`
//! and steps `RtResult` (the goodbye back to 0), so the order and the count
//! of the lines said show in one number. Everything is invented.

mod rt_support;

use rt_support::{Built, DUDE, World, f, key, object};
use transpile::ir::{BaseFiles, SimConfig};
use transpile::source::{
    SimSource, SourceBody, SourceCondition, SourceInfo, SourceLocation, SourceName, SourcePackage,
    SourceResponse, SourceTarget, SourceTopic,
};

const TOPIC: u32 = 0x8A0;
const PACKAGE: u32 = 0x8A8;

fn name(source: &mut SimSource, form: u32, sig: &str, editor_id: &str) {
    source.names.push(SourceName {
        form: key(form),
        sig: sig.to_owned(),
        editor_id: editor_id.to_owned(),
    });
    source.names.sort();
}

/// GetIsID of `base`, run on the subject (0) or the target (1).
fn is_id(base: u32, run_on: u32) -> SourceCondition {
    SourceCondition::literal(72, "==", 1.0)
        .with_form(key(base))
        .on(run_on, None)
}

/// `RtResult` compared with `value`.
fn step_is(value: f64) -> SourceCondition {
    SourceCondition::literal(74, "==", value).with_form(key(f::RESULT))
}

fn line(n: u32, speaker: u32, other: u32, after: Option<f64>, goodbye: bool) -> (u32, SourceInfo) {
    let mut conditions = vec![is_id(speaker, 0), is_id(other, 1)];
    conditions.extend(after.map(step_is));
    let info = SourceInfo {
        topic: key(TOPIC),
        quest: Some(key(f::QUEST)),
        order: (0, u64::from(n)),
        info_type: 0,
        flags: u16::from(goodbye),
        speaker: None,
        prompt: None,
        responses: vec![SourceResponse {
            number: 1,
            emotion_type: 0,
            emotion_value: 0,
            text: format!("Line {n}."),
        }],
        conditions,
        choices: if goodbye {
            Vec::new()
        } else {
            vec![key(TOPIC)]
        },
        link_from: Vec::new(),
        add_topics: Vec::new(),
        begin: Some(SourceBody {
            // The goodbye sets the step back to 0, where the opening line
            // passes again: a second run would show.
            source: if goodbye {
                format!("set RtResult to 0\nset RtResult2 to RtResult2 * 10 + {n}\n")
            } else {
                format!("set RtResult to RtResult + 1\nset RtResult2 to RtResult2 * 10 + {n}\n")
            },
            vars: Vec::new(),
            references: Vec::new(),
        }),
        end: None,
        challenge: None,
        label: None,
        knam: None,
        knam_sig: None,
        follow_up: Vec::new(),
    };
    (0x8A1 + n, info)
}

/// The topic and its three lines.
fn conversation_topic(source: &mut SimSource) {
    if let Some(q) = source.quests.get_mut(&key(f::QUEST)) {
        q.flags = 1;
    }
    name(source, TOPIC, "DIAL", "RtConvTopic");
    source.topics.insert(
        key(TOPIC),
        SourceTopic {
            editor_id: Some("RtConvTopic".to_owned()),
            name: None,
            topic_type: 0,
            flags: 0,
            priority: 50.0,
        },
    );
    for (form, info) in [
        line(1, f::MERCHANT, f::GUARD, Some(0.0), false),
        line(2, f::GUARD, f::MERCHANT, Some(1.0), false),
        line(3, f::MERCHANT, f::GUARD, Some(2.0), true),
    ] {
        source.infos.insert(key(form), info);
    }
}

/// The merchant's one package: a dialogue package (type 15) with
/// `target`, on the topic when `topic`.
fn dialogue_package(source: &mut SimSource, target: transpile::ir::FormKey, topic: bool) {
    name(source, PACKAGE, "PACK", "RtTalkPackage");
    source.packages.insert(
        key(PACKAGE),
        SourcePackage {
            editor_id: Some("RtTalkPackage".to_owned()),
            package_type: 15,
            flags: 0,
            behaviour_flags: 0,
            type_flags: 0,
            schedule: None,
            location: None,
            target: Some(SourceTarget {
                target_type: 0,
                form: Some(target),
                value: 0,
                count: 0,
            }),
            conditions: Vec::new(),
            events: Vec::new(),
            topic: topic.then(|| key(TOPIC)),
            patrol_repeats: None,
        },
    );
    if let Some(a) = source.actors.get_mut(&key(f::MERCHANT)) {
        a.packages = vec![key(PACKAGE)];
    }
}

fn build(merchant_game_mode: &str, edit: impl FnOnce(&mut SimSource)) -> Built {
    let (mut source, slice) = rt_support::source(merchant_game_mode);
    edit(&mut source);
    let facts = rt_support::facts(&slice);
    let module =
        transpile::build_module(&source, &slice, &SimConfig::default()).expect("the world builds");
    let out = transpile::lower_layer(
        &module,
        &facts,
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .expect("the world lowers");
    for (path, bytes) in &out.lowered.files {
        if path.ends_with(".int") {
            rt_support::assert_program_ok(path, bytes);
        }
    }
    Built { module, out }
}

/// The guard's slot holds its object, as its map's or its own program
/// stores it on map entry (the slot's name is the one the merchant's
/// conversation reads).
fn place_guard(built: &Built, world: &mut World) {
    let asm = built.asm(built.program("critter", f::MERCHANT));
    let body = &asm[asm.find("\ncv_1:").expect("cv_1")..];
    let slot = body
        .lines()
        .find_map(|l| l.trim().strip_prefix("push.n "))
        .expect("the target's slot");
    world
        .exports
        .insert(slot.as_bytes().to_vec(), object(f::R_GUARD) as i32);
}

fn ticks(built: &Built, world: &mut World, merchant: &mut rt_support::Instance, n: usize) {
    for _ in 0..n {
        built.tick(world, merchant);
    }
}

#[test]
fn a_conversation_with_another_actor_says_its_lines_in_turn_once() {
    let built = build("set s to 0\n", |s| {
        conversation_topic(s);
        dialogue_package(s, key(f::R_GUARD), true);
    });
    let list = &built.module.conversations[&key(f::MERCHANT)];
    assert_eq!(list.len(), 1);
    assert_eq!(
        list[0].beats.len(),
        2,
        "the merchant's turn and the guard's"
    );
    let (mut world, mut merchant) = built.run_merchant();
    place_guard(&built, &mut world);
    ticks(&built, &mut world, &mut merchant, 8);
    // The merchant walked to the guard (four hexes off), then the three
    // lines: merchant, guard, merchant; each begin script once, in order.
    assert!(!world.moves.is_empty(), "the approach");
    assert_eq!(world.globals[built.result(2)], 123);
    assert_eq!(world.globals[built.result(1)], 0);
    let (m, g) = (object(f::R_MERCHANT), object(f::R_GUARD));
    assert_eq!(world.floats, vec![m, g, m]);
    // It is over: more ticks say nothing again, though the opening line
    // passes again.
    ticks(&built, &mut world, &mut merchant, 8);
    assert_eq!(world.globals[built.result(2)], 123);
    assert_eq!(world.floats.len(), 3);
}

#[test]
fn a_conversation_never_runs_across_maps() {
    let built = build("set s to 0\n", |s| {
        conversation_topic(s);
        dialogue_package(s, key(f::R_GUARD), true);
    });
    let (mut world, mut merchant) = built.run_merchant();
    place_guard(&built, &mut world);
    // Another map is loaded: the guard's slot reads none there.
    world.map_index = 2;
    ticks(&built, &mut world, &mut merchant, 8);
    assert_eq!(world.globals[built.result(2)], 0);
    assert!(world.floats.is_empty());
    assert!(world.moves.is_empty());
}

#[test]
fn a_force_greet_walks_to_the_player_and_opens_the_dialogue_once() {
    let player = transpile::ir::FormKey::new(rt_support::PLUGIN, 0x14);
    let built = build("set s to 0\n", |s| {
        conversation_topic(s);
        dialogue_package(s, player, false);
    });
    let (mut world, mut merchant) = built.run_merchant();
    world.objects.get_mut(&DUDE).unwrap().hex = 20_110;
    // In combat: nothing.
    world.combat = true;
    ticks(&built, &mut world, &mut merchant, 4);
    assert!(world.dialogue_requests.is_empty());
    // Out of combat: the walk, then one request, never again.
    world.combat = false;
    ticks(&built, &mut world, &mut merchant, 8);
    assert!(world.moves.iter().any(|(_, hex)| *hex == 20_110));
    assert_eq!(world.dialogue_requests, vec![object(f::R_MERCHANT)]);
    // On another elevation the speaker does not greet (a force-greet on
    // a topic this time: its pick opens the dialogue).
    let built = build("set s to 0\n", |s| {
        conversation_topic(s);
        dialogue_package(
            s,
            transpile::ir::FormKey::new(rt_support::PLUGIN, 0x14),
            true,
        );
    });
    let talk = built.asm(built.program("critter", f::MERCHANT));
    assert!(
        talk.contains("d_fg"),
        "talk_p_proc reads the force-greet topic"
    );
    let (mut world, mut merchant) = built.run_merchant();
    world.objects.get_mut(&DUDE).unwrap().elevation = 1;
    ticks(&built, &mut world, &mut merchant, 8);
    assert!(world.dialogue_requests.is_empty());
}

#[test]
fn a_force_greet_with_a_location_goes_there_before_it_greets() {
    // The package's location is the guard (four hexes off): the merchant
    // walks there first, and greets the player standing beside it there.
    let player = transpile::ir::FormKey::new(rt_support::PLUGIN, 0x14);
    let built = build("set s to 0\n", |s| {
        conversation_topic(s);
        dialogue_package(s, player, false);
        if let Some(p) = s.packages.get_mut(&key(PACKAGE)) {
            p.location = Some(SourceLocation {
                location_type: 0,
                form: Some(key(f::R_GUARD)),
                value: 0,
                radius: 0,
            });
        }
    });
    let (mut world, mut merchant) = built.run_merchant();
    // The guard's slot holds its object (the name `pk_tick` reads).
    let asm = built.asm(built.program("critter", f::MERCHANT));
    let body = &asm[asm.find("\npk_tick:").expect("pk_tick")..];
    let slot = body
        .lines()
        .find_map(|l| l.trim().strip_prefix("push.n "))
        .expect("the location's slot");
    world
        .exports
        .insert(slot.as_bytes().to_vec(), object(f::R_GUARD) as i32);
    world.objects.get_mut(&DUDE).unwrap().hex = 20_105;
    ticks(&built, &mut world, &mut merchant, 8);
    let merchant_obj = object(f::R_MERCHANT);
    let walks: Vec<i32> = world
        .moves
        .iter()
        .filter(|(o, _)| *o == merchant_obj)
        .map(|(_, h)| *h)
        .collect();
    assert_eq!(walks.first(), Some(&20_104), "to the location first");
    assert!(!walks.contains(&20_105), "not on to the player");
    assert_eq!(world.dialogue_requests, vec![merchant_obj]);
}

#[test]
fn at_its_location_a_force_greet_waits_for_the_player_to_come_near() {
    // The location is the guard again; the player stands far off (25 rows
    // down): the merchant goes to the guard and waits there, greeting
    // nobody, until the player comes within talk range.
    let player = transpile::ir::FormKey::new(rt_support::PLUGIN, 0x14);
    let built = build("set s to 0\n", |s| {
        conversation_topic(s);
        dialogue_package(s, player, false);
        if let Some(p) = s.packages.get_mut(&key(PACKAGE)) {
            p.location = Some(SourceLocation {
                location_type: 0,
                form: Some(key(f::R_GUARD)),
                value: 0,
                radius: 0,
            });
        }
    });
    let (mut world, mut merchant) = built.run_merchant();
    let asm = built.asm(built.program("critter", f::MERCHANT));
    let body = &asm[asm.find("\npk_tick:").expect("pk_tick")..];
    let slot = body
        .lines()
        .find_map(|l| l.trim().strip_prefix("push.n "))
        .expect("the location's slot");
    world
        .exports
        .insert(slot.as_bytes().to_vec(), object(f::R_GUARD) as i32);
    world.objects.get_mut(&DUDE).unwrap().hex = 25_110;
    ticks(&built, &mut world, &mut merchant, 8);
    let merchant_obj = object(f::R_MERCHANT);
    let walks = |world: &World| -> Vec<i32> {
        world
            .moves
            .iter()
            .filter(|(o, _)| *o == merchant_obj)
            .map(|(_, h)| *h)
            .collect()
    };
    assert_eq!(walks(&world).first(), Some(&20_104), "to the location");
    assert!(!walks(&world).contains(&25_110), "not to the far player");
    assert!(world.dialogue_requests.is_empty(), "no greeting from afar");
    // Within talk range, but not beside it: still waiting.
    world.objects.get_mut(&DUDE).unwrap().hex = 20_110;
    ticks(&built, &mut world, &mut merchant, 8);
    assert!(world.dialogue_requests.is_empty(), "not yet beside it");
    // The player comes up beside it: the greeting starts.
    world.objects.get_mut(&DUDE).unwrap().hex = 20_105;
    ticks(&built, &mut world, &mut merchant, 8);
    assert_eq!(world.dialogue_requests, vec![merchant_obj]);
}

#[test]
fn a_player_who_walks_up_to_a_waiting_force_greet_and_talks_is_greeted_once() {
    // The player arrives beside the merchant at the guard and talks before
    // the greeting's dwell is over: that talk is the greeting, and no
    // second dialogue is requested.
    let player = transpile::ir::FormKey::new(rt_support::PLUGIN, 0x14);
    let built = build("set s to 0\n", |s| {
        conversation_topic(s);
        dialogue_package(s, player, true);
        if let Some(p) = s.packages.get_mut(&key(PACKAGE)) {
            p.location = Some(SourceLocation {
                location_type: 0,
                form: Some(key(f::R_GUARD)),
                value: 0,
                radius: 0,
            });
        }
    });
    let (mut world, mut merchant) = built.run_merchant();
    let asm = built.asm(built.program("critter", f::MERCHANT));
    let body = &asm[asm.find("\npk_tick:").expect("pk_tick")..];
    let slot = body
        .lines()
        .find_map(|l| l.trim().strip_prefix("push.n "))
        .expect("the location's slot");
    world
        .exports
        .insert(slot.as_bytes().to_vec(), object(f::R_GUARD) as i32);
    world.objects.get_mut(&DUDE).unwrap().hex = 25_110;
    ticks(&built, &mut world, &mut merchant, 8);
    // Arrives beside it: one tick (the dwell starts), then the talk.
    world.objects.get_mut(&DUDE).unwrap().hex = 20_105;
    ticks(&built, &mut world, &mut merchant, 1);
    assert!(world.dialogue_requests.is_empty(), "the dwell is not over");
    merchant.call(&mut world, "talk_p_proc");
    ticks(&built, &mut world, &mut merchant, 8);
    assert!(
        world.dialogue_requests.is_empty(),
        "no second dialogue after the player's own talk"
    );
}

#[test]
fn a_force_greet_waiting_at_its_location_is_answered_by_the_players_own_talk() {
    // As above, but the player walks up and talks first, while the
    // merchant waits at the guard: that talk is the force-greet's
    // dialogue, and none opens afterwards.
    let player = transpile::ir::FormKey::new(rt_support::PLUGIN, 0x14);
    let built = build("set s to 0\n", |s| {
        conversation_topic(s);
        dialogue_package(s, player, true);
        if let Some(p) = s.packages.get_mut(&key(PACKAGE)) {
            p.location = Some(SourceLocation {
                location_type: 0,
                form: Some(key(f::R_GUARD)),
                value: 0,
                radius: 0,
            });
        }
    });
    let (mut world, mut merchant) = built.run_merchant();
    let asm = built.asm(built.program("critter", f::MERCHANT));
    let body = &asm[asm.find("\npk_tick:").expect("pk_tick")..];
    let slot = body
        .lines()
        .find_map(|l| l.trim().strip_prefix("push.n "))
        .expect("the location's slot");
    world
        .exports
        .insert(slot.as_bytes().to_vec(), object(f::R_GUARD) as i32);
    world.objects.get_mut(&DUDE).unwrap().hex = 25_110;
    ticks(&built, &mut world, &mut merchant, 8);
    assert!(world.dialogue_requests.is_empty(), "waiting at the guard");
    merchant.call(&mut world, "talk_p_proc");
    world.objects.get_mut(&DUDE).unwrap().hex = 20_110;
    ticks(&built, &mut world, &mut merchant, 8);
    assert!(
        world.dialogue_requests.is_empty(),
        "no second dialogue after the player's own talk"
    );
}

#[test]
fn a_force_greet_completes_with_its_end_event_also_when_the_player_talks_first() {
    // The package's End event sets `RtResult` to 7: the source ends a
    // dialogue package once its dialogue with the player happened.
    let player = transpile::ir::FormKey::new(rt_support::PLUGIN, 0x14);
    let with_end = |s: &mut SimSource| {
        conversation_topic(s);
        dialogue_package(s, player.clone(), true);
        if let Some(pk) = s.packages.get_mut(&key(PACKAGE)) {
            pk.events = vec![(
                transpile::ir::PackageEvent::End,
                Some(SourceBody {
                    source: "set RtResult to 7\n".to_owned(),
                    vars: Vec::new(),
                    references: Vec::new(),
                }),
            )];
        }
    };
    // The force-greet opens its dialogue: its End runs, once.
    let built = build("set s to 0\n", with_end);
    let (mut world, mut merchant) = built.run_merchant();
    world.objects.get_mut(&DUDE).unwrap().hex = 20_110;
    ticks(&built, &mut world, &mut merchant, 8);
    assert_eq!(world.dialogue_requests, vec![object(f::R_MERCHANT)]);
    assert_eq!(world.globals[built.result(1)], 7, "End ran on completion");
    world.globals[built.result(1)] = 0;
    ticks(&built, &mut world, &mut merchant, 8);
    assert_eq!(world.globals[built.result(1)], 0, "End runs once");
    // The player talks first, while the force-greet waits: that talk is
    // its dialogue, so the End runs and no second dialogue opens.
    let built = build("set s to 0\n", with_end);
    let (mut world, mut merchant) = built.run_merchant();
    world.combat = true; // keeps the force-greet waiting
    ticks(&built, &mut world, &mut merchant, 2);
    assert!(world.dialogue_requests.is_empty());
    merchant.call(&mut world, "talk_p_proc");
    assert_eq!(world.globals[built.result(1)], 7, "the talk completed it");
    world.combat = false;
    world.objects.get_mut(&DUDE).unwrap().hex = 20_110;
    ticks(&built, &mut world, &mut merchant, 8);
    assert!(
        world.dialogue_requests.is_empty(),
        "no second dialogue after the player's own talk"
    );
}

#[test]
fn a_conversation_with_another_actor_completes_with_its_end_event() {
    // The package's End event sets `RtResult` to 7: the source ends a
    // dialogue package aimed at another actor once their conversation is
    // over (its End script often hands the next step to the listener).
    let built = build("set s to 0\n", |s| {
        conversation_topic(s);
        dialogue_package(s, key(f::R_GUARD), true);
        if let Some(pk) = s.packages.get_mut(&key(PACKAGE)) {
            pk.events = vec![(
                transpile::ir::PackageEvent::End,
                Some(SourceBody {
                    source: "set RtResult to 7\n".to_owned(),
                    vars: Vec::new(),
                    references: Vec::new(),
                }),
            )];
        }
    });
    let (mut world, mut merchant) = built.run_merchant();
    place_guard(&built, &mut world);
    ticks(&built, &mut world, &mut merchant, 8);
    assert_eq!(world.floats.len(), 3, "the three lines");
    assert_eq!(world.globals[built.result(1)], 7, "End ran on completion");
    world.globals[built.result(1)] = 0;
    ticks(&built, &mut world, &mut merchant, 8);
    assert_eq!(world.globals[built.result(1)], 0, "End runs once");
    assert_eq!(world.floats.len(), 3, "not said again");
}

/// The merchant's script with `block` (an `OnPackageDone` or
/// `OnPackageEnd` block for the talk package that sets `RtResult` to 7)
/// after its `GameMode`.
fn with_package_block(block: &str) -> String {
    format!("set s to 0\nend\nbegin {block} RtTalkPackage\nset RtResult to 7")
}

#[test]
fn an_on_package_done_block_runs_at_completion_and_never_at_a_switch() {
    // A conversation with another actor completes at its last line: the
    // actor's `OnPackageDone` block runs then, once, with no End event.
    let built = build(&with_package_block("OnPackageDone"), |s| {
        conversation_topic(s);
        dialogue_package(s, key(f::R_GUARD), true);
    });
    let (mut world, mut merchant) = built.run_merchant();
    place_guard(&built, &mut world);
    ticks(&built, &mut world, &mut merchant, 8);
    assert_eq!(world.floats.len(), 3, "the three lines");
    assert_eq!(world.globals[built.result(1)], 7, "done ran on completion");
    world.globals[built.result(1)] = 0;
    ticks(&built, &mut world, &mut merchant, 8);
    assert_eq!(world.globals[built.result(1)], 0, "done runs once");

    // A force-greet that waits (in combat) until its condition fails is
    // replaced, not done: `OnPackageEnd` runs at that switch, and
    // `OnPackageDone` does not.
    let player = transpile::ir::FormKey::new(rt_support::PLUGIN, 0x14);
    for (block, expected) in [("OnPackageEnd", 7), ("OnPackageDone", 0)] {
        let built = build(&with_package_block(block), |s| {
            conversation_topic(s);
            dialogue_package(s, player.clone(), true);
            if let Some(pk) = s.packages.get_mut(&key(PACKAGE)) {
                pk.conditions =
                    vec![SourceCondition::literal(74, "==", 0.0).with_form(key(f::RESULT2))];
            }
        });
        let (mut world, mut merchant) = built.run_merchant();
        world.combat = true;
        ticks(&built, &mut world, &mut merchant, 4);
        assert!(world.dialogue_requests.is_empty());
        world.globals[built.result(2)] = 1;
        ticks(&built, &mut world, &mut merchant, 8);
        assert!(world.dialogue_requests.is_empty(), "{block}: never greeted");
        assert_eq!(
            world.globals[built.result(1)],
            expected,
            "{block} at the switch away"
        );
    }
}

/// A second package for the merchant after the talk: a travel (type 6)
/// to the guard.
fn walk_package(source: &mut SimSource) {
    const WALK: u32 = 0x8A9;
    name(source, WALK, "PACK", "RtWalkPackage");
    source.packages.insert(
        key(WALK),
        SourcePackage {
            editor_id: Some("RtWalkPackage".to_owned()),
            package_type: 6,
            flags: 0,
            behaviour_flags: 0,
            type_flags: 0,
            schedule: None,
            location: Some(SourceLocation {
                location_type: 0,
                form: Some(key(f::R_GUARD)),
                value: 0,
                radius: 0,
            }),
            target: None,
            conditions: Vec::new(),
            events: Vec::new(),
            topic: None,
            patrol_repeats: None,
        },
    );
    if let Some(a) = source.actors.get_mut(&key(f::MERCHANT)) {
        a.packages.push(key(WALK));
    }
}

#[test]
fn a_once_per_day_package_gives_way_to_the_next_until_the_next_day() {
    // The talk package (no End event) is followed by a walk. With the
    // general flag "once per day" (0x400) the talk completes at its last
    // line, the walk takes over that day (the talk's change event sets
    // RtResult), and the next day the talk is selected again (the walk's
    // change event sets RtResult2). Without the flag the talk stays.
    let script = "set s to 0\nend\nbegin OnPackageChange RtTalkPackage\nset RtResult to 7\n\
                  end\nbegin OnPackageChange RtWalkPackage\nset RtResult2 to 8";
    for flags in [0, 0x400] {
        let built = build(script, |s| {
            conversation_topic(s);
            dialogue_package(s, key(f::R_GUARD), true);
            walk_package(s);
            if let Some(pk) = s.packages.get_mut(&key(PACKAGE)) {
                pk.flags = flags;
            }
        });
        let day = transpile::packages::once_a_day_global(&key(f::MERCHANT), 0);
        assert_eq!(built.has_global(&day), flags != 0, "the day global");
        let (mut world, mut merchant) = built.run_merchant();
        place_guard(&built, &mut world);
        ticks(&built, &mut world, &mut merchant, 12);
        assert_eq!(world.floats.len(), 3, "the three lines");
        if flags == 0 {
            assert_eq!(world.globals[built.result(1)], 0, "the talk stays");
            continue;
        }
        assert_eq!(world.globals[built.result(1)], 7, "the walk took over");
        assert_eq!(world.globals[built.global(&day)], 1, "done on day 0 (+1)");
        // Later the same day: still the walk.
        world.globals[built.result(1)] = 0;
        world.game_time += 3_000;
        ticks(&built, &mut world, &mut merchant, 4);
        assert_eq!(world.globals[built.result(1)], 0, "not again today");
        // The next day: the talk again (the walk's change event, then the
        // three lines once more), and it gives way again.
        world.game_time += 864_000;
        ticks(&built, &mut world, &mut merchant, 12);
        assert_eq!(world.globals[built.result(2)], 8123, "the talk is back");
        assert_eq!(world.floats.len(), 6);
        assert_eq!(world.globals[built.result(1)], 7);
        assert_eq!(world.globals[built.global(&day)], 2, "done on day 1 (+1)");
    }
}

#[test]
fn a_talking_activator_answers_as_the_actor_scripts_give_it() {
    // The merchant's talk package targets the marker, placed as scenery
    // (an intercom, say). The guard's lines need the guard on the target
    // side: only `RtMarkerRef.SetTalkingActivatorActor RtGuardRef` in a
    // script makes the marker answer as the guard.
    let marker = |script: &str| {
        let (mut source, mut slice) = rt_support::source(script);
        conversation_topic(&mut source);
        dialogue_package(&mut source, key(f::R_MARKER), true);
        slice.placement.objects.push(transpile::ir::PlacedObject {
            map: slice.name.clone(),
            map_number: 1,
            elevation: 0,
            hex: 20_106,
            object_id: Some(object(f::R_MARKER) - 100),
            reference: Some(key(f::R_MARKER)),
            ..transpile::ir::PlacedObject::default()
        });
        slice.placement.sort();
        transpile::build_module(&source, &slice, &SimConfig::default()).expect("the world builds")
    };
    // The identity terms of each line, as the build left them for the
    // runtime (none when they folded).
    let identity = |module: &transpile::ir::Module| -> Vec<bool> {
        let list = &module.conversations[&key(f::MERCHANT)];
        assert_eq!(list.len(), 1);
        assert_eq!(
            list[0].beats.len(),
            2,
            "the merchant's turn and the other's"
        );
        list[0]
            .beats
            .iter()
            .flat_map(|b| b.lines.iter())
            .map(|l| format!("{:?}", l.cond).contains("GetIsID"))
            .collect()
    };
    let voiced = marker("set s to 0\nRtMarkerRef.SetTalkingActivatorActor RtGuardRef\n");
    assert_eq!(
        identity(&voiced),
        [false, false, false],
        "folded as the guard"
    );
    // Without the call the marker is no actor: the lines keep their
    // identity test on it for the runtime, where it fails.
    let silent = marker("set s to 0\n");
    assert_eq!(identity(&silent), [true, true, true]);
}

#[test]
fn a_conversation_runs_to_its_end_when_its_first_line_ends_its_package() {
    // The package runs while nothing is said yet (`RtResult2` 0), and the
    // first line changes that (the source's dialogue packages are often
    // written so): the conversation still says all its lines, then its End
    // runs, once, at the end.
    let built = build("set s to 0\n", |s| {
        conversation_topic(s);
        dialogue_package(s, key(f::R_GUARD), true);
        if let Some(pk) = s.packages.get_mut(&key(PACKAGE)) {
            pk.conditions =
                vec![SourceCondition::literal(74, "==", 0.0).with_form(key(f::RESULT2))];
            pk.events = vec![(
                transpile::ir::PackageEvent::End,
                Some(SourceBody {
                    source: "set RtResult2 to RtResult2 * 10 + 9\n".to_owned(),
                    vars: Vec::new(),
                    references: Vec::new(),
                }),
            )];
        }
    });
    let (mut world, mut merchant) = built.run_merchant();
    place_guard(&built, &mut world);
    ticks(&built, &mut world, &mut merchant, 8);
    let (m, g) = (object(f::R_MERCHANT), object(f::R_GUARD));
    assert_eq!(world.floats[..3], [m, g, m], "the three lines");
    assert_eq!(
        world.globals[built.result(2)],
        1239,
        "in order, then End once"
    );
    ticks(&built, &mut world, &mut merchant, 8);
    assert_eq!(world.globals[built.result(2)], 1239, "not again");
    assert_eq!(world.floats.len(), 3);
}

#[test]
fn start_conversation_runs_the_conversation_through_the_mailbox() {
    let built = build(
        "if s == 0\nset s to 1\nStartConversation RtGuardRef RtConvTopic\nendif\n",
        conversation_topic,
    );
    let list = &built.module.conversations[&key(f::MERCHANT)];
    assert!(list[0].by_script);
    let (mut world, mut merchant) = built.run_merchant();
    place_guard(&built, &mut world);
    ticks(&built, &mut world, &mut merchant, 10);
    assert_eq!(world.globals[built.result(2)], 123);
    assert_eq!(world.floats.len(), 3);
}

#[test]
fn a_layer_with_no_conversation_gains_nothing() {
    let built = build("set s to 0\n", conversation_topic);
    assert!(built.module.conversations.is_empty());
    assert!(
        !built
            .module
            .globals
            .values()
            .any(|g| g.name.ends_with("_CONV"))
    );
    let plan = built.program("critter", f::MERCHANT);
    assert!(!plan.procedures.iter().any(|p| p.starts_with("cv_")));
}

/// A shared goodbye topic for the guard's answer: three goodbye lines the
/// merchant may say, in file order a generic quest's (priority 5, start
/// enabled), the scene's own (`RtQuest`, priority 50) and a quest's that
/// nothing ever starts (priority 90). Each begin script appends its number
/// (4, 5, 6) to `RtResult2`.
fn shared_goodbye(source: &mut SimSource) {
    const BYE: u32 = 0x8B8;
    const GENERIC: u32 = 0x8C0;
    const NEVER: u32 = 0x8C1;
    name(source, BYE, "DIAL", "RtBye");
    source.topics.insert(
        key(BYE),
        SourceTopic {
            editor_id: Some("RtBye".to_owned()),
            name: None,
            topic_type: 0,
            flags: 0,
            priority: 50.0,
        },
    );
    let scene = source.quests[&key(f::QUEST)].clone();
    for (form, editor_id, flags, priority) in
        [(GENERIC, "RtGeneric", 1, 5), (NEVER, "RtNever", 0, 90)]
    {
        name(source, form, "QUST", editor_id);
        let mut quest = scene.clone();
        quest.editor_id = Some(editor_id.to_owned());
        quest.flags = flags;
        quest.priority = priority;
        quest.stages = Vec::new();
        quest.objectives = Vec::new();
        source.quests.insert(key(form), quest);
    }
    for (n, quest) in [(4, GENERIC), (5, f::QUEST), (6, NEVER)] {
        let (form, mut info) = line(n, f::MERCHANT, f::GUARD, None, true);
        info.topic = key(BYE);
        info.quest = Some(key(quest));
        source.infos.insert(key(0x8B0 + form - 0x8A1), info);
    }
    // The guard's answer leads to the shared topic.
    let answer = key(0x8A1 + 2);
    if let Some(info) = source.infos.get_mut(&answer) {
        info.choices = vec![key(BYE)];
    }
}

#[test]
fn a_conversation_checks_a_shared_topic_by_quest_priority_while_the_quest_runs() {
    // The source checks a topic's INFOs quest by quest, higher priority
    // first, and only while the INFO's quest runs: on the shared goodbye
    // the scene's own line (5) is said, not the generic quest's (4), which
    // comes first in the file; the line of a quest that never runs (6) is
    // left out.
    let built = build("set s to 0\n", |s| {
        conversation_topic(s);
        shared_goodbye(s);
        dialogue_package(s, key(f::R_GUARD), true);
    });
    let list = &built.module.conversations[&key(f::MERCHANT)];
    let said: Vec<Vec<transpile::ir::FormKey>> = list[0]
        .beats
        .iter()
        .map(|b| b.lines.iter().map(|l| l.info.form.clone()).collect())
        .collect();
    let keys = |ids: &[u32]| ids.iter().map(|&i| key(i)).collect::<Vec<_>>();
    assert_eq!(
        said,
        [keys(&[0x8A2, 0x8A4]), keys(&[0x8A3]), keys(&[0x8B5, 0x8B4])]
    );
    let (mut world, mut merchant) = built.run_merchant();
    place_guard(&built, &mut world);
    ticks(&built, &mut world, &mut merchant, 8);
    assert_eq!(world.globals[built.result(2)], 125, "the scene's goodbye");
    assert_eq!(world.floats.len(), 3);
}

/// The merchant's one package: a travel (type 6) to the marker, placed as
/// scenery at hex 20 140 (forty hexes east), whose End event sets
/// `RtResult` to 5; with `end` false it has no End event and never
/// completes.
fn build_marker_walk(end: bool) -> Built {
    const WALK: u32 = 0x8A9;
    let (mut source, mut slice) = rt_support::source("set s to 0\n");
    name(&mut source, WALK, "PACK", "RtWalkPackage");
    source.packages.insert(
        key(WALK),
        SourcePackage {
            editor_id: Some("RtWalkPackage".to_owned()),
            package_type: 6,
            flags: 0,
            behaviour_flags: 0,
            type_flags: 0,
            schedule: None,
            location: Some(SourceLocation {
                location_type: 0,
                form: Some(key(f::R_MARKER)),
                value: 0,
                radius: 0,
            }),
            target: None,
            conditions: Vec::new(),
            events: if end {
                vec![(
                    transpile::ir::PackageEvent::End,
                    Some(SourceBody {
                        source: "set RtResult to 5\n".to_owned(),
                        vars: Vec::new(),
                        references: Vec::new(),
                    }),
                )]
            } else {
                Vec::new()
            },
            topic: None,
            patrol_repeats: None,
        },
    );
    if let Some(a) = source.actors.get_mut(&key(f::MERCHANT)) {
        a.packages = vec![key(WALK)];
    }
    slice.placement.objects.push(transpile::ir::PlacedObject {
        map: slice.name.clone(),
        map_number: 1,
        elevation: 0,
        hex: 20_140,
        object_id: Some(object(f::R_MARKER) - 100),
        reference: Some(key(f::R_MARKER)),
        ..transpile::ir::PlacedObject::default()
    });
    slice.placement.sort();
    let facts = rt_support::facts(&slice);
    let module =
        transpile::build_module(&source, &slice, &SimConfig::default()).expect("the world builds");
    let out = transpile::lower_layer(
        &module,
        &facts,
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .expect("the world lowers");
    Built { module, out }
}

#[test]
fn a_completing_walk_with_no_route_is_moved_to_its_place() {
    // A critter fills the only aisle: the engine finds no route and the
    // merchant stays. After five seconds on one hex it is moved to the
    // marker (`move_to`) and the travel completes there (its End event).
    let merchant_at = |world: &World| world.objects[&object(f::R_MERCHANT)].hex;
    let built = build_marker_walk(true);
    let (mut world, mut merchant) = built.run_merchant();
    world.no_route.insert(object(f::R_MERCHANT));
    // The first tick (a hundred game ticks each) notes the hex and time.
    built.tick(&mut world, &mut merchant);
    assert_eq!(merchant_at(&world), 20_100, "no route: it stays");
    assert!(world.calls_of("move_to").is_empty(), "not yet");
    for _ in 0..3 {
        built.tick(&mut world, &mut merchant);
    }
    assert_eq!(
        world.calls_of("move_to"),
        [vec![object(f::R_MERCHANT) as i32, 20_140, 0]]
    );
    assert_eq!(merchant_at(&world), 20_140);
    assert_eq!(world.globals[built.result(1)], 5, "completed: End ran");

    // With a route it walks there and never needs the move.
    let (mut world, mut merchant) = built.run_merchant();
    for _ in 0..4 {
        built.tick(&mut world, &mut merchant);
    }
    assert_eq!(merchant_at(&world), 20_140);
    assert!(world.calls_of("move_to").is_empty());
    assert_eq!(world.globals[built.result(1)], 5);

    // A travel that does not complete keeps its plain walk.
    let built = build_marker_walk(false);
    let (mut world, mut merchant) = built.run_merchant();
    world.no_route.insert(object(f::R_MERCHANT));
    for _ in 0..6 {
        built.tick(&mut world, &mut merchant);
    }
    assert_eq!(merchant_at(&world), 20_100);
    assert!(world.calls_of("move_to").is_empty());
}
