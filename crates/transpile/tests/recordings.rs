//! Recordings with a result script and carried notes (contracts 14.111):
//! the item watcher opens a recording once by itself when the player gains
//! it, runs its line's result script once, and opens a carried note he
//! uses. Synthetic data, run in the VM.

mod rt_support;

use rt_support::{Built, DUDE, Instance, World, build_with, f, key};
use transpile::ir::{SimId, SimKind};
use transpile::item_events::{ITEM_USED, USE_HOOK};
use transpile::lowered::ProgramPlan;
use transpile::recordings::{PLAYED, SHOWN, played_global};
use transpile::source::{
    SourceBody, SourceCondition, SourceInfo, SourceName, SourceNote, SourceResponse, SourceTopic,
};

/// The recording (its item takes the armour's PID here) and a plain note
/// (the misc item's).
const TAPE: u32 = 0x870;
const PLAIN: u32 = 0x871;
const TOPIC: u32 = 0x872;
const LINE: u32 = 0x873;
/// A voice nobody placed has.
const VOICE: u32 = 0x874;

/// The merchant's code gives the tape or the plain note, as `RtResult2`
/// says; the tape's line adds 1 to `RtResult`. `topic` is the topic's
/// editor id, `items` whether the notes are items.
fn world(topic: &str, items: bool) -> Built {
    build_with(
        "if RtResult2 == 1\nplayer.AddNote RtTape\nelseif RtResult2 == 2\n\
         player.AddNote RtPlain\nendif\n",
        |s, facts| {
            for (form, sig, name) in [
                (TAPE, "NOTE", "RtTape"),
                (PLAIN, "NOTE", "RtPlain"),
                (TOPIC, "DIAL", topic),
                (VOICE, "NPC_", "RtVoice"),
            ] {
                s.names.push(SourceName {
                    form: key(form),
                    sig: sig.to_owned(),
                    editor_id: name.to_owned(),
                });
            }
            s.names.sort();
            for (form, name, note_type) in [(TAPE, "RtTape", 3), (PLAIN, "RtPlain", 1)] {
                s.notes.insert(
                    key(form),
                    SourceNote {
                        editor_id: Some(name.to_owned()),
                        title: Some(name.to_owned()),
                        note_type,
                        text: (note_type == 1).then(|| "Plain.".to_owned()),
                        topic: (note_type == 3).then(|| key(TOPIC)),
                        sound: None,
                        texture: None,
                    },
                );
            }
            s.voice_lines.insert(key(TOPIC), vec!["Entry.".to_owned()]);
            s.topics.insert(
                key(TOPIC),
                SourceTopic {
                    editor_id: Some(topic.to_owned()),
                    name: None,
                    topic_type: 0,
                    flags: 0,
                    priority: 50.0,
                },
            );
            s.infos.insert(
                key(LINE),
                SourceInfo {
                    topic: key(TOPIC),
                    quest: Some(key(f::QUEST)),
                    order: (0, 1),
                    info_type: 0,
                    next_speaker: 0,
                    flags: 0,
                    speaker: None,
                    prompt: None,
                    responses: vec![SourceResponse {
                        number: 1,
                        emotion_type: 0,
                        emotion_value: 0,
                        text: "Entry.".to_owned(),
                    }],
                    conditions: vec![SourceCondition::literal(72, "==", 1.0).with_form(key(VOICE))],
                    choices: Vec::new(),
                    link_from: Vec::new(),
                    add_topics: Vec::new(),
                    begin: None,
                    end: Some(SourceBody {
                        source: "set RtResult to RtResult + 1\n".to_owned(),
                        vars: Vec::new(),
                        references: Vec::new(),
                    }),
                    challenge: None,
                    label: None,
                    knam: None,
                    knam_sig: None,
                    follow_up: Vec::new(),
                },
            );
            if items {
                facts.pids.insert(key(TAPE), rt_support::pid(f::ARMOR));
                facts.pids.insert(key(PLAIN), rt_support::pid(f::MISC));
            }
        },
    )
}

struct Play {
    built: Built,
    world: World,
    watcher: Instance,
}

fn plan(built: &Built) -> Option<&ProgramPlan> {
    built.out.plan.programs.iter().find(|p| p.kind == "items")
}

impl Play {
    fn new(items: bool) -> Self {
        let built = world("RtTapeEntry", items);
        let plan = plan(&built).expect("the item watcher");
        let mut world = World::new(&built.module, 0);
        let watcher = Instance::load(&plan.stem, built.bytes(plan), &mut world);
        Self {
            built,
            world,
            watcher,
        }
    }
    fn poll(&mut self, closes: i32) {
        self.world.reader_results = [closes].into();
        self.watcher.call(&mut self.world, "start");
        self.world.reader_results.clear();
    }
    fn global(&self, id: &SimId) -> i32 {
        self.world.globals[self.built.global(id)]
    }
    fn has(&mut self, note: u32) {
        let g = self.built.global(&note_id(note));
        self.world.globals[g] = 1;
    }
    /// The script's runs, the readers opened, the recording's state.
    fn state(&self) -> (i32, usize, i32) {
        (
            self.world.globals[self.built.result(1)],
            self.world.readers_opened.len(),
            self.global(&played_global(&note_id(TAPE))),
        )
    }
    /// The player's use of a carried item; the hook's return.
    fn use_item(&mut self, item: u32) -> Option<i32> {
        self.world.hook_args = vec![DUDE as i32, item as i32];
        self.world.hook_returns.clear();
        self.watcher.call(&mut self.world, ITEM_USED);
        self.world.hook_returns.get(&0).copied()
    }
}

fn note_id(note: u32) -> SimId {
    SimId::of(SimKind::Note, &key(note))
}

#[test]
fn a_gained_recording_opens_once_and_its_script_runs_once() {
    // Given by a script; it is no item.
    let mut play = Play::new(false);
    play.poll(1);
    assert_eq!(play.state(), (0, 0, 0), "nothing before he has it");
    play.has(TAPE);
    play.poll(1);
    assert_eq!(play.state(), (1, 1, PLAYED));
    play.poll(1);
    play.poll(1);
    assert_eq!(play.state(), (1, 1, PLAYED), "once");
    // The globals are the save: a watcher loaded anew keeps to it.
    let plan = plan(&play.built).unwrap();
    play.watcher = Instance::load(&plan.stem, play.built.bytes(plan), &mut play.world);
    play.poll(1);
    assert_eq!(play.state(), (1, 1, PLAYED), "also after a load");
}

#[test]
fn closed_early_the_script_still_runs_when_it_opened_by_itself() {
    let mut play = Play::new(false);
    play.has(TAPE);
    play.poll(0);
    assert_eq!(play.state(), (1, 1, PLAYED));
}

#[test]
fn a_recording_from_a_container_counts_as_gained() {
    let mut play = Play::new(true);
    play.world.give(DUDE, f::ARMOR);
    play.poll(1);
    assert_eq!(play.state(), (1, 1, PLAYED));
    assert_eq!(play.global(&note_id(TAPE)), 1, "in the Pip-Boy too");
}

#[test]
fn it_waits_for_the_end_of_a_fight_and_for_another_window() {
    let mut play = Play::new(false);
    play.has(TAPE);
    play.world.combat = true;
    play.poll(1);
    assert_eq!(play.state(), (0, 0, 0));
    play.world.combat = false;
    play.poll(-1);
    assert_eq!(play.state(), (0, 0, 0), "it could not open: asked again");
    play.poll(1);
    assert_eq!(play.state(), (1, 1, PLAYED));
}

#[test]
fn using_a_carried_note_opens_it() {
    let mut play = Play::new(true);
    let plain = play.world.give(DUDE, f::MISC);
    let other = play.world.give(DUDE, f::RIFLE);
    assert_eq!(play.use_item(plain), Some(0), "the item is kept");
    assert_eq!(play.world.readers_opened.len(), 0, "a hook may not wait");
    play.poll(1);
    assert_eq!(play.world.readers_opened.len(), 1);
    play.poll(1);
    assert_eq!(play.world.readers_opened.len(), 1, "one use, one opening");
    assert_eq!(play.use_item(plain), Some(0));
    play.poll(1);
    assert_eq!(play.world.readers_opened.len(), 2, "as often as he likes");
    assert_eq!(play.use_item(other), None, "another item is the engine's");
}

#[test]
fn a_used_recording_does_not_run_its_script_again() {
    let mut play = Play::new(true);
    let tape = play.world.give(DUDE, f::ARMOR);
    play.poll(1);
    assert_eq!(play.state(), (1, 1, PLAYED));
    play.use_item(tape);
    play.poll(1);
    assert_eq!(play.state(), (1, 2, PLAYED), "it reads, the script stays");
}

#[test]
fn a_note_in_the_world_keeps_its_own_use() {
    let mut play = Play::new(true);
    // The same kind of object, but the player carries none.
    let lying = play.world.give(rt_support::object(f::R_GUARD), f::MISC);
    assert_eq!(play.use_item(lying), None);
}

#[test]
fn a_topic_the_engine_speaks_runs_no_strangers_script() {
    let built = world("GREETING", false);
    assert!(!built.has_global(&played_global(&note_id(TAPE))));
    assert!(plan(&built).is_none(), "nothing to see to");
}

#[test]
fn the_hook_row_exists_only_where_a_note_is_an_item() {
    let hooks = |items: bool| {
        let built = world("RtTapeEntry", items);
        let rows = &built.out.plan.hooks;
        rows.iter().filter(|h| h.point == USE_HOOK).count()
    };
    assert_eq!((hooks(true), hooks(false)), (1, 0));
    assert_ne!(SHOWN, PLAYED);
}

/// A plugin with a footlocker holding a recording whose line belongs to a
/// voice nobody placed has, and an empty footlocker; what the loader reads
/// of it.
fn loaded(topic: &str, script: &str) -> transpile::source::SimSource {
    use fnv_esm::fixture::{CellSpec, FALLOUT3_PLUGIN_VERSION, PluginBuilder, WorldSpec};
    use fnv_esm::{
        Cell, Comparison, Condition, Container, ContainerItem, FormId, Info, Note, Npc, PlacedKind,
        PlacedRef, Quest, Response, ScriptBody, Topic, TopicData, World,
    };
    use transpile::ir::{FormKey, PlacedKind as Kind, PlacedObject, Placement, SimSlice};
    const PLUGIN: &str = "TestRecording.esm";
    const QUEST: u32 = 0x801;
    const LOCKER: u32 = 0x802;
    const PLACED: u32 = 0x803;
    let mut p = PluginBuilder::new();
    p.version(FALLOUT3_PLUGIN_VERSION)
        .master_file(true)
        .author("transpile tests");
    p.add(Npc::new(VOICE, "TRecVoice", "Voice"));
    let mut tape = Note::text(TAPE, "TRecTape", "Tape", "");
    tape.note_type = Some(Note::TYPE_VOICE);
    tape.text = None;
    tape.topic = Some(FormId(TOPIC));
    p.add(tape);
    p.add(Container::new(
        LOCKER,
        "TRecLocker",
        "Footlocker",
        "",
        vec![ContainerItem::new(TAPE, 1)],
    ));
    let mut quest = Quest::new(QUEST, "TRecQuest", "");
    if let Some(data) = &mut quest.data {
        data.flags = 1;
    }
    p.add(quest);
    let mut dial = Topic::new(TOPIC, topic, "", QUEST);
    dial.data = Some(TopicData {
        topic_type: 0,
        flags: Some(0),
    });
    let mut line = Info::new(LINE, QUEST, vec![Response::new(1, "Entry.")])
        .with_result_end(ScriptBody::from_source(script));
    line.conditions = vec![Condition::float(72, Comparison::Equal, 1.0).with_params(VOICE, 0)];
    p.topic(dial, vec![line]);
    let mut cell = CellSpec::new(Cell::exterior(0x804, 0, 0));
    cell.temporary = vec![PlacedRef::new(
        PlacedKind::Object,
        PLACED,
        LOCKER,
        [100.0, 300.0, 0.0],
        [0.0; 3],
    )];
    p.world(WorldSpec::new(World::new(0x805, "TRecWorld")).with_cell(cell));

    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("Data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join(PLUGIN), p.build()).unwrap();
    let out = dir.path().join("mir");
    mir::extract(&mir::ExtractOptions {
        data_dir: data,
        plugins: vec![PLUGIN.to_owned()],
        out: out.clone(),
        slice: mir::Slice {
            name: "testrecording".into(),
            worldspace: "TRecWorld".into(),
            x: 0..=0,
            y: 0..=0,
            interior_depth: 0,
        },
        jobs: 1,
        raw_store: mir::RawStore::All,
    })
    .unwrap();
    let slice = SimSlice {
        name: "testrecording".into(),
        placement: Placement::new(vec![PlacedObject {
            map: "trec".into(),
            map_number: 1,
            hex: 10_000,
            kind: Kind::Container,
            object_id: Some(1),
            reference: Some(FormKey::new(PLUGIN, PLACED)),
            base: Some(FormKey::new(PLUGIN, LOCKER)),
            ..PlacedObject::default()
        }]),
        ..SimSlice::default()
    };
    transpile::source::load(&mir::Mir::open(&out).unwrap(), &slice).unwrap()
}

#[test]
fn a_recording_in_a_placed_container_is_loaded_with_its_line() {
    let count = |s: &transpile::source::SimSource| {
        (
            s.recording_topics.len(),
            s.carried_recordings.len(),
            s.infos.len(),
        )
    };
    let own = loaded("TRecEntry", "SetStage TRecQuest 10");
    assert_eq!(count(&own), (1, 1, 1));
    assert_eq!(
        count(&loaded("TRecEntry", "")).0,
        0,
        "a line without a script needs nothing"
    );
    assert_eq!(
        count(&loaded("GREETING", "SetStage TRecQuest 10")).0,
        0,
        "the greeting is nobody's own"
    );
}
