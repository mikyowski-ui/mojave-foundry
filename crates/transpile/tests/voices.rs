//! Talking activators that speak for a person (`transpile::voices`,
//! contracts 14.137), lowered and run in the engine's VM with the runtime
//! test host.
//!
//! Two intercoms of one base; the merchant and the guard have lines for an
//! intercom and lines for their own mouth. Each line's begin script puts its
//! number into `RtResult`. Everything is invented.

mod rt_support;

use rt_support::{Built, DUDE, Instance, World, f, key};
use transpile::actor_state::{ACTIVATION_AV, av_global};
use transpile::ir::{
    BaseFiles, FormKey, PlacedKind, PlacedObject, RefExpr, SimConfig, SimId, SimKind,
};
use transpile::source::{
    SimSource, SourceBase, SourceBody, SourceCondition, SourceInfo, SourceName, SourceRef,
    SourceResponse, SourceScript, SourceTopic,
};
use transpile::voices::{VOICE_AV, now_global};

const COM: u32 = 0x900;
const COM_SCRIPT: u32 = 0x901;
const R_COM: u32 = 0xC10;
const R_COM2: u32 = 0xC11;
const O_COM: u32 = 60;
const O_COM2: u32 = 61;
const COM_HEX: i32 = 20_120;
const COM2_HEX: i32 = 22_120;
const GREETING: u32 = 0x8B0;
const ASKED: u32 = 0x8B1;

/// `IsActorTalkingThroughActivator`.
const THROUGH: u16 = 430;

fn name(source: &mut SimSource, form: u32, sig: &str, editor_id: &str) {
    source.names.push(SourceName {
        form: key(form),
        sig: sig.to_owned(),
        editor_id: editor_id.to_owned(),
    });
    source.names.sort();
}

fn is_id(base: u32) -> SourceCondition {
    SourceCondition::literal(72, "==", 1.0).with_form(key(base))
}

fn body(source: &str) -> SourceBody {
    SourceBody {
        source: source.to_owned(),
        vars: Vec::new(),
        references: Vec::new(),
    }
}

fn line(source: &mut SimSource, n: u32, topic: u32, flags: u16, conditions: Vec<SourceCondition>) {
    let info = SourceInfo {
        topic: key(topic),
        quest: Some(key(f::QUEST)),
        order: (0, u64::from(n)),
        info_type: 0,
        next_speaker: 0,
        flags,
        speaker: None,
        prompt: None,
        responses: vec![SourceResponse {
            number: 1,
            emotion_type: 0,
            emotion_value: 0,
            text: format!("Line {n}."),
        }],
        conditions,
        choices: Vec::new(),
        link_from: Vec::new(),
        add_topics: Vec::new(),
        begin: Some(body(&format!("set RtResult to {n}\n"))),
        end: None,
        challenge: None,
        label: None,
        knam: None,
        knam_sig: None,
        follow_up: Vec::new(),
    };
    source.infos.insert(key(0x8B8 + n), info);
}

/// The intercoms with `script`, and the merchant whose program runs
/// `merchant`.
fn build(script: &str, merchant: &str, edit: impl FnOnce(&mut SimSource)) -> Built {
    let (mut source, mut slice) = rt_support::source(merchant);
    source.quests.get_mut(&key(f::QUEST)).unwrap().flags = 1;
    name(&mut source, COM, "TACT", "RtCom");
    name(&mut source, COM_SCRIPT, "SCPT", "RtComScript");
    name(&mut source, R_COM, "REFR", "RtComRef");
    name(&mut source, GREETING, "DIAL", "GREETING");
    name(&mut source, ASKED, "DIAL", "RtAsked");
    for (form, id) in [(GREETING, "GREETING"), (ASKED, "RtAsked")] {
        source.topics.insert(
            key(form),
            SourceTopic {
                editor_id: Some(id.to_owned()),
                name: None,
                topic_type: 0,
                flags: 0,
                priority: 50.0,
            },
        );
    }
    let through = |v: f64| SourceCondition::literal(THROUGH, "==", v);
    line(
        &mut source,
        1,
        GREETING,
        0,
        vec![is_id(f::MERCHANT), through(1.0)],
    );
    line(
        &mut source,
        2,
        GREETING,
        0,
        vec![is_id(f::MERCHANT), through(0.0)],
    );
    line(
        &mut source,
        3,
        GREETING,
        0,
        vec![is_id(f::GUARD), through(1.0)],
    );
    line(&mut source, 4, ASKED, 0, vec![is_id(f::MERCHANT)]);
    source.scripts.insert(
        key(COM_SCRIPT),
        SourceScript {
            editor_id: Some("RtComScript".to_owned()),
            script_type: 0,
            body: body(&format!("scn RtComScript\n{script}")),
        },
    );
    source.bases.insert(
        key(COM),
        SourceBase {
            sig: "TACT".to_owned(),
            editor_id: Some("RtCom".to_owned()),
            script: Some(key(COM_SCRIPT)),
        },
    );
    source.base_scripts.insert(key(COM), key(COM_SCRIPT));
    for (form, id, hex, named) in [
        (R_COM, O_COM, COM_HEX, Some("RtComRef".to_owned())),
        (R_COM2, O_COM2, COM2_HEX, None),
    ] {
        source.refs.insert(
            key(form),
            SourceRef {
                sig: "REFR".to_owned(),
                editor_id: named,
                base: Some(key(COM)),
                linked_ref: None,
                enable_parent: None,
                initially_disabled: false,
                persistent: true,
                lock: None,
                cell: None,
                grid_cell: None,
            },
        );
        source.ref_bases.insert(key(form), key(COM));
        slice.placement.objects.push(PlacedObject {
            map: rt_support::MAP.to_owned(),
            map_number: 1,
            hex: hex as u32,
            kind: PlacedKind::Scenery,
            object_id: Some(id),
            pid: Some(0x0200_0060),
            reference: Some(key(form)),
            base: Some(key(COM)),
            ..PlacedObject::default()
        });
    }
    edit(&mut source);
    let mut facts = rt_support::facts(&slice);
    facts
        .base_scripts
        .insert(key(COM), SimId::of(SimKind::Script, &key(COM_SCRIPT)));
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

fn world(built: &Built) -> World {
    let mut world = World::new(&built.module, 40);
    for (id, hex) in [(O_COM, COM_HEX), (O_COM2, COM2_HEX)] {
        world.objects.insert(
            id,
            rt_support::Obj {
                pid: 0x0200_0060,
                hex,
                ..rt_support::Obj::default()
            },
        );
    }
    world
}

/// Runs `procedure` of the intercom `me` and says which line was said and
/// whether a talk opened.
fn run(built: &Built, world: &mut World, me: u32, procedure: &str) -> (i32, bool) {
    let plan = built.program("object", COM);
    world.self_obj = me;
    world.source_obj = DUDE;
    let mut com = Instance::load(&plan.stem, built.bytes(plan), world);
    world.globals[built.result(1)] = 0;
    let before = world.calls_of("start_gdialog").len();
    com.call(world, procedure);
    (
        world.globals[built.result(1)],
        world.calls_of("start_gdialog").len() > before,
    )
}

const GIVES_ITSELF: &str =
    "begin OnActivate\nSetTalkingActivatorActor RtMerchantRef\nActivate\nend\n";

#[test]
fn an_intercom_says_its_person_s_lines_for_an_intercom() {
    let built = build(GIVES_ITSELF, "set s to 0\n", |_| {});
    let mut w = world(&built);
    let voice = |r: u32| built.global(&av_global(&key(r), VOICE_AV));
    // In a fight using it does nothing, its blocks do not run either.
    w.combat = true;
    assert_eq!(run(&built, &mut w, O_COM, "use_p_proc"), (0, false));
    assert_eq!(w.globals[voice(R_COM)], 0);
    w.combat = false;
    assert_eq!(run(&built, &mut w, O_COM, "use_p_proc"), (1, true));
    // The voice is this intercom's alone.
    assert_eq!(w.globals[voice(R_COM)], 1);
    assert_eq!(w.globals[voice(R_COM2)], 0);
    // Face to face the merchant keeps his other line, and never says the
    // intercom's.
    let own = &built.module.dialogues[&key(f::MERCHANT)];
    let says = |n: u32| own.nodes.iter().any(|d| d.info.form == key(0x8B8 + n));
    assert_eq!([says(1), says(2), says(3)], [false, true, false]);
}

#[test]
fn the_voice_is_the_one_set_last_and_none_is_silence() {
    // The merchant's program gives the first intercom a voice: RtResult2
    // says whose.
    let built = build(
        "begin OnActivate\nActivate\nend\n",
        "if RtResult2 == 1\nRtComRef.SetTalkingActivatorActor RtMerchantRef\n\
         elseif RtResult2 == 2\nRtComRef.SetTalkingActivatorActor RtGuardRef\n\
         elseif RtResult2 == 3\nRtComRef.SetTalkingActivatorActor\nendif\n",
        |_| {},
    );
    let mut w = world(&built);
    assert_eq!(
        run(&built, &mut w, O_COM, "use_p_proc"),
        (0, false),
        "none yet"
    );
    for (whose, said) in [
        (1, (1, true)),
        (2, (3, true)),
        (1, (1, true)),
        (3, (0, false)),
    ] {
        let (mut m, mut merchant) = built.run_merchant();
        m.globals = w.globals.clone();
        m.globals[built.result(2)] = whose;
        built.tick(&mut m, &mut merchant);
        // Another visit to the map: only the globals are left.
        w = world(&built);
        w.globals = m.globals.clone();
        assert_eq!(
            run(&built, &mut w, O_COM, "use_p_proc"),
            said,
            "voice {whose}"
        );
        // The talk over, nobody speaks; the intercom keeps its voice.
        assert_eq!(w.globals[built.global(&now_global())], 0);
        assert_eq!(
            w.globals[built.global(&av_global(&key(R_COM), VOICE_AV))],
            whose % 3
        );
        assert_eq!(run(&built, &mut w, O_COM2, "use_p_proc"), (0, false));
    }
}

/// What the merchant's program leaves behind, read by the first intercom on
/// its next map update.
fn asked(ask: &str, script: &str) -> (i32, bool) {
    let built = build(
        script,
        &format!(
            "if s == 0\nset s to 1\nRtComRef.SetTalkingActivatorActor RtMerchantRef\n{ask}\nendif\n"
        ),
        |_| {},
    );
    let (mut m, mut merchant) = built.run_merchant();
    built.tick(&mut m, &mut merchant);
    let mut w = world(&built);
    w.globals = m.globals.clone();
    assert_eq!(
        run(&built, &mut w, O_COM2, "map_update_p_proc"),
        (0, false),
        "not the other"
    );
    // In a fight the request waits.
    w.combat = true;
    assert_eq!(run(&built, &mut w, O_COM, "map_update_p_proc"), (0, false));
    w.combat = false;
    let said = run(&built, &mut w, O_COM, "map_update_p_proc");
    let mailbox = built.global(&av_global(&key(R_COM), ACTIVATION_AV));
    assert_eq!(w.globals[mailbox], 0, "answered once");
    assert_eq!(run(&built, &mut w, O_COM, "map_update_p_proc"), (0, false));
    said
}

#[test]
fn a_script_s_request_opens_the_talk() {
    let quiet = "begin GameMode\nend\n";
    assert_eq!(asked("RtComRef.StartConversation player", quiet), (1, true));
    assert_eq!(
        asked("RtComRef.StartConversation player GREETING", quiet),
        (1, true)
    );
    assert_eq!(
        asked("RtComRef.StartConversation player RtAsked", quiet),
        (4, true)
    );
    // The player has no lines: his request is the other's.
    assert_eq!(asked("player.StartConversation RtComRef", quiet), (1, true));
    // `Activate player`: its default action, whatever its blocks do; with
    // the flag they decide.
    assert_eq!(asked("RtComRef.Activate player", quiet), (1, true));
    assert_eq!(
        asked("RtComRef.Activate player", "begin OnActivate\nend\n"),
        (1, true),
        "past its blocks"
    );
    assert_eq!(
        asked("RtComRef.Activate player 1", "begin OnActivate\nend\n"),
        (0, false),
        "its block keeps it silent"
    );
    assert_eq!(
        asked(
            "RtComRef.Activate player",
            "begin OnActivate\nActivate\nend\n"
        ),
        (1, true)
    );
}

#[test]
fn a_line_said_once_is_the_person_s() {
    // Line 5 comes before the others, has no word on intercoms and is said
    // once: both have it, and one flag.
    let built = build(GIVES_ITSELF, "set s to 0\n", |source| {
        line(source, 5, GREETING, 4, vec![is_id(f::MERCHANT)]);
        source.infos.get_mut(&key(0x8B8 + 5)).unwrap().order = (0, 0);
    });
    let mut w = world(&built);
    assert_eq!(run(&built, &mut w, O_COM, "use_p_proc"), (5, true));
    assert_eq!(run(&built, &mut w, O_COM, "use_p_proc"), (1, true));
    let info = SimId::of(SimKind::Info, &key(0x8B8 + 5));
    let once = built.global(&transpile::numbering::derived::say_once(&info));
    assert_eq!(w.globals[once], 1);
    let own: &FormKey = &key(f::MERCHANT);
    assert!(
        built.module.dialogues[own]
            .nodes
            .iter()
            .any(|n| n.info == info)
    );
}

#[test]
fn the_person_s_state_is_read_from_the_person() {
    let built = build(GIVES_ITSELF, "set s to 0\n", |source| {
        // GetDead == 0, on the subject.
        source
            .infos
            .get_mut(&key(0x8B8 + 1))
            .unwrap()
            .conditions
            .push(SourceCondition::literal(46, "==", 0.0));
    });
    let node = built.module.dialogues[&key(COM)]
        .nodes
        .iter()
        .find(|n| n.info.form == key(0x8B8 + 1))
        .expect("the intercom's line");
    let person = format!("{:?}", RefExpr::Placed(key(f::R_MERCHANT)));
    assert!(
        format!("{:?}", node.condition).contains(&person),
        "{:?}",
        node.condition
    );
}

#[test]
fn one_nobody_gives_a_voice_stays_an_object() {
    let built = build(
        "begin OnActivate\nset RtResult to 9\nend\n",
        "set s to 0\n",
        |_| {},
    );
    assert!(built.module.talkers.is_empty());
    assert!(!built.module.dialogues.contains_key(&key(COM)));
    assert!(
        !built
            .module
            .globals
            .values()
            .any(|g| g.name.contains("VOICE"))
    );
}

#[test]
fn one_with_a_line_of_its_own_says_it_in_the_person_s_voice() {
    // Line 6 names the intercom itself, as a refusal at a gate does.
    let gate = |source: &mut SimSource| {
        line(source, 6, GREETING, 4, vec![is_id(COM)]);
        source.infos.get_mut(&key(0x8B8 + 6)).unwrap().order = (0, 0);
    };
    let built = build(GIVES_ITSELF, "set s to 0\n", gate);
    let mut w = world(&built);
    assert_eq!(run(&built, &mut w, O_COM, "use_p_proc"), (6, true));
    assert_eq!(run(&built, &mut w, O_COM, "use_p_proc"), (1, true));
    // A person with no line for an intercom does not speak through one that
    // has lines of its own (a radio on which a chief's tapes are heard).
    let built = build(GIVES_ITSELF, "set s to 0\n", |source| {
        gate(source);
        source.infos.remove(&key(0x8B8 + 1));
    });
    assert!(built.module.talkers.is_empty());
}
