//! Programs that would not fit the engine's value stack (contracts 11.13):
//! a dialogue topic with so many candidate INFOs that its plain selection
//! procedure holds more values than a procedure may, compiled as compact
//! code (each condition test frees its temporaries), which picks the same
//! line as the selection rule for several condition states and passes the
//! engine's loader and stack model; a small program is unchanged; and a
//! program that cannot fit at all falls back alone, counted and named,
//! with the rest of the layer written. Hand-built IR, run in the VM.

mod support;

use std::collections::BTreeMap;

use support::{Instance, World, load_messages};
use transpile::ir::{
    Actor, ActorKind, BaseFiles, BinOp, CmpOp, Cond, Dialogue, DialogueCounts, Expr, FormKey,
    Global, GlobalPurpose, Info, InfoFlags, Module, Node, Pick, Response, SimConfig, SimId,
    SimKind, SpeakerSet, SpeakerTopic, Text, TextId, TextRole, Topic, TopicKind, VarRef, VarTy,
};
use transpile::lower;

fn key(id: u32) -> FormKey {
    FormKey::new("fit.esm", id)
}

fn text(module: &mut Module, owner: &SimId, source: &str) -> TextId {
    module.texts.push(Text {
        owner: owner.clone(),
        source: source.into(),
        role: TextRole::Response,
    });
    TextId(module.texts.len() as u32 - 1)
}

/// The two globals the conditions read: `A` (index 0) and `B` (index 1).
fn global(n: u32) -> SimId {
    SimId::of(SimKind::Global, &key(0x900 + n))
}

/// `A / B == k`: a division by a variable takes a frame temporary (its
/// zero test), so each candidate's condition costs one in plain code.
fn quotient_is(k: i32) -> Cond {
    Cond::Cmp {
        lhs: Expr::Binary(
            BinOp::Div,
            Box::new(Expr::Var(VarRef::Global(global(0)))),
            Box::new(Expr::Var(VarRef::Global(global(1)))),
        ),
        op: CmpOp::Eq,
        rhs: Expr::Int(k),
    }
}

/// One speaker whose greeting is one random group of `n` INFOs; INFO `k`
/// (from 1) says "Line k." when `A / B == k`.
fn module(n: u32) -> Module {
    let mut m = Module::default();
    let speaker = key(0x10);
    let topic = SimId::of(SimKind::Topic, &key(0x20));
    let quest = SimId::of(SimKind::Quest, &key(0x30));
    for g in 0..2 {
        m.globals.insert(
            global(g),
            Global {
                id: global(g),
                purpose: GlobalPurpose::Glob,
                name: format!("G{g}"),
                ty: VarTy::Int,
                initial: 0,
            },
        );
    }
    let infos: Vec<FormKey> = (0..n).map(|i| key(0x1000 + i)).collect();
    for (i, form) in infos.iter().enumerate() {
        let id = SimId::of(SimKind::Info, form);
        let t = text(&mut m, &id, &format!("Line {}.", i + 1));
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
                    random_end: i + 1 == infos.len(),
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
    m.actors.insert(
        speaker.clone(),
        Actor {
            base: speaker.clone(),
            editor_id: Some("FitSpeaker".into()),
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
            condition: quotient_is(i as i32 + 1),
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
            editor_id: "FitSpeaker".into(),
            nodes,
            topics: BTreeMap::from([(
                topic.clone(),
                SpeakerTopic {
                    topic: topic.clone(),
                    picks: vec![Pick::Random((1..=n).collect())],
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

const PROGRAM: &str = "scripts/md000001.int";
const MESSAGES: &str = "text/english/dialog/md000001.msg";

/// The greeting said with `A` and `B` set (and `draw` queued for the
/// random group), or `None` when the talk said no line of the topic.
fn greeting(files: &BTreeMap<String, Vec<u8>>, a: i32, b: i32, draw: i32) -> Option<String> {
    let mut world = World::new(2, 17);
    world.globals[0] = a;
    world.globals[1] = b;
    world.self_obj = 50;
    load_messages(&mut world, 1, &files[MESSAGES]);
    // Loading runs the engine's loader and stack model on the program.
    let mut speaker = Instance::load("md000001.int", &files[PROGRAM], &mut world);
    world.randoms.push_back(draw);
    speaker.call(&mut world, "talk_p_proc");
    world
        .replies()
        .first()
        .filter(|r| r.starts_with("Line "))
        .cloned()
}

#[test]
fn a_topic_with_too_many_candidates_compiles_compact_and_picks_by_the_rule() {
    let n = 200;
    let out =
        lower(&module(n), &BaseFiles::default(), &SimConfig::default()).expect("the layer lowers");
    assert!(
        out.diagnostics
            .iter()
            .all(|d| !d.message.contains("fell back")),
        "{:?}",
        out.diagnostics
    );
    let source = &out.files[PROGRAM];
    assert!(!source.is_empty());
    // The rule: the one candidate whose condition holds is said; none, no
    // line of the topic.
    for (a, b, want) in [
        (1, 1, Some(1)),
        (300, 2, Some(150)),
        (200, 1, Some(200)),
        (17, 1, Some(17)),
        (0, 1, None),
        (999, 1, None),
        // B == 0: the division reads 0 (the zero test), nothing passes.
        (5, 0, None),
    ] {
        assert_eq!(
            greeting(&out.files, a, b, 1),
            want.map(|k| format!("Line {k}.")),
            "A = {a}, B = {b}"
        );
    }
}

#[test]
fn the_compact_selection_says_what_the_plain_one_says_where_both_fit() {
    // 60 candidates fit in plain code (one temporary each, twice over
    // the group: about 120 values); the same topic made compact must say
    // the same lines. The plain program is compiled as before.
    let small = lower(&module(60), &BaseFiles::default(), &SimConfig::default()).unwrap();
    let again = lower(&module(60), &BaseFiles::default(), &SimConfig::default()).unwrap();
    assert_eq!(small.files[PROGRAM], again.files[PROGRAM], "deterministic");
    let big = lower(&module(200), &BaseFiles::default(), &SimConfig::default()).unwrap();
    for (a, b) in [(1, 1), (30, 1), (120, 2), (60, 1), (0, 1), (0, 0)] {
        assert_eq!(
            greeting(&small.files, a, b, 1),
            greeting(&big.files, a, b, 1),
            "A = {a}, B = {b}"
        );
    }
}

/// The SHA-256 of a byte string, as lowercase hex.
fn sha256(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn a_program_that_fits_compiles_to_the_bytes_it_had_before_the_stack_rule() {
    // Pinned from the generator before compact code and the stack bound
    // existed, and again when a person's locals moved up by four (contracts
    // 14.63; nothing else changed): a program that fits is generated once,
    // as plain code.
    for (n, want) in [(3, SMALL_3), (60, SMALL_60)] {
        let out = lower(&module(n), &BaseFiles::default(), &SimConfig::default()).unwrap();
        assert_eq!(sha256(&out.files[PROGRAM]), want, "{n} candidates");
    }
}

const SMALL_3: &str = "678cc8a4dff4af5305b9f40b80dc938fd3df5f29e1321a28513f06ccfa69f06e";
const SMALL_60: &str = "46ad655ee87b434b8cde948a3128b52d87edfc3c857de809748084dca5c90bb1";

/// One speaker: the greeting ("Line 1."); a top-level topic "Persuade"
/// whose first INFO is a speech challenge failing into that same topic (so
/// its failure picks the challenge again), and whose second says "No.".
fn cyclic_challenge_module() -> Module {
    use transpile::ir::{FailureRoute, HubEntry, Remember, Skill, SkillCheck, once_sub};
    let mut m = module(1);
    let speaker = key(0x10);
    let quest = SimId::of(SimKind::Quest, &key(0x30));
    let ask = SimId::of(SimKind::Topic, &key(0x50));
    let challenge = SimId::of(SimKind::Info, &key(0x51));
    let refusal = SimId::of(SimKind::Info, &key(0x52));
    let prompt = text(&mut m, &ask, "Persuade");
    for (id, line, check) in [
        (
            &challenge,
            "Fine, you win.",
            Some(SkillCheck::Percent {
                skill: Skill::Speech,
                difficulty: 1,
                label: None,
                failure: FailureRoute::SharedTopic(ask.clone()),
                remember: Remember::Forever,
            }),
        ),
        (&refusal, "No.", None),
    ] {
        let t = text(&mut m, id, line);
        m.infos.insert(
            id.clone(),
            Info {
                id: id.clone(),
                topic: ask.clone(),
                quest: quest.clone(),
                speakers: SpeakerSet::Any,
                condition: Cond::True,
                flags: InfoFlags::default(),
                responses: vec![Response {
                    number: 1,
                    text: t,
                    emotion: (0, 0),
                }],
                prompt: Some(prompt),
                choices: Vec::new(),
                link_from: Vec::new(),
                add_topics: Vec::new(),
                follow_ups: Vec::new(),
                begin: None,
                end: None,
                check,
            },
        );
    }
    for sub in [once_sub::ATTEMPTED, once_sub::PASSED] {
        let id = challenge.with_sub(sub);
        m.globals.insert(
            id.clone(),
            Global {
                id,
                purpose: GlobalPurpose::OnceFlag,
                name: format!("CH{sub}"),
                ty: VarTy::Int,
                initial: 0,
            },
        );
    }
    m.topics.insert(
        ask.clone(),
        Topic {
            id: ask.clone(),
            editor_id: "FitPersuade".into(),
            kind: TopicKind::Topic,
            name: Some(prompt),
            priority: 0.0,
            top_level: true,
            infos: vec![challenge.clone(), refusal.clone()],
        },
    );
    let dialogue = m.dialogues.get_mut(&speaker).unwrap();
    // The greeting (ordinal 1) always says "Line 1.".
    dialogue.nodes[0].condition = Cond::True;
    for (ordinal, info) in [(2, &challenge), (3, &refusal)] {
        dialogue.nodes.push(Node {
            ordinal,
            info: info.clone(),
            topic: ask.clone(),
            condition: Cond::True,
            prompt: Some(prompt),
            choices: Vec::new(),
            failure: (ordinal == 2).then(|| ask.clone()),
            follow_ups: Vec::new(),
        });
    }
    dialogue.topics.insert(
        ask.clone(),
        SpeakerTopic {
            topic: ask.clone(),
            picks: vec![Pick::Info(2), Pick::Info(3)],
        },
    );
    dialogue.hub = vec![HubEntry {
        topic: ask,
        given: None,
    }];
    m
}

#[test]
fn a_challenge_failing_into_itself_says_its_line_without_a_new_roll() {
    let module = cyclic_challenge_module();
    let out = lower(&module, &BaseFiles::default(), &SimConfig::default()).unwrap();
    assert!(
        out.diagnostics
            .iter()
            .all(|d| !d.message.contains("fell back")),
        "{:?}",
        out.diagnostics
    );
    let mut world = World::new(module.globals.len(), 17);
    world.self_obj = 50;
    load_messages(&mut world, 1, &out.files[MESSAGES]);
    // Loading runs the engine's loader and stack model.
    let mut speaker = Instance::load("md000001.int", &out.files[PROGRAM], &mut world);
    assert!(speaker.has("say_f"), "the no-roll dispatcher");
    speaker.call(&mut world, "talk_p_proc");
    assert_eq!(world.replies()[0], "Line 1.");
    // Speech 0: the roll fails; the failure topic picks the challenge,
    // whose line is said without rolling again (no endless calls).
    world.transcript.clear();
    speaker.choose_text(&mut world, "Persuade");
    assert_eq!(world.replies(), ["Fine, you win."]);
}
