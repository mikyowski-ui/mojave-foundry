//! Dialogue behaviour on a hand-built IR (the testkit's random group
//! folds to one INFO per speaker): a random group drawn by `random(1, n)`
//! over its passing members, and say-once-a-day.

mod support;

use std::collections::BTreeMap;

use support::{Instance, World, load_messages};
use transpile::ir::{
    Actor, ActorKind, Block, Call, Cond, Dialogue, DialogueCounts, Event, Expr, FormKey, Func,
    FuncId, Global, GlobalPurpose, Info, InfoFlags, Module, Node, Pick, Response, SimId, SimKind,
    SpeakerSet, SpeakerTopic, Stmt, Text, TextId, TextRole, Topic, TopicKind, VarTy, once_sub,
};
use transpile::{ir::BaseFiles, ir::SimConfig, lower};

fn key(id: u32) -> FormKey {
    FormKey::new("hand.esm", id)
}

fn text(module: &mut Module, owner: &SimId, source: &str) -> TextId {
    module.texts.push(Text {
        owner: owner.clone(),
        source: source.into(),
        role: TextRole::Response,
    });
    TextId(module.texts.len() as u32 - 1)
}

/// One speaker whose greeting is a random group of two INFOs, the second
/// said once a day.
fn module() -> Module {
    let mut m = Module::default();
    let speaker = key(0x10);
    let topic = SimId::of(SimKind::Topic, &key(0x20));
    let quest = SimId::of(SimKind::Quest, &key(0x30));
    let infos = [key(0x21), key(0x22)];
    let lines = ["First line.", "Second line."];
    for (i, form) in infos.iter().enumerate() {
        let id = SimId::of(SimKind::Info, form);
        let t = text(&mut m, &id, lines[i]);
        m.infos.insert(
            id.clone(),
            Info {
                id: id.clone(),
                topic: topic.clone(),
                quest: quest.clone(),
                speakers: SpeakerSet::Any,
                condition: Cond::True,
                flags: InfoFlags {
                    random: true,
                    random_end: i == 1,
                    say_once_a_day: i == 1,
                    ..InfoFlags::default()
                },
                responses: vec![Response {
                    number: 1,
                    text: t,
                    emotion: (0, 0),
                }],
                prompt: None,
                choices: Vec::new(),
                link_from: Vec::new(),
                add_topics: Vec::new(),
                follow_ups: Vec::new(),
                begin: None,
                end: None,
                check: None,
            },
        );
    }
    m.topics.insert(
        topic.clone(),
        Topic {
            id: topic.clone(),
            editor_id: "GREETING".into(),
            kind: TopicKind::Topic,
            name: None,
            priority: 0.0,
            top_level: false,
            infos: infos.iter().map(|f| SimId::of(SimKind::Info, f)).collect(),
        },
    );
    let day = SimId::of(SimKind::Info, &infos[1]).with_sub(once_sub::SAY_DAY);
    m.globals.insert(
        day.clone(),
        Global {
            id: day,
            purpose: GlobalPurpose::OnceFlag,
            name: "DAY".into(),
            ty: VarTy::Int,
            initial: -1,
        },
    );
    m.actors.insert(
        speaker.clone(),
        Actor {
            base: speaker.clone(),
            editor_id: Some("HandSpeaker".into()),
            kind: ActorKind::Npc,
            script: None,
            packages: Vec::new(),
            factions: Vec::new(),
            voice: None,
            race: None,
            class: None,
            female: false,
            essential: false,
            ai: None,
            placements: vec![key(0x40)],
        },
    );
    let nodes = infos
        .iter()
        .enumerate()
        .map(|(i, form)| Node {
            ordinal: i as u32 + 1,
            info: SimId::of(SimKind::Info, form),
            topic: topic.clone(),
            condition: Cond::True,
            prompt: None,
            choices: Vec::new(),
            failure: None,
            follow_ups: Vec::new(),
        })
        .collect();
    m.dialogues.insert(
        speaker.clone(),
        Dialogue {
            speaker,
            editor_id: "HandSpeaker".into(),
            nodes,
            topics: BTreeMap::from([(
                topic.clone(),
                SpeakerTopic {
                    topic: topic.clone(),
                    picks: vec![Pick::Random(vec![1, 2])],
                },
            )]),
            greeting: Some(topic),
            greeting_label: false,
            hub: Vec::new(),
            counts: DialogueCounts::default(),
        },
    );
    m
}

#[test]
fn the_random_group_draws_among_passing_members_and_say_once_a_day_holds() {
    let module = module();
    let out = lower(&module, &BaseFiles::default(), &SimConfig::default()).unwrap();
    let bytes = &out.files["scripts/md000001.int"];
    let mut world = World::new(1, 17);
    world.globals[0] = -1;
    world.self_obj = 50;
    load_messages(
        &mut world,
        1,
        &out.files["text/english/dialog/md000001.msg"],
    );
    let mut speaker = Instance::load("md000001.int", bytes, &mut world);
    let mut say = |world: &mut World, draw: i32| {
        world.transcript.clear();
        world.randoms.push_back(draw);
        speaker.call(world, "talk_p_proc");
        let reply = world.replies()[0].clone();
        speaker.choose_text(world, "Goodbye.");
        reply
    };
    assert_eq!(say(&mut world, 1), "First line.");
    assert_eq!(say(&mut world, 2), "Second line.");
    assert_eq!(world.globals[0], 0, "said on day 0");
    // The same day: only the first member passes, whatever the draw.
    assert_eq!(say(&mut world, 1), "First line.");
    // The next day it can be drawn again.
    world.game_time = 864_000;
    assert_eq!(say(&mut world, 2), "Second line.");
    assert_eq!(world.globals[0], 1);
}

// ---- the greeting on a later talk (spec 4.1, 4.9) ----------------------

/// One speaker: a say-once greeting, then (when `generic`) a greeting
/// with no condition; and a top-level topic "Ask" in the hub, whose INFO
/// always passes.
fn later_talk_module(generic: bool) -> Module {
    let mut m = module();
    let speaker = key(0x10);
    let quest = SimId::of(SimKind::Quest, &key(0x30));
    let greeting = SimId::of(SimKind::Topic, &key(0x20));
    let ask = SimId::of(SimKind::Topic, &key(0x50));
    m.infos.clear();
    m.globals.clear();
    let mut lines = vec![(key(0x21), "First meeting.", greeting.clone(), true)];
    if generic {
        lines.push((key(0x22), "Back again?", greeting.clone(), false));
    }
    lines.push((key(0x51), "Ask away.", ask.clone(), false));
    for (form, line, topic, once) in &lines {
        let id = SimId::of(SimKind::Info, form);
        let t = text(&mut m, &id, line);
        m.infos.insert(
            id.clone(),
            Info {
                id: id.clone(),
                topic: topic.clone(),
                quest: quest.clone(),
                speakers: SpeakerSet::Any,
                condition: Cond::True,
                flags: InfoFlags {
                    say_once: *once,
                    ..InfoFlags::default()
                },
                responses: vec![Response {
                    number: 1,
                    text: t,
                    emotion: (0, 0),
                }],
                prompt: None,
                choices: Vec::new(),
                link_from: Vec::new(),
                add_topics: Vec::new(),
                follow_ups: Vec::new(),
                begin: None,
                end: None,
                check: None,
            },
        );
        if *once {
            let flag = id.with_sub(once_sub::SAY_ONCE);
            m.globals.insert(
                flag.clone(),
                Global {
                    id: flag,
                    purpose: GlobalPurpose::OnceFlag,
                    name: "ONCE".into(),
                    ty: VarTy::Int,
                    initial: 0,
                },
            );
        }
    }
    let ask_name = text(&mut m, &ask, "Ask");
    let greeting_infos: Vec<SimId> = lines
        .iter()
        .filter(|l| l.2 == greeting)
        .map(|l| SimId::of(SimKind::Info, &l.0))
        .collect();
    m.topics.get_mut(&greeting).unwrap().infos = greeting_infos.clone();
    m.topics.insert(
        ask.clone(),
        Topic {
            id: ask.clone(),
            editor_id: "HandAsk".into(),
            kind: TopicKind::Topic,
            name: Some(ask_name),
            priority: 0.0,
            top_level: true,
            infos: vec![SimId::of(SimKind::Info, &key(0x51))],
        },
    );
    // Ordinals in INFO id order: 0x21, (0x22), 0x51.
    let nodes: Vec<Node> = lines
        .iter()
        .enumerate()
        .map(|(i, (form, _, topic, _))| Node {
            ordinal: i as u32 + 1,
            info: SimId::of(SimKind::Info, form),
            topic: topic.clone(),
            condition: Cond::True,
            prompt: (topic == &ask).then_some(ask_name),
            choices: Vec::new(),
            failure: None,
            follow_ups: Vec::new(),
        })
        .collect();
    let greeting_picks = (1..=greeting_infos.len() as u32).map(Pick::Info).collect();
    let ask_ordinal = lines.len() as u32;
    let dialogue = m.dialogues.get_mut(&speaker).unwrap();
    dialogue.nodes = nodes;
    dialogue.topics = BTreeMap::from([
        (
            greeting.clone(),
            SpeakerTopic {
                topic: greeting.clone(),
                picks: greeting_picks,
            },
        ),
        (
            ask.clone(),
            SpeakerTopic {
                topic: ask.clone(),
                picks: vec![Pick::Info(ask_ordinal)],
            },
        ),
    ]);
    dialogue.hub = vec![transpile::ir::HubEntry {
        topic: ask,
        given: None,
    }];
    m
}

/// Talks twice (leaving with Goodbye); returns each talk's first reply
/// and the options it offered.
fn talk_twice(module: &Module) -> Vec<(String, Vec<String>)> {
    let out = lower(module, &BaseFiles::default(), &SimConfig::default()).unwrap();
    let bytes = &out.files["scripts/md000001.int"];
    let mut world = World::new(module.globals.len(), 17);
    world.self_obj = 50;
    load_messages(
        &mut world,
        1,
        &out.files["text/english/dialog/md000001.msg"],
    );
    let mut speaker = Instance::load("md000001.int", bytes, &mut world);
    let mut talks = Vec::new();
    for _ in 0..2 {
        world.transcript.clear();
        speaker.call(&mut world, "talk_p_proc");
        let reply = world.replies()[0].clone();
        let options = world.option_texts();
        assert!(
            !speaker.choose_text(&mut world, "Goodbye."),
            "Goodbye ends the talk"
        );
        talks.push((reply, options));
    }
    talks
}

#[test]
fn a_later_talk_says_the_generic_greeting_after_the_say_once_one() {
    let talks = talk_twice(&later_talk_module(true));
    assert_eq!(talks[0].0, "First meeting.");
    assert_eq!(
        talks[1].0, "Back again?",
        "the say-once greeting is not repeated"
    );
    assert_eq!(talks[1].1, ["Ask", "Goodbye."], "its hub");
}

#[test]
fn a_later_talk_with_no_passing_greeting_says_the_label_and_offers_the_hub() {
    let talks = talk_twice(&later_talk_module(false));
    assert_eq!(talks[0].0, "First meeting.");
    assert_eq!(
        talks[1].0,
        transpile::texts::LABELS
            .iter()
            .find(|(n, _)| *n == transpile::texts::GREETING_LABEL)
            .unwrap()
            .1,
        "the converter's greeting label, not [Continue]"
    );
    assert_ne!(talks[1].0, "[Continue]");
    assert_eq!(talks[1].1, ["Ask", "Goodbye."], "the hub, not only Goodbye");
}

// ---- follow-ups (`TCFU`, spec 4.4 `fu_<n>`) ------------------------------

/// The say-once greeting of [`later_talk_module`] with two follow-up INFOs
/// of a topic nothing else leads to: the first never passes, the second
/// does.
fn follow_up_module() -> Module {
    let mut m = later_talk_module(false);
    let speaker = key(0x10);
    let quest = SimId::of(SimKind::Quest, &key(0x30));
    let after = SimId::of(SimKind::Topic, &key(0x60));
    let follow: Vec<(FormKey, &str, Cond)> = vec![
        (key(0x61), "Never said.", Cond::False),
        (key(0x62), "Before you go.", Cond::True),
    ];
    for (form, line, condition) in &follow {
        let id = SimId::of(SimKind::Info, form);
        let t = text(&mut m, &id, line);
        m.infos.insert(
            id.clone(),
            Info {
                id: id.clone(),
                topic: after.clone(),
                quest: quest.clone(),
                speakers: SpeakerSet::Any,
                condition: condition.clone(),
                flags: InfoFlags::default(),
                responses: vec![Response {
                    number: 1,
                    text: t,
                    emotion: (0, 0),
                }],
                prompt: None,
                choices: Vec::new(),
                link_from: Vec::new(),
                add_topics: Vec::new(),
                follow_ups: Vec::new(),
                begin: None,
                end: None,
                check: None,
            },
        );
    }
    let ids: Vec<SimId> = follow
        .iter()
        .map(|(f, _, _)| SimId::of(SimKind::Info, f))
        .collect();
    let greeting_info = SimId::of(SimKind::Info, &key(0x21));
    m.infos.get_mut(&greeting_info).unwrap().follow_ups = ids.clone();
    m.topics.insert(
        after.clone(),
        Topic {
            id: after.clone(),
            editor_id: "HandAfter".into(),
            kind: TopicKind::Topic,
            name: None,
            priority: 0.0,
            top_level: false,
            infos: ids.clone(),
        },
    );
    let dialogue = m.dialogues.get_mut(&speaker).unwrap();
    // Ordinals in INFO id order: 0x21, 0x51, 0x61, 0x62.
    dialogue.nodes[0].follow_ups = ids.clone();
    for (i, ((_, _, condition), id)) in follow.iter().zip(&ids).enumerate() {
        dialogue.nodes.push(Node {
            ordinal: 3 + i as u32,
            info: id.clone(),
            topic: after.clone(),
            condition: condition.clone(),
            prompt: None,
            choices: Vec::new(),
            failure: None,
            follow_ups: Vec::new(),
        });
    }
    dialogue.topics.insert(
        after.clone(),
        SpeakerTopic {
            topic: after,
            picks: vec![Pick::Info(3), Pick::Info(4)],
        },
    );
    m
}

#[test]
fn a_follow_up_is_said_on_continue_the_first_that_passes() {
    let module = follow_up_module();
    let out = lower(&module, &BaseFiles::default(), &SimConfig::default()).unwrap();
    let bytes = &out.files["scripts/md000001.int"];
    let mut world = World::new(module.globals.len(), 17);
    world.self_obj = 50;
    load_messages(
        &mut world,
        1,
        &out.files["text/english/dialog/md000001.msg"],
    );
    let mut speaker = Instance::load("md000001.int", bytes, &mut world);
    speaker.call(&mut world, "talk_p_proc");
    assert_eq!(world.replies(), ["First meeting."]);
    assert_eq!(
        world.option_texts(),
        ["[Continue]"],
        "the follow-up waits behind [Continue]"
    );
    assert!(speaker.choose_text(&mut world, "[Continue]"));
    assert_eq!(
        world.replies(),
        ["First meeting.", "Before you go."],
        "the first follow-up that passes"
    );
    assert_eq!(
        world.option_texts(),
        ["Ask", "Goodbye."],
        "then its own options"
    );
}

/// [`later_talk_module`] whose greeting's end block opens the barter
/// screen and gives experience, the greeting saying `line`.
fn barter_module(line: &str) -> Module {
    let mut m = later_talk_module(false);
    let greeting = SimId::of(SimKind::Info, &key(0x21));
    let said = m.infos[&greeting].responses[0].text;
    m.texts[said.0 as usize].source = line.into();
    let call = |name: &str, args: Vec<Expr>| {
        Stmt::Call(Call {
            func: Func::Known(FuncId::named(name).unwrap()),
            on: None,
            args,
        })
    };
    m.infos.get_mut(&greeting).unwrap().end = Some(Block {
        event: Event::GameMode,
        body: vec![
            call("ShowBarterMenu", Vec::new()),
            call("RewardXP", vec![Expr::Int(40)]),
        ],
    });
    m
}

/// The events of a talk with [`barter_module`]: when the greeting offers
/// its options, and after `then` options were chosen.
fn barter_talk(line: &str, then: &[&str]) -> Vec<Vec<support::Event>> {
    let module = barter_module(line);
    let out = lower(&module, &BaseFiles::default(), &SimConfig::default()).unwrap();
    let mut world = World::new(module.globals.len(), 17);
    world.self_obj = 50;
    load_messages(
        &mut world,
        1,
        &out.files["text/english/dialog/md000001.msg"],
    );
    let bytes = &out.files["scripts/md000001.int"];
    let mut speaker = Instance::load("md000001.int", bytes, &mut world);
    speaker.call(&mut world, "talk_p_proc");
    let mut seen = vec![std::mem::take(&mut world.transcript)];
    for option in then {
        speaker.choose_text(&mut world, option);
        seen.push(std::mem::take(&mut world.transcript));
    }
    seen
}

fn barters(events: &[support::Event]) -> usize {
    events
        .iter()
        .filter(|e| matches!(e, support::Event::Barter))
        .count()
}

fn rewards(events: &[support::Event]) -> usize {
    events
        .iter()
        .filter(|e| matches!(e, support::Event::Xp(40)))
        .count()
}

#[test]
fn the_barter_screen_opens_with_the_line_and_not_again_on_leaving() {
    let talk = barter_talk("Have a look.", &["Goodbye."]);
    assert_eq!(barters(&talk[0]), 1, "with the line: {:?}", talk[0]);
    assert_eq!(rewards(&talk[0]), 1, "its block runs whole");
    assert_eq!((barters(&talk[1]), rewards(&talk[1])), (0, 0), "once");
    let talk = barter_talk("Have a look.", &["Ask", "Goodbye."]);
    assert_eq!(barters(&talk[1]) + barters(&talk[2]), 0);
}

#[test]
fn a_long_line_opens_the_barter_screen_with_its_last_part() {
    let line = "Goods of every kind. ".repeat(60);
    let talk = barter_talk(&line, &["[Continue]", "Goodbye."]);
    assert_eq!(barters(&talk[0]), 0, "more of the line follows");
    assert_eq!((barters(&talk[1]), rewards(&talk[1])), (1, 1));
    assert_eq!(barters(&talk[2]), 0);
}
