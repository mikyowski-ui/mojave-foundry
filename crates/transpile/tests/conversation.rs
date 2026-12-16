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
