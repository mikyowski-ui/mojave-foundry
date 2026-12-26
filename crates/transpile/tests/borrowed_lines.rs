//! A topic that uses a line of another topic (contracts 14.159), from the
//! plugin to the program run in the engine's VM: it is asked at its place
//! under the borrowing topic's wording, and it stays one line.

mod support;

use fnv_esm::fixture::PluginBuilder;
use fnv_esm::{Comparison, Condition, FormId, Info, Response, SharedLine, Topic, TopicData};
use support::{DUDE, Instance, World, load_messages, town_facts, town_objects};
use transpile::ir::{BaseFiles, Module, SimConfig, SimId, SimKind, once_sub};
use transpile::lower_layer;
use transpile::testkit::{self, forms, key};

const SHELF: u32 = 0x8F0;
const SHELF_LINE: u32 = 0x8F1;
const ASK: u32 = 0x8F2;
const ASK_FIRST: u32 = 0x8F3;
const ASK_LAST: u32 = 0x8F4;
const ONLY: u32 = 0x8F5;
const NOBODY: u32 = 0x8F6;
const BACKWARDS: u32 = 0x8F7;
const LOW: u32 = 0x8F8;
const MIDDLE: u32 = 0x8F9;
const HIGH: u32 = 0x8FA;
const ABSENT: u32 = 0x8FF;

fn line(form: u32, flags: u16, text: &str) -> Info {
    let mut info = Info::new(form, forms::QUEST, vec![Response::new(1, text)]).with_flags(flags);
    info.conditions =
        vec![Condition::float(72, Comparison::Equal, 1.0).with_params(forms::MAYOR, 0)];
    info
}

fn topic(form: u32, id: &str, name: &str, lines: &[(u32, Option<i32>)]) -> Topic {
    let mut topic = Topic::new(form, id, name, forms::QUEST);
    topic.data = Some(TopicData {
        topic_type: 0,
        flags: Some(0x02),
    });
    topic.shared = lines
        .iter()
        .map(|&(info, place)| SharedLine {
            quest: Some(0),
            info: FormId(info),
            place,
        })
        .collect();
    topic
}

/// The shelf line is said once and belongs to one topic; "Ask" has it
/// between a line that never passes and one that always does, "Only" has
/// nothing else, and "Nobody" names a line that is nowhere.
fn lend(place: i32) -> impl Fn(&mut PluginBuilder) {
    move |p| {
        p.topic(
            topic(SHELF, "TSShelfTopic", "About the shelf.", &[]),
            vec![line(SHELF_LINE, 0x04, "It fell down.")],
        );
        let mut never = line(ASK_FIRST, 0, "Never said.");
        never
            .conditions
            .push(Condition::float(58, Comparison::Equal, 99.0).with_params(forms::QUEST, 0));
        p.topic(
            topic(
                ASK,
                "TSAskTopic",
                "What was that noise?",
                &[(SHELF_LINE, Some(place))],
            ),
            vec![never, line(ASK_LAST, 0, "Nothing.")],
        );
        p.topic(
            topic(
                ONLY,
                "TSOnlyTopic",
                "Is the shelf broken?",
                &[(SHELF_LINE, Some(0))],
            ),
            Vec::new(),
        );
        p.topic(
            topic(NOBODY, "TSNobodyTopic", "Hello?", &[(ABSENT, Some(0))]),
            Vec::new(),
        );
    }
}

fn town(place: i32) -> Module {
    let dir = tempfile::tempdir().unwrap();
    let mir = testkit::extract_with(dir.path(), false, &lend(place));
    transpile::build(&mir, &testkit::slice(false), &SimConfig::default()).unwrap()
}

/// Asks the mayor `questions` one after the other; the answers, and the
/// options left at the end.
fn ask(module: &Module, questions: &[&str]) -> (Vec<String>, Vec<String>) {
    let facts = town_facts(false);
    let out = lower_layer(module, &facts, &BaseFiles::default(), &SimConfig::default()).unwrap();
    let plan = |kind: &str| {
        let mayor = key(forms::MAYOR).to_string();
        out.plan
            .programs
            .iter()
            .find(|p| p.kind == kind && (kind == "map" || p.owner == mayor))
            .unwrap()
    };
    let (map, mayor) = (plan("map"), plan("critter"));
    let mut world = World::new(module.globals.len(), mayor.local_vars as usize);
    for (i, g) in module.globals_in_allocation_order().iter().enumerate() {
        world.globals[i] = g.initial;
    }
    town_objects(&mut world, &facts);
    let bytes = &out.lowered.files[&format!("text/english/dialog/{}.msg", mayor.stem)];
    load_messages(&mut world, mayor.row as i32 + 1, bytes);
    let program = |stem: &str| out.lowered.files[&format!("scripts/{stem}.int")].clone();
    Instance::load(&map.stem, &program(&map.stem), &mut world).call(&mut world, "map_enter_p_proc");
    let objects = &facts.placement.objects;
    let placed = |o: &&transpile::ir::PlacedObject| o.reference == Some(key(forms::R_MAYOR));
    world.self_obj = objects.iter().find(placed).unwrap().object_id.unwrap() + 100;
    world.source_obj = DUDE;
    let mut instance = Instance::load(&mayor.stem, &program(&mayor.stem), &mut world);
    // The first greeting offers its own tree; the random one the hub.
    instance.call(&mut world, "talk_p_proc");
    for option in ["Got any work?", "Where is it?", "Done"] {
        instance.choose_text(&mut world, option);
    }
    instance.call(&mut world, "talk_p_proc");
    let mut answers = Vec::new();
    for question in questions {
        instance.choose_text(&mut world, question);
        answers.push(world.replies().last().unwrap().to_string());
    }
    (answers, world.option_texts())
}

#[test]
fn a_borrowed_line_is_asked_at_its_place_and_said_once_for_all_topics() {
    let module = town(1);
    let (answers, left) = ask(&module, &["What was that noise?", "What was that noise?"]);
    // Behind the own last line, which always passes, it would never be said;
    // and said, it is said for every topic that has it.
    assert_eq!(answers, ["It fell down.", "Nothing."]);
    let offered = |name: &str| left.iter().any(|o| o == name);
    assert!(offered("What was that noise?"), "{left:?}");
    assert!(!offered("About the shelf."), "{left:?}");
    assert!(!offered("Is the shelf broken?"), "{left:?}");
    assert!(!offered("Hello?"), "{left:?}");
}

#[test]
fn every_topic_asks_for_it_in_its_own_words() {
    let module = town(1);
    let (_, all) = ask(&module, &[]);
    for name in [
        "About the shelf.",
        "What was that noise?",
        "Is the shelf broken?",
    ] {
        assert_eq!(all.iter().filter(|o| *o == name).count(), 1, "{all:?}");
    }
    let (answers, _) = ask(&module, &["Is the shelf broken?"]);
    assert_eq!(answers, ["It fell down."]);
}

#[test]
fn a_borrowed_line_behind_the_topics_own_is_the_last_resort() {
    let (answers, _) = ask(&town(2), &["What was that noise?"]);
    assert_eq!(answers, ["Nothing."]);
}

#[test]
fn it_stays_one_line_and_one_that_is_nowhere_is_named() {
    let module = town(1);
    let id = SimId::new(SimKind::Info, key(SHELF_LINE), once_sub::SAY_ONCE);
    assert!(module.globals.contains_key(&id));
    let marks = module.globals.values().filter(|g| g.id.form == id.form);
    assert_eq!(marks.count(), 1);
    let nodes = &module.dialogues[&key(forms::MAYOR)].nodes;
    let said = nodes.iter().filter(|n| n.info.form == id.form);
    assert_eq!(said.count(), 1);
    assert!(
        module
            .diagnostics
            .iter()
            .any(|d| d.message.contains("1 lines a topic borrows") && d.message.contains("0008ff")),
    );
}

/// Mr House's greetings (contracts 14.159): the line that ends the list of
/// the file has one of the lowest form numbers.
#[test]
fn a_topics_lines_are_asked_in_the_order_of_the_file_not_of_their_numbers() {
    let dir = tempfile::tempdir().unwrap();
    let mir = testkit::extract_with(dir.path(), false, &|p: &mut PluginBuilder| {
        p.topic(
            topic(BACKWARDS, "TSBackwardsTopic", "And then?", &[]),
            vec![
                line(HIGH, 0x04, "First."),
                line(LOW, 0x04, "Second."),
                line(MIDDLE, 0, "Third."),
            ],
        );
    });
    let module = transpile::build(&mir, &testkit::slice(false), &SimConfig::default()).unwrap();
    let (answers, _) = ask(&module, &["And then?"; 3]);
    assert_eq!(answers, ["First.", "Second.", "Third."]);
}
