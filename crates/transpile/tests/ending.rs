//! The endgame slides (`transpile::ending`, contracts 11.18): a narrated
//! chain found from `SayToDone` blocks and `SwapTexture` pictures, and a
//! played video, lowered and run in the engine's VM with the runtime test
//! host.
//!
//! The merchant narrates three topics: an intro (no picture), topic A
//! (two lines: the first while `RtResult` is 5, with its own picture; the
//! second always, with the picture the intro's `SayToDone` block swaps in)
//! and topic B (the picture topic A's block swaps in). Its `GameMode`
//! starts the chain when `RtResult2` is 7 and plays a video, then exits,
//! when it is 9. Everything is invented.

mod rt_support;

use rt_support::{Built, f, key};
use transpile::ir::{SimId, SimKind};
use transpile::source::{
    SimSource, SourceBody, SourceCondition, SourceInfo, SourceName, SourceResponse, SourceTopic,
};

const INTRO: u32 = 0x8B0;
const TOPIC_A: u32 = 0x8B1;
const TOPIC_B: u32 = 0x8B2;
/// Said between A and B, and only after A.
const TOPIC_C: u32 = 0x8B3;

const SCRIPT: &str = "scn RtMerchantScript\n\
begin SayToDone RtEndIntro\n\
if RtResult2 == 7 && RtResult != 6\n\
SwapTexture RtGuardRef \"##GS01:0\" \"interface\\endgame\\endscrn_a\"\n\
SayTo Player RtEndA\n\
else\n\
SayTo Player RtEndB\n\
endif\n\
end\n\
begin SayToDone RtEndA\n\
SayTo Player RtEndC\n\
end\n\
begin SayToDone RtEndC\n\
SwapTexture RtGuardRef \"##GS01:0\" \"interface\\endgame\\endscrn_b\"\n\
SayTo Player RtEndB\n\
end\n\
begin OnLoad\n\
PlayBink \"Later.bik\" 0 1 0\n\
end\n\
begin GameMode\n\
if RtResult2 == 7\n\
SayTo Player RtEndIntro\n\
set RtResult2 to 0\n\
endif\n\
if RtResult2 == 9\n\
PlayBink \"B02.bik\" 0 1 0\n\
ExitGame\n\
set RtResult2 to 0\n\
endif\n\
end\n";

fn name(source: &mut SimSource, form: u32, sig: &str, editor_id: &str) {
    source.names.push(SourceName {
        form: key(form),
        sig: sig.to_owned(),
        editor_id: editor_id.to_owned(),
    });
    source.names.sort();
}

/// A narrated line of `topic`: said by the merchant, while `RtResult` is
/// `step` when given; `picture` swapped in by its own result script.
fn line(n: u32, topic: u32, step: Option<f64>, text: &str, picture: Option<&str>) -> SourceInfo {
    let mut conditions = vec![
        SourceCondition::literal(72, "==", 1.0)
            .with_form(key(f::MERCHANT))
            .on(0, None),
    ];
    conditions
        .extend(step.map(|v| SourceCondition::literal(74, "==", v).with_form(key(f::RESULT))));
    SourceInfo {
        topic: key(topic),
        quest: Some(key(f::QUEST)),
        order: (0, u64::from(n)),
        info_type: 0,
        next_speaker: 0,
        flags: 0,
        speaker: None,
        prompt: None,
        responses: vec![SourceResponse {
            number: 1,
            emotion_type: 0,
            emotion_value: 0,
            text: text.to_owned(),
        }],
        conditions,
        choices: Vec::new(),
        link_from: Vec::new(),
        add_topics: Vec::new(),
        begin: picture.map(|p| SourceBody {
            source: format!("SwapTexture RtGuardRef \"##GS01:0\" \"{p}\"\n"),
            vars: Vec::new(),
            references: Vec::new(),
        }),
        end: None,
        challenge: None,
        label: None,
        knam: None,
        knam_sig: None,
        follow_up: Vec::new(),
    }
}

fn ending(source: &mut SimSource) {
    if let Some(q) = source.quests.get_mut(&key(f::QUEST)) {
        q.flags = 1;
    }
    for (form, editor_id) in [
        (INTRO, "RtEndIntro"),
        (TOPIC_A, "RtEndA"),
        (TOPIC_B, "RtEndB"),
        (TOPIC_C, "RtEndC"),
    ] {
        name(source, form, "DIAL", editor_id);
        source.topics.insert(
            key(form),
            SourceTopic {
                editor_id: Some(editor_id.to_owned()),
                name: None,
                topic_type: 0,
                flags: 0,
                priority: 50.0,
            },
        );
    }
    for (form, info) in [
        (
            0x8C0,
            line(0, INTRO, None, "{Narration}Once upon a  time.", None),
        ),
        (
            0x8C1,
            line(
                1,
                TOPIC_A,
                Some(5.0),
                "The first ending.",
                Some("interface\\endgame\\endscrn_a1"),
            ),
        ),
        (0x8C2, line(2, TOPIC_A, None, "The other ending.", None)),
        (0x8C3, line(3, TOPIC_B, None, "And then it ended.", None)),
        (0x8C4, line(4, TOPIC_C, None, "A word about A.", None)),
    ] {
        source.infos.insert(key(form), info);
    }
}

fn built() -> Built {
    rt_support::build_with(SCRIPT, |s, _| ending(s))
}

fn slot_global(built: &Built, topic: u32) -> usize {
    let endings = &built.module.endings;
    let slot = endings.chains[0]
        .slots
        .iter()
        .find(|s| s.topic == SimId::of(SimKind::Topic, &key(topic)))
        .expect("the slot");
    built.global(&slot.global)
}

#[test]
fn an_ending_chain_is_found_from_its_say_to_done_blocks() {
    let built = built();
    let endings = &built.module.endings;
    assert_eq!(endings.chains.len(), 1, "one chain: {endings:?}");
    let chain = &endings.chains[0];
    assert_eq!(chain.start, SimId::of(SimKind::Topic, &key(INTRO)));
    let slots: Vec<_> = chain.slots.iter().map(|s| s.editor_id.as_str()).collect();
    assert_eq!(
        slots,
        ["RtEndIntro", "RtEndA", "RtEndC", "RtEndB"],
        "each after what leads to it"
    );
    let pictures: Vec<Vec<Option<&str>>> = chain
        .slots
        .iter()
        .map(|s| s.lines.iter().map(|l| l.picture.as_deref()).collect())
        .collect();
    assert_eq!(
        pictures,
        [
            vec![None],
            vec![
                Some("interface/endgame/endscrn_a1"),
                Some("interface/endgame/endscrn_a")
            ],
            vec![None],
            vec![Some("interface/endgame/endscrn_b")],
        ]
    );
    assert_eq!(endings.binks.len(), 1);
    assert_eq!(endings.binks[0].file, "b02.bik");
}

#[test]
fn the_chain_start_picks_each_slot_line_then_requests_the_slideshow() {
    let built = built();
    // At 6 the intro leads to B alone: A and what only A leads to stay out.
    for (step, a, c) in [(5, 1, 1), (0, 2, 1), (6, 0, 0)] {
        let (mut world, mut merchant) = built.run_merchant();
        world.globals[built.global(&SimId::of(SimKind::Global, &key(f::RESULT)))] = step;
        world.globals[built.global(&SimId::of(SimKind::Global, &key(f::RESULT2)))] = 7;
        built.tick(&mut world, &mut merchant);
        assert_eq!(
            world.globals[slot_global(&built, INTRO)],
            1,
            "the intro's one line"
        );
        assert_eq!(
            world.globals[slot_global(&built, TOPIC_A)],
            a,
            "topic A's first line that holds (RtResult {step})"
        );
        assert_eq!(world.globals[slot_global(&built, TOPIC_C)], c, "at {step}");
        assert_eq!(world.globals[slot_global(&built, TOPIC_B)], 1);
        assert_eq!(world.calls_of("endgame_slideshow").len(), 1);
    }
}

#[test]
fn a_played_video_sets_its_flag_and_exit_game_shows_the_slides() {
    let built = built();
    let (mut world, mut merchant) = built.run_merchant();
    let flag = built.global(&built.module.endings.binks[0].global);
    assert_eq!(world.globals[flag], 0);
    world.globals[built.global(&SimId::of(SimKind::Global, &key(f::RESULT2)))] = 9;
    built.tick(&mut world, &mut merchant);
    assert_eq!(world.globals[flag], 1);
    assert_eq!(world.calls_of("endgame_slideshow").len(), 1);
}

#[test]
fn the_slides_table_and_subtitles_are_written_in_show_order() {
    let built = built();
    let files = &built.out.lowered.files;
    let table = String::from_utf8(files["data/endgame.txt"].clone()).expect("text");
    let rows: Vec<Vec<String>> = table
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| l.split(", ").map(str::to_owned).collect())
        .collect();
    let global = |topic| slot_global(&built, topic).to_string();
    let bink = built
        .global(&built.module.endings.binks[0].global)
        .to_string();
    let expected: Vec<Vec<String>> = [
        (global(INTRO), "1", "ends001", "endn001"),
        (global(TOPIC_A), "1", "ends002", "endn002"),
        (global(TOPIC_A), "2", "ends003", "endn003"),
        (global(TOPIC_C), "1", "ends001", "endn004"),
        (global(TOPIC_B), "1", "ends004", "endn005"),
        (bink, "1", "ends005", "endn006"),
    ]
    .into_iter()
    .map(|(g, v, a, n)| vec![g, v.to_owned(), a.to_owned(), n.to_owned()])
    .collect();
    assert_eq!(rows, expected);
    assert_eq!(
        files["text/english/cuts/endn001.txt"],
        b"1:Once upon a time.\n".to_vec(),
        "the stage direction left out, spaces folded"
    );
    assert!(
        !files.contains_key("text/english/cuts/endn006.txt"),
        "a video has no subtitles"
    );
}
