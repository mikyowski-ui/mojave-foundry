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
use transpile::ir::{BaseFiles, FormKey, SimConfig};
use transpile::source::{
    SimSource, SourceBase, SourceBody, SourceCondition, SourceInfo, SourceLocation, SourceName,
    SourcePackage, SourceResponse, SourceTarget, SourceTopic,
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
        next_speaker: 0,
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

/// An INFO that keeps its speaker (`DATA`, who speaks next: 1) is followed
/// by the same party's line; the other party has none to say there.
#[test]
fn a_line_that_keeps_its_speaker_is_followed_by_the_same_party() {
    let run = |next_speaker: u8| {
        let built = build("set s to 0\n", |s| {
            conversation_topic(s);
            // The guard says the second line and the third.
            let (form, mut second) = line(2, f::GUARD, f::MERCHANT, Some(1.0), false);
            second.next_speaker = next_speaker;
            s.infos.insert(key(form), second);
            let (form, third) = line(3, f::GUARD, f::MERCHANT, Some(2.0), true);
            s.infos.insert(key(form), third);
            dialogue_package(s, key(f::R_GUARD), true);
        });
        let (mut world, mut merchant) = built.run_merchant();
        place_guard(&built, &mut world);
        ticks(&built, &mut world, &mut merchant, 8);
        (world.globals[built.result(2)], world.floats)
    };
    let (m, g) = (object(f::R_MERCHANT), object(f::R_GUARD));
    assert_eq!(run(1), (123, vec![m, g, g]));
    // Without it the turn goes back to the merchant, who has no line.
    assert_eq!(run(0), (12, vec![m, g]));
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

/// New Vegas's companions are knocked out, not killed (contracts 14.225).
#[test]
fn nobody_talks_to_a_companion_who_lies() {
    let player = transpile::ir::FormKey::new(rt_support::PLUGIN, 0x14);
    let built = build("SetPlayerTeammate 1\n", |s| {
        conversation_topic(s);
        dialogue_package(s, player, true);
    });
    for lies in [false, true] {
        let (mut world, mut merchant) = built.run_merchant();
        if lies {
            world.sleepers.insert(object(f::R_MERCHANT));
        }
        merchant.call(&mut world, "talk_p_proc");
        let said = world.calls.iter().any(|(word, _)| word.contains("gsay"));
        assert_eq!(said, !lies, "{:?}", world.calls);
    }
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
    let marker = |script: &str, base: Option<FormKey>| {
        let (mut source, mut slice) = rt_support::source(script);
        conversation_topic(&mut source);
        dialogue_package(&mut source, key(f::R_MARKER), true);
        if let Some(base) = &base {
            source.bases.insert(
                base.clone(),
                SourceBase {
                    sig: "TACT".to_owned(),
                    editor_id: None,
                    script: None,
                },
            );
            source.ref_bases.insert(key(f::R_MARKER), base.clone());
        }
        slice.placement.objects.push(transpile::ir::PlacedObject {
            map: slice.name.clone(),
            map_number: 1,
            elevation: 0,
            hex: 20_106,
            object_id: Some(object(f::R_MARKER) - 100),
            reference: Some(key(f::R_MARKER)),
            base,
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
    let voiced = "set s to 0\nRtMarkerRef.SetTalkingActivatorActor RtGuardRef\n";
    // Also when the marker is an intercom that talks with the player in the
    // guard's voice, and so is a speaker itself.
    for base in [None, Some(key(0x950))] {
        assert_eq!(
            identity(&marker(voiced, base)),
            [false, false, false],
            "folded as the guard"
        );
    }
    // Without the call the marker is no actor: the lines keep their
    // identity test on it for the runtime, where it fails.
    let silent = marker("set s to 0\n", None);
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
    build_walk_to(20_140, end, &[])
}

/// [`build_marker_walk`] with the marker on `hex`, on the walkable hexes
/// `ground`.
fn build_walk_to(hex: u32, end: bool, ground: &[u32]) -> Built {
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
        hex,
        object_id: Some(object(f::R_MARKER) - 100),
        reference: Some(key(f::R_MARKER)),
        ..transpile::ir::PlacedObject::default()
    });
    if !ground.is_empty() {
        let mask = transpile::ir::WalkMask {
            elevation: 0,
            hexes: ground.to_vec(),
        };
        slice.walkable.insert(slice.name.clone(), vec![mask]);
    }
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

/// Rows 40 to 160 and columns 20 to 180, with a wall east of the merchant
/// (hex 20 100) from the north side down to row 129.
fn walled_ground() -> Vec<u32> {
    (40..=160u32)
        .flat_map(|row| (20..=180u32).map(move |column| (row, column)))
        .filter(|(row, column)| *column != 120 || *row >= 130)
        .map(|(row, column)| row * 200 + column)
        .collect()
}

#[test]
fn a_way_the_engine_finds_no_route_for_is_walked_by_points() {
    use transpile::long_ways::{Ground, LEG_SLOTS, SLOTS};
    let merchant_at = |world: &World| world.objects[&object(f::R_MERCHANT)].hex as u32;
    let goal = 20_150;
    let floor = walled_ground();
    let ground = Ground::new(&floor, [], []);
    assert_eq!(ground.search(20_100, goal, SLOTS), None, "too far");
    let built = build_walk_to(goal, true, &floor);
    let run = &built.module.runs[&key(f::MERCHANT)];
    let way = run.ways.iter().find(|w| w.goal == goal).expect("points");
    // Each leg is found with half the slots.
    let mut to = goal;
    for point in way.points.iter().copied().chain([20_100]) {
        assert!(ground.search(point, to, LEG_SLOTS).is_some(), "{point}");
        to = point;
    }

    let (mut world, mut merchant) = built.run_merchant();
    world.ground = Some(ground.clone());
    let mut seen = Vec::new();
    for _ in 0..12 {
        built.tick(&mut world, &mut merchant);
        seen.push(merchant_at(&world));
        // No event and no completion before the goal itself.
        let done = world.globals[built.result(1)] == 5;
        assert!(!done || merchant_at(&world) == goal);
    }
    assert_eq!(merchant_at(&world), goal, "{seen:?}");
    assert_eq!(world.globals[built.result(1)], 5);
    assert!(world.calls_of("move_to").is_empty(), "nobody is moved");
    let mut legs = seen.clone();
    legs.dedup();
    legs.pop();
    let mut points = way.points.clone();
    points.reverse();
    assert!(points.ends_with(&legs), "{legs:?} of {points:?}");

    // A fight takes him off his way: he goes on from there, by the goal's
    // direction until a point serves, and is not moved.
    let (mut world, mut merchant) = built.run_merchant();
    world.ground = Some(ground.clone());
    built.tick(&mut world, &mut merchant);
    let place = |world: &mut World, hex: i32| {
        world.objects.get_mut(&object(f::R_MERCHANT)).unwrap().hex = hex;
    };
    place(&mut world, 150 * 200 + 25);
    for _ in 0..14 {
        built.tick(&mut world, &mut merchant);
    }
    assert_eq!(merchant_at(&world), goal);
    assert!(world.calls_of("move_to").is_empty());

    // Shut in on all sides he cannot go: the move is the last resort.
    let (mut world, mut merchant) = built.run_merchant();
    world.ground = Some(Ground::new(&[20_100], [], []));
    ticks(&built, &mut world, &mut merchant, 4);
    assert_eq!(world.calls_of("move_to").len(), 1);

    // Before the player's eyes it comes later.
    let (mut world, mut merchant) = built.run_merchant();
    world.ground = Some(Ground::new(&[20_100], [], []));
    world.objects.get_mut(&rt_support::DUDE).unwrap().hex = 20_104;
    ticks(&built, &mut world, &mut merchant, 3);
    assert!(world.calls_of("move_to").is_empty(), "he would see it");
    ticks(&built, &mut world, &mut merchant, 3);
    assert_eq!(world.calls_of("move_to").len(), 1);

    // On ground where every way is found nothing is written.
    let small: Vec<u32> = (90..110u32)
        .flat_map(|row| (90..110u32).map(move |column| row * 200 + column))
        .collect();
    let built = build_walk_to(20_105, true, &small);
    let run = &built.module.runs[&key(f::MERCHANT)];
    assert!(run.ways.is_empty() && !run.far);
}

/// The merchant's script with an `OnActivate` block that counts its runs in
/// `RtResult` and never lets the default action happen: the player cannot
/// talk to him.
fn refuses_the_player(source: &mut SimSource) {
    let script = source
        .scripts
        .get_mut(&key(f::MERCHANT_SCRIPT))
        .expect("the merchant's script");
    script
        .body
        .source
        .push_str("begin OnActivate\nset RtResult to RtResult + 1\nReturn\nend\n");
}

fn dialogues_opened(world: &World) -> usize {
    world
        .calls
        .iter()
        .filter(|(word, _)| word == "start_gdialog")
        .count()
}

/// The merchant greets the player who stands beside him, and refuses the
/// player's own talk.
fn a_greeter_who_refuses_the_player() -> Built {
    let player = transpile::ir::FormKey::new(rt_support::PLUGIN, 0x14);
    build("set s to 0\n", |s| {
        conversation_topic(s);
        dialogue_package(s, player, true);
        refuses_the_player(s);
    })
}

#[test]
fn a_greeting_does_not_run_the_actors_on_activate() {
    let built = a_greeter_who_refuses_the_player();
    let (mut world, mut merchant) = built.run_merchant();
    world.objects.get_mut(&DUDE).unwrap().hex = 20_101;
    // Up to the request; the engine opens it at once, by the talk entry.
    for _ in 0..8 {
        built.tick(&mut world, &mut merchant);
        if !world.dialogue_requests.is_empty() {
            break;
        }
    }
    assert_eq!(world.dialogue_requests, vec![object(f::R_MERCHANT)]);
    merchant.call(&mut world, "talk_p_proc");
    assert_eq!(dialogues_opened(&world), 1, "the greeting opens");
    // The player's click afterwards, in the same moment: the block runs and
    // keeps the dialogue shut.
    let ran = world.globals[built.result(1)];
    merchant.call(&mut world, "talk_p_proc");
    assert_eq!(world.globals[built.result(1)], ran + 1, "OnActivate ran");
    assert_eq!(dialogues_opened(&world), 1, "the click is refused");
}

#[test]
fn a_greeting_the_engine_drops_leaves_no_mark_for_a_later_click() {
    let built = a_greeter_who_refuses_the_player();
    let requested = || {
        let (mut world, mut merchant) = built.run_merchant();
        world.objects.get_mut(&DUDE).unwrap().hex = 20_101;
        for _ in 0..8 {
            built.tick(&mut world, &mut merchant);
            if !world.dialogue_requests.is_empty() {
                break;
            }
        }
        assert_eq!(world.dialogue_requests.len(), 1);
        (world, merchant)
    };
    // The request is dropped (combat, another dialogue). The actor's next
    // tick clears the mark, also with no time gone by.
    let (mut world, mut merchant) = requested();
    merchant.call(&mut world, "critter_p_proc");
    merchant.call(&mut world, "talk_p_proc");
    assert_eq!(world.globals[built.result(1)], 1, "OnActivate ran");
    assert_eq!(dialogues_opened(&world), 0);
    // No tick of his ran (a fight), but time went by: the same.
    let (mut world, mut merchant) = requested();
    world.game_time += 2; // past `GREET_MARK_TICKS`
    merchant.call(&mut world, "talk_p_proc");
    assert_eq!(world.globals[built.result(1)], 1, "OnActivate ran");
    assert_eq!(dialogues_opened(&world), 0);
}

#[test]
fn only_a_greeter_with_an_on_activate_block_carries_the_mark() {
    let player = transpile::ir::FormKey::new(rt_support::PLUGIN, 0x14);
    let greets = build("set s to 0\n", |s| {
        conversation_topic(s);
        dialogue_package(s, player, true);
    });
    let blocks = build("set s to 0\n", |s| {
        conversation_topic(s);
        refuses_the_player(s);
    });
    for built in [&greets, &blocks] {
        let asm = built.asm(built.program("critter", f::MERCHANT));
        assert!(!asm.contains("d_greet"));
    }
    let both = a_greeter_who_refuses_the_player();
    let asm = both.asm(both.program("critter", f::MERCHANT));
    assert!(asm.contains("d_greet"));
}

/// A line said once (flag 4) that was said gives way to the next one that
/// passes (contracts 14.139), and is asked for by the same mark as in a talk.
#[test]
fn a_line_said_once_is_not_said_again_between_two_people() {
    let built = build("set s to 0\n", |s| {
        conversation_topic(s);
        dialogue_package(s, key(f::R_GUARD), true);
        // The opening once, with no other condition; then one that always
        // passes. Both end the talk. The merchant has them in his own talk
        // too, which gives the line its mark.
        let (form, mut once) = line(1, f::MERCHANT, f::GUARD, None, true);
        once.flags |= 4;
        once.conditions.truncate(1);
        s.infos.insert(key(form), once);
        let (form, always) = line(2, f::MERCHANT, f::GUARD, None, true);
        s.infos.insert(key(form), always);
        s.infos.remove(&key(0x8A1 + 3));
    });
    let once = transpile::numbering::derived::say_once(&transpile::ir::SimId::of(
        transpile::ir::SimKind::Info,
        &key(0x8A2),
    ));
    let play = |said: bool| {
        let (mut world, mut merchant) = built.run_merchant();
        place_guard(&built, &mut world);
        let mark = built.global(&once);
        world.globals[mark] = i32::from(said);
        ticks(&built, &mut world, &mut merchant, 8);
        (world.globals[built.result(2)], world.globals[mark])
    };
    assert_eq!(play(false), (1, 1), "said, and marked");
    assert_eq!(play(true), (2, 1), "said before: the next line");
}

/// A reply that is said once and that nobody says to the player has a mark of
/// its own (contracts 14.154): the second time the other reply comes. What
/// counts is which line is said; both talks have two.
/// The topic of an answer: people talk to each other with it, nobody opens
/// a talk with it and the player never hears it.
const REPLY: u32 = 0x8AF;

fn reply_topic(source: &mut SimSource) {
    name(source, REPLY, "DIAL", "RtReplyTopic");
    let mut topic = source.topics[&key(TOPIC)].clone();
    topic.editor_id = Some("RtReplyTopic".to_owned());
    topic.topic_type = 1;
    source.topics.insert(key(REPLY), topic);
}

#[test]
fn a_reply_only_between_two_people_is_said_once_too() {
    let built = build("set s to 0\n", |s| {
        conversation_topic(s);
        reply_topic(s);
        dialogue_package(s, key(f::R_GUARD), true);
        for (n, speaker, other, flags) in [
            (1, f::MERCHANT, f::GUARD, 0),
            (2, f::GUARD, f::MERCHANT, 4),
            (3, f::GUARD, f::MERCHANT, 0),
        ] {
            let (form, mut said) = line(n, speaker, other, None, n > 1);
            said.flags |= flags;
            if n == 1 {
                said.choices = vec![key(REPLY)];
            } else {
                said.topic = key(REPLY);
            }
            s.infos.insert(key(form), said);
        }
    });
    let mark = |n: u32| {
        transpile::numbering::derived::say_once(&transpile::ir::SimId::of(
            transpile::ir::SimKind::Info,
            &key(0x8A1 + n),
        ))
    };
    for free in [1, 3] {
        assert!(!built.module.globals.contains_key(&mark(free)), "{free}");
    }
    let play = |said: bool| {
        let (mut world, mut merchant) = built.run_merchant();
        place_guard(&built, &mut world);
        let mark = built.global(&mark(2));
        world.globals[mark] = i32::from(said);
        ticks(&built, &mut world, &mut merchant, 8);
        (world.globals[built.result(2)], world.globals[mark])
    };
    assert_eq!(play(false), (12, 1), "the reply said once, and marked");
    assert_eq!(play(true), (13, 1), "said before: the other reply");
}

#[test]
fn a_reply_comes_again_only_when_no_other_is_left() {
    let built = build("set s to 0\n", |s| {
        conversation_topic(s);
        reply_topic(s);
        dialogue_package(s, key(f::R_GUARD), true);
        for (n, speaker, other, flags) in [
            (1, f::MERCHANT, f::GUARD, 0),
            (2, f::GUARD, f::MERCHANT, 4),
            (3, f::GUARD, f::MERCHANT, 4),
        ] {
            let (form, mut said) = line(n, speaker, other, None, n > 1);
            said.flags |= flags;
            if n == 1 {
                said.choices = vec![key(REPLY)];
            } else {
                said.topic = key(REPLY);
            }
            s.infos.insert(key(form), said);
        }
    });
    let mark = |n: u32| {
        transpile::numbering::derived::say_once(&transpile::ir::SimId::of(
            transpile::ir::SimKind::Info,
            &key(0x8A1 + n),
        ))
    };
    let play = |said: [bool; 2]| {
        let (mut world, mut merchant) = built.run_merchant();
        place_guard(&built, &mut world);
        for (n, said) in [2, 3].into_iter().zip(said) {
            world.globals[built.global(&mark(n))] = i32::from(said);
        }
        ticks(&built, &mut world, &mut merchant, 8);
        world.globals[built.result(2)]
    };
    assert_eq!(play([false, false]), 12, "the first reply");
    assert_eq!(play([true, false]), 13, "the one not said yet");
    assert_eq!(play([true, true]), 12, "none left: said again, no silence");
}

/// The guard's own script.
fn guard_script(source: &mut SimSource, blocks: &str) {
    const SCRIPT: u32 = 0x8B0;
    name(source, SCRIPT, "SCPT", "RtGuardScript");
    let mut script = source.scripts[&key(f::MERCHANT_SCRIPT)].clone();
    script.editor_id = Some("RtGuardScript".to_owned());
    script.body.source = format!("scn RtGuardScript\n{blocks}");
    script.body.vars.clear();
    source.scripts.insert(key(SCRIPT), script);
    source.base_scripts.insert(key(f::GUARD), key(SCRIPT));
    if let Some(a) = source.actors.get_mut(&key(f::GUARD)) {
        a.script = Some(key(SCRIPT));
    }
    if let Some(b) = source.bases.get_mut(&key(f::GUARD)) {
        b.script = Some(key(SCRIPT));
    }
}

/// The scene of contracts 14.134: the guard starts a fight and asks the
/// merchant to look at his packages; the merchant's line stops the guard.
fn peacemaker(script: &str, asks: bool) -> Built {
    build("set s to 0\n", |s| {
        conversation_topic(s);
        dialogue_package(s, key(f::R_GUARD), true);
        for n in 2..=3 {
            s.infos.remove(&key(0x8A1 + n));
        }
        let (form, mut stop) = line(1, f::MERCHANT, f::GUARD, Some(0.0), true);
        stop.begin = Some(SourceBody {
            source: script.to_owned(),
            vars: Vec::new(),
            references: Vec::new(),
        });
        s.infos.insert(key(form), stop);
        let block = if asks {
            "begin OnStartCombat player\nRtMerchantRef.evp\nend\n"
        } else {
            "begin OnStartCombat player\nset RtResult2 to 0\nend\n"
        };
        guard_script(s, block);
    })
}

const STOPS: &str = "set RtResult to 1\nset RtResult2 to RtResult2 + 1\nRtGuardRef.StopCombat\n";

#[test]
fn a_bystander_ends_the_fight_he_was_asked_to_look_at() {
    let built = peacemaker(STOPS, true);
    let (merchant, guard) = (object(f::R_MERCHANT), object(f::R_GUARD));
    // What one call of his `combat_p_proc` does: said, stopped, still a fight.
    let call = |world: &mut World, him: &mut rt_support::Instance, parameter: i32| {
        world.fixed_param = parameter;
        him.call(world, "combat_p_proc");
        (world.floats.clone(), world.stopped.clone(), world.combat)
    };
    let start = || {
        let (mut world, him) = built.run_merchant();
        place_guard(&built, &mut world);
        world.combat = true;
        (world, him)
    };
    for parameter in [5, 4] {
        let (mut world, mut him) = start();
        // Another's blow (2) is no moment to speak.
        assert_eq!(call(&mut world, &mut him, 2), (vec![], vec![], true));
        let over = (vec![merchant], vec![guard], false);
        assert_eq!(call(&mut world, &mut him, parameter), over);
        assert!(world.moves.is_empty(), "from where he stands");
        // Once: his package is no longer the one.
        assert_eq!(call(&mut world, &mut him, 5), over);
        assert_eq!(world.globals[built.result(2)], 1);
    }
    // Nothing to a dead fighter, or one who is not here.
    let (mut world, mut him) = start();
    world.objects.get_mut(&guard).expect("guard").damage = 0x80 | 1;
    assert_eq!(call(&mut world, &mut him, 5), (vec![], vec![], true));
    let (mut world, mut him) = start();
    world.exports.values_mut().for_each(|v| *v = 0);
    assert_eq!(call(&mut world, &mut him, 5), (vec![], vec![], true));
    // Nor when the line's own condition fails.
    let (mut world, mut him) = start();
    world.globals[built.result(1)] = 1;
    assert_eq!(call(&mut world, &mut him, 5), (vec![], vec![], true));
}

#[test]
fn only_who_is_asked_and_stops_it_speaks_in_a_fight() {
    for (script, asks) in [(STOPS, false), ("set RtResult to 1\n", true)] {
        let built = peacemaker(script, asks);
        let asm = built.asm(built.program("critter", f::MERCHANT));
        assert!(!asm.contains("fight_speak"), "{script} {asks}");
        assert!(!asm.contains("terminate_combat"), "{script} {asks}");
    }
}

/// The guard's two packages: the first only while nothing is said yet
/// (`RtResult2` 0), then the second.
fn guard_packages(source: &mut SimSource) {
    let template = source.packages[&key(PACKAGE)].clone();
    for (form, editor_id, conditions) in [
        (
            0x8AA,
            "RtGuardFirst",
            vec![SourceCondition::literal(74, "==", 0.0).with_form(key(f::RESULT2))],
        ),
        (0x8AB, "RtGuardSecond", Vec::new()),
    ] {
        name(source, form, "PACK", editor_id);
        source.packages.insert(
            key(form),
            SourcePackage {
                editor_id: Some(editor_id.to_owned()),
                package_type: 6,
                location: Some(SourceLocation {
                    location_type: 0,
                    form: Some(key(f::R_GUARD)),
                    value: 0,
                    radius: 0,
                }),
                target: None,
                topic: None,
                conditions,
                ..template.clone()
            },
        );
        if let Some(a) = source.actors.get_mut(&key(f::GUARD)) {
            a.packages.push(key(form));
        }
    }
}

/// The locals of a critter program (after the engine's four): the package
/// he has, the one a script gave him, "choose again".
const PKG: usize = 9;
const GIVEN: usize = 15;
const CHOOSE: usize = 16;

/// The merchant and the guard, each with his program and his locals.
struct Two {
    world: World,
    merchant: rt_support::Instance,
    guard: rt_support::Instance,
    guard_locals: Vec<i32>,
}

impl Two {
    fn new(edit: impl FnOnce(&mut SimSource)) -> Self {
        let built = build("set s to 0\n", |s| {
            conversation_topic(s);
            dialogue_package(s, key(f::R_GUARD), true);
            guard_packages(s);
            edit(s);
        });
        let (mut world, merchant) = built.run_merchant();
        place_guard(&built, &mut world);
        let plan = built.program("critter", f::GUARD);
        let mut guard_locals = vec![0; plan.local_vars as usize];
        std::mem::swap(&mut world.locals, &mut guard_locals);
        world.self_obj = object(f::R_GUARD);
        let guard = rt_support::Instance::load(&plan.stem, built.bytes(plan), &mut world);
        std::mem::swap(&mut world.locals, &mut guard_locals);
        Self {
            world,
            merchant,
            guard,
            guard_locals,
        }
    }

    /// The guard's program on its own; his package's ordinal after it.
    fn guard(&mut self, procedure: &str) -> i32 {
        std::mem::swap(&mut self.world.locals, &mut self.guard_locals);
        self.world.self_obj = object(f::R_GUARD);
        self.guard.call(&mut self.world, procedure);
        std::mem::swap(&mut self.world.locals, &mut self.guard_locals);
        self.guard_locals[PKG]
    }

    /// One second for both; the packages' ordinals after it.
    fn second(&mut self) -> (i32, i32) {
        self.world.game_time += 10;
        self.world.self_obj = object(f::R_MERCHANT);
        self.merchant.call(&mut self.world, "critter_p_proc");
        // Asked to choose again at every tick, as a script would.
        self.guard_locals[CHOOSE] = 1;
        (self.world.locals[PKG], self.guard("critter_p_proc"))
    }

    fn lines(&self) -> usize {
        self.world.floats.len()
    }

    /// Runs until `n` lines are said; the guard's packages meanwhile.
    fn until_line(&mut self, n: usize) -> Vec<i32> {
        let mut seen = Vec::new();
        for _ in 0..60 {
            if self.lines() == n {
                return seen;
            }
            seen.push(self.second().1);
        }
        panic!("line {n} is not said");
    }
}

/// Whoever is spoken to keeps the package he has to the last line, though
/// the first line already ends its condition; then he chooses again at once.
#[test]
fn the_one_spoken_to_keeps_his_package_until_the_talk_ends() {
    let mut two = Two::new(|_| {});
    two.until_line(1);
    let during = two.until_line(3);
    assert!(during.len() > 4, "the lines take their time");
    assert_eq!(during[..during.len() - 1], vec![1; during.len() - 1]);
    assert_eq!(two.second().1, 2, "free after the last line");
}

/// The speaker too, whose own first line ends his package's condition.
#[test]
fn the_speaker_keeps_his_package_until_the_talk_ends() {
    let mut two = Two::new(|s| {
        walk_package(s);
        if let Some(pk) = s.packages.get_mut(&key(PACKAGE)) {
            pk.conditions =
                vec![SourceCondition::literal(74, "==", 0.0).with_form(key(f::RESULT2))];
        }
    });
    two.until_line(1);
    while two.lines() < 3 {
        two.world.locals[CHOOSE] = 1;
        let (speaker, _) = two.second();
        assert_eq!(speaker, 1, "after {} lines", two.lines());
    }
    two.second();
    assert_eq!(two.second().0, 2, "free after the last line");
}

/// Nobody is held by a talk that breaks off: not when its speaker says
/// nothing more, nor after the player has gone and come back.
#[test]
fn a_talk_that_breaks_off_holds_nobody() {
    let mut two = Two::new(|_| {});
    two.until_line(1);
    let mut held = 0;
    loop {
        two.world.game_time += 10;
        two.guard_locals[CHOOSE] = 1;
        if two.guard("critter_p_proc") == 2 {
            break;
        }
        held += 1;
        assert!(held < 10, "held for ever");
    }
    assert!(held >= 5, "held until a line is overdue: {held}");

    let mut two = Two::new(|_| {});
    two.until_line(1);
    assert_eq!(two.second().1, 1);
    two.guard("map_enter_p_proc");
    assert_eq!(two.guard("critter_p_proc"), 2, "the player came back");
}

/// A package a script gives is taken in the middle of the talk.
#[test]
fn a_script_takes_the_one_spoken_to_out_of_the_talk() {
    let mut two = Two::new(|_| {});
    two.until_line(1);
    assert_eq!(two.second().1, 1);
    two.guard_locals[GIVEN] = 2;
    assert_eq!(two.second().1, 2);
}

/// Lines that lead back to one another hold nobody for ever: the opening
/// line's step never moves on, so the merchant says it again and again.
#[test]
fn a_talk_that_goes_round_holds_nobody_for_ever() {
    let mut two = Two::new(|s| {
        for (form, n, speaker, other) in [
            (0x8A2, 1, f::MERCHANT, f::GUARD),
            (0x8A3, 2, f::GUARD, f::MERCHANT),
        ] {
            let (_, info) = line(n, speaker, other, None, false);
            s.infos.insert(key(form), info);
        }
        s.infos.remove(&key(0x8A4));
    });
    two.until_line(1);
    let mut packages = Vec::new();
    for _ in 0..60 {
        packages.push(two.second().1);
    }
    assert!(two.lines() > 5, "the talk goes on");
    assert_eq!(packages[0], 1, "held at first");
    assert_eq!(packages[59], 2, "not for ever");
}
