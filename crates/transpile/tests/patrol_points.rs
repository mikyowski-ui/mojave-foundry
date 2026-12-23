//! Patrol points (contracts 14.24): what a patrolling actor does at the
//! references of its chain, on a synthetic yard (everything in it is
//! invented), extracted with `mir`, built, lowered and run in the engine's
//! VM with the test host.
//!
//! The yard has three patrollers. The **guide** walks a chain of six points
//! that ends (his package does not repeat) once a quest variable is 1: two
//! scripted points that restrain him and say a line, one that only waits,
//! one with a topic, one with nothing, and a last one whose line ends the
//! story. The **warden** walks a chain that loops, with a wait at one
//! point, and lets the guide go when used. The **player piano** (an actor
//! here) stands at a chain of one scripted point. A **sweeper** walks a
//! chain with no data.

mod support;

use std::sync::OnceLock;

use fnv_esm::fixture::{CellSpec, PluginBuilder, WorldSpec};
use fnv_esm::{
    Cell, Comparison, Condition, FormId, Info, LocalVariable, Npc, Package, PackageData,
    PackageEvent, PackageLocation, PatrolPoint, PlacedKind, PlacedRef, Quest, Response, Script,
    ScriptBody, ScriptReference, Static, Topic, TopicData, World as SourceWorld,
};
use support::{DUDE, Event, Instance, Obj, World, assert_program_ok, load_messages};
use transpile::actor_state::{RESTRAINED_AV, av_global};
use transpile::ir::{
    BaseFiles, FormKey, HexAt, Module, PatrolEnd, PlacedObject, Placement, SimConfig, SimId,
    SimKind, SimSlice,
};
use transpile::lowered::{LowerFacts, LowerOutput, ProgramPlan};
use transpile::numbering::derived;

const PLUGIN: &str = "TestYard.esm";
const MAP: &str = "tyyard";

const MARKER: u32 = 0x800;
const GUIDE: u32 = 0x810;
const WARDEN: u32 = 0x811;
const PIANO: u32 = 0x812;
const SWEEPER: u32 = 0x813;
const GUIDE_WALK: u32 = 0x830;
const GUIDE_STAND: u32 = 0x831;
const WARDEN_WALK: u32 = 0x832;
const PIANO_PLAY: u32 = 0x833;
const SWEEP: u32 = 0x834;
const GUIDE_SCRIPT: u32 = 0x840;
const WARDEN_SCRIPT: u32 = 0x841;
const QUEST_SCRIPT: u32 = 0x842;
const QUEST: u32 = 0x850;
/// Topic `n` is `TOPIC + 0x10 * n`, its one line one more.
const TOPIC: u32 = 0x860;
const WORLD: u32 = 0xA00;
const CELL: u32 = 0xA01;
const R_GUIDE: u32 = 0xC01;
const R_WARDEN: u32 = 0xC02;
const R_PIANO: u32 = 0xC03;
const R_SWEEPER: u32 = 0xC04;
/// The guide's six points.
const R_G: u32 = 0xC10;
/// The warden's three.
const R_W: u32 = 0xC20;
const R_P: u32 = 0xC30;
/// The sweeper's two.
const R_S: u32 = 0xC40;

/// The variables of the yard's quest, by index.
const GO: u32 = 1;
const LAPS: u32 = 2;
const OVER: u32 = 3;
const CLOSED: u32 = 4;
const TUNES: u32 = 5;

/// Local indices of a critter program (spec 5.4, 7.4).
const L_PKG: usize = 5;
const L_EVP: usize = 12;

const GUIDE_AT: u32 = 20_100;
/// The guide's points, far enough apart that each is an arrival.
const G: [u32; 6] = [20_110, 20_120, 20_130, 21_130, 22_130, 23_130];
const W: [u32; 3] = [24_100, 24_110, 24_120];
const P: u32 = 26_100;
const S: [u32; 2] = [28_100, 28_110];

fn key(id: u32) -> FormKey {
    FormKey::new(PLUGIN, id)
}

fn topic(n: u32) -> u32 {
    TOPIC + 0x10 * n
}

fn body(source: &str, references: &[u32]) -> ScriptBody {
    ScriptBody {
        references: references
            .iter()
            .map(|&r| ScriptReference::Form(FormId(r)))
            .collect(),
        ..ScriptBody::from_source(source)
    }
}

fn locals(names: &[&str]) -> Vec<LocalVariable> {
    names
        .iter()
        .enumerate()
        .map(|(i, name)| LocalVariable {
            index: i as u32 + 1,
            flags: 1,
            name: Some((*name).into()),
        })
        .collect()
}

const GUIDE_SOURCE: &str = "scn TYGuideScript\n\
begin SayToDone TYTopic1\n\
\tsetrestrained 0\n\
end\n\
begin SayToDone TYTopic2\n\
\tsayto player TYTopic3 1\n\
end\n\
begin SayToDone TYTopic3\n\
\tsetrestrained 0\n\
end\n\
begin SayToDone TYTopic5\n\
\tset TYQuest.over to 1\n\
\tRewardXP 50\n\
end\n";

const WARDEN_SOURCE: &str = "scn TYWardenScript\n\
begin OnActivate\n\
\tTYGuideRef.setrestrained 0\n\
end\n";

fn records(p: &mut PluginBuilder) {
    p.add(Static::new(MARKER, "TYMarker", ""));
    let npc = |form: u32, name: &str, script: Option<u32>, packages: &[u32]| {
        let mut n = Npc::new(form, name, name);
        n.common.script = script.map(FormId);
        n.packages = packages.iter().map(|&f| FormId(f)).collect();
        n
    };
    p.add(npc(
        GUIDE,
        "TYGuide",
        Some(GUIDE_SCRIPT),
        &[GUIDE_WALK, GUIDE_STAND],
    ));
    p.add(npc(WARDEN, "TYWarden", Some(WARDEN_SCRIPT), &[WARDEN_WALK]));
    p.add(npc(PIANO, "TYPiano", None, &[PIANO_PLAY]));
    p.add(npc(SWEEPER, "TYSweeper", None, &[SWEEP]));

    let near = |form: u32| {
        Some(PackageLocation {
            location_type: 0,
            value: form,
            radius: 0,
        })
    };
    let patrol = |form: u32, name: &str| {
        Package::new(form, name, 13).with_data(PackageData::new(13, 0, 0, 0))
    };
    let mut walk = patrol(GUIDE_WALK, "TYGuideWalk")
        .with_patrol_repeats(false)
        .with_on_end(PackageEvent::new().with_script(body("set TYQuest.closed to 1", &[QUEST])));
    walk.location = near(R_G);
    walk.conditions = vec![Condition::float(79, Comparison::Equal, 1.0).with_params(QUEST, GO)];
    p.add(walk);
    let mut stand =
        Package::new(GUIDE_STAND, "TYGuideStand", 6).with_data(PackageData::new(6, 0, 0, 0));
    stand.location = Some(PackageLocation {
        location_type: 3,
        value: 0,
        radius: 0,
    });
    p.add(stand);
    let mut walk = patrol(WARDEN_WALK, "TYWardenWalk").with_patrol_repeats(true);
    walk.location = near(R_W);
    p.add(walk);
    // From the actor's own linked reference.
    let mut play = patrol(PIANO_PLAY, "TYPianoPlay").with_patrol_repeats(true);
    play.location = Some(PackageLocation {
        location_type: 6,
        value: 0,
        radius: 0,
    });
    p.add(play);
    let mut sweep = patrol(SWEEP, "TYSweep").with_patrol_repeats(false);
    sweep.location = near(R_S);
    p.add(sweep);

    let mut script = Script::new(GUIDE_SCRIPT, "TYGuideScript", GUIDE_SOURCE);
    script.body.references = [topic(1), topic(2), topic(3), topic(5), QUEST]
        .map(|f| ScriptReference::Form(FormId(f)))
        .to_vec();
    p.add(script);
    let mut script = Script::new(WARDEN_SCRIPT, "TYWardenScript", WARDEN_SOURCE);
    script.body.references = vec![ScriptReference::Form(FormId(R_GUIDE))];
    p.add(script);
    let mut script = Script::new(
        QUEST_SCRIPT,
        "TYQuestScript",
        "scn TYQuestScript\nshort go\nshort laps\nshort over\nshort closed\nshort tunes\n",
    );
    if let Some(header) = &mut script.body.header {
        header.script_type = 1;
    }
    script.body.locals = locals(&["go", "laps", "over", "closed", "tunes"]);
    p.add(script);
    let mut quest = Quest::new(QUEST, "TYQuest", "");
    quest.common.script = Some(FormId(QUEST_SCRIPT));
    if let Some(data) = &mut quest.data {
        data.flags = 1;
    }
    p.add(quest);

    let say = |p: &mut PluginBuilder, n: u32, line: &str| {
        let mut t = Topic::new(topic(n), &format!("TYTopic{n}"), "", QUEST);
        t.data = Some(TopicData {
            topic_type: 1,
            flags: Some(0),
        });
        let mut i = Info::new(topic(n) + 1, QUEST, vec![Response::new(1, line)]);
        i.conditions = vec![Condition::float(72, Comparison::Equal, 1.0).with_params(GUIDE, 0)];
        p.topic(t, vec![i]);
    };
    say(p, 1, "This is the gate.");
    say(p, 2, "This is the pump.");
    say(p, 3, "It drips.");
    say(p, 4, "Mind the step.");
    say(p, 5, "That is all.");
    let mut hello = Topic::new(topic(0), "GREETING", "", QUEST);
    hello.data = Some(TopicData {
        topic_type: 0,
        flags: Some(0),
    });
    let mut i = Info::new(topic(0) + 1, QUEST, vec![Response::new(1, "Come along.")]);
    i.conditions = vec![Condition::float(72, Comparison::Equal, 1.0).with_params(GUIDE, 0)];
    i.result_end = body("set TYQuest.go to 1\nTYGuideRef.evp", &[QUEST, R_GUIDE]);
    p.topic(hello, vec![i]);
}

/// One placed reference: its form, base, hex and linked reference.
struct Spot(u32, u32, u32, Option<u32>);

fn spots() -> Vec<Spot> {
    let mut out = vec![
        Spot(R_GUIDE, GUIDE, GUIDE_AT, None),
        Spot(R_WARDEN, WARDEN, W[0] - 6, None),
        Spot(R_PIANO, PIANO, P - 6, Some(R_P)),
        Spot(R_SWEEPER, SWEEPER, S[0] - 6, None),
    ];
    for (i, &hex) in G.iter().enumerate() {
        let next = (i + 1 < G.len()).then_some(R_G + i as u32 + 1);
        out.push(Spot(R_G + i as u32, MARKER, hex, next));
    }
    // The warden's chain loops back to its second point.
    out.push(Spot(R_W, MARKER, W[0], Some(R_W + 1)));
    out.push(Spot(R_W + 1, MARKER, W[1], Some(R_W + 2)));
    out.push(Spot(R_W + 2, MARKER, W[2], Some(R_W + 1)));
    out.push(Spot(R_P, MARKER, P, None));
    out.push(Spot(R_S, MARKER, S[0], Some(R_S + 1)));
    out.push(Spot(R_S + 1, MARKER, S[1], None));
    out
}

fn patrol_data(form: u32) -> Option<PatrolPoint> {
    Some(match form {
        // By the actor's own reference.
        R_G => PatrolPoint::new(0.0).with_script(body(
            "TYGuideRef.setrestrained 1\nsayto player TYTopic1 1",
            &[R_GUIDE, topic(1)],
        )),
        // By a variable that holds it; a `return` ends the script.
        0xC11 => PatrolPoint::new(0.0).with_script(ScriptBody {
            locals: vec![LocalVariable {
                index: 1,
                flags: 0,
                name: Some("rMe".into()),
            }],
            ..body(
                "ref rMe\nset rMe to GetSelf\nset TYQuest.laps to TYQuest.laps + 1\n\
                 rMe.setrestrained 1\nrMe.sayto player TYTopic2\nreturn",
                &[QUEST, topic(2)],
            )
        }),
        0xC12 => PatrolPoint::new(5.0),
        0xC13 => PatrolPoint::new(2.0)
            .with_script(body("return", &[]))
            .with_topic(topic(4)),
        0xC14 => PatrolPoint::new(0.0),
        0xC15 => PatrolPoint::new(1.0).with_script(body("say TYTopic5 1", &[topic(5)])),
        0xC21 => PatrolPoint::new(3.0),
        R_P => PatrolPoint::new(2.0)
            .with_script(body("set TYQuest.tunes to TYQuest.tunes + 1", &[QUEST])),
        _ => return None,
    })
}

fn plugin() -> Vec<u8> {
    let mut plugin = PluginBuilder::new();
    plugin.master_file(true).author("transpile tests");
    records(&mut plugin);
    let mut cell = CellSpec::new(Cell::exterior(CELL, 0, 0));
    cell.temporary = spots()
        .iter()
        .enumerate()
        .map(|(i, Spot(form, base, _, link))| {
            let kind = if *base == MARKER {
                PlacedKind::Object
            } else {
                PlacedKind::Npc
            };
            let at = [100.0 + 90.0 * i as f32, 300.0, 0.0];
            let mut r = PlacedRef::new(kind, *form, *base, at, [0.0; 3]);
            r.linked_ref = link.map(FormId);
            r.patrol = patrol_data(*form).map(Box::new);
            if *form == R_GUIDE {
                r.common.editor_id = Some("TYGuideRef".into());
            }
            r
        })
        .collect();
    plugin.world(WorldSpec::new(SourceWorld::new(WORLD, "TYWorld")).with_cell(cell));
    plugin.build()
}

fn slice() -> SimSlice {
    let objects = spots()
        .iter()
        .enumerate()
        .map(|(i, Spot(form, base, hex, link))| {
            let marker = *base == MARKER;
            PlacedObject {
                map: MAP.into(),
                map_number: 3,
                hex: *hex,
                kind: if marker {
                    transpile::ir::PlacedKind::Scenery
                } else {
                    transpile::ir::PlacedKind::Critter
                },
                object_id: (!marker).then_some(i as u32 + 1),
                pid: (!marker).then_some(0x0100_0000 + base),
                marker,
                reference: Some(key(*form)),
                base: Some(key(*base)),
                linked_ref: link.map(key),
                ..PlacedObject::default()
            }
        })
        .collect();
    SimSlice {
        name: "testyard".into(),
        placement: Placement::new(objects),
        ..SimSlice::default()
    }
}

struct Yard {
    module: Module,
    out: LowerOutput,
}

fn yard() -> &'static Yard {
    static YARD: OnceLock<Yard> = OnceLock::new();
    YARD.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("Data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join(PLUGIN), plugin()).unwrap();
        let out = dir.path().join("mir");
        mir::extract(&mir::ExtractOptions {
            data_dir: data,
            plugins: vec![PLUGIN.to_owned()],
            out: out.clone(),
            slice: mir::Slice {
                name: "testyard".into(),
                worldspace: "TYWorld".into(),
                x: 0..=0,
                y: 0..=0,
                interior_depth: 0,
            },
            jobs: 1,
            raw_store: mir::RawStore::All,
        })
        .expect("extract the yard");
        let mir = mir::Mir::open(&out).unwrap();
        let module = transpile::build(&mir, &slice(), &SimConfig::default()).expect("build");
        let out = transpile::lower_layer(
            &module,
            &LowerFacts::of_slice(&slice()),
            &BaseFiles::default(),
            &SimConfig::default(),
        )
        .expect("the yard lowers");
        Yard { module, out }
    })
}

fn program(kind: &str, owner: Option<u32>) -> &'static ProgramPlan {
    yard()
        .out
        .plan
        .programs
        .iter()
        .find(|p| p.kind == kind && owner.is_none_or(|o| p.owner == key(o).to_string()))
        .unwrap_or_else(|| panic!("no {kind} program for {owner:?}"))
}

fn bytes(plan: &ProgramPlan) -> &'static [u8] {
    &yard().out.lowered.files[&format!("scripts/{}.int", plan.stem)]
}

fn global(id: &SimId) -> usize {
    yard()
        .module
        .globals_in_allocation_order()
        .iter()
        .position(|g| g.id == *id)
        .unwrap_or_else(|| panic!("no global {id}"))
}

fn object_of(reference: u32) -> u32 {
    let at = spots().iter().position(|s| s.0 == reference).unwrap();
    at as u32 + 101
}

/// One actor running in the yard.
struct Run {
    world: World,
    actor: u32,
    program: Instance,
}

impl Run {
    fn new(base: u32, reference: u32) -> Self {
        let module = &yard().module;
        let plan = program("critter", Some(base));
        let mut world = World::new(module.globals.len(), plan.local_vars as usize);
        world.map_index = 3;
        for (i, g) in module.globals_in_allocation_order().iter().enumerate() {
            world.globals[i] = g.initial;
        }
        for (i, Spot(_, of, hex, _)) in spots().iter().enumerate() {
            if *of != MARKER {
                world.objects.insert(
                    i as u32 + 101,
                    Obj {
                        pid: 0x0100_0000 + *of as i32,
                        hex: *hex as i32,
                        ..Obj::default()
                    },
                );
            }
        }
        let path = format!("text/english/dialog/{}.msg", plan.stem);
        if let Some(bytes) = yard().out.lowered.files.get(&path) {
            load_messages(&mut world, plan.row as i32 + 1, bytes);
        }
        let map = program("map", None);
        world.self_obj = 0;
        Instance::load(&map.stem, bytes(map), &mut world).call(&mut world, "map_enter_p_proc");
        let actor = object_of(reference);
        world.self_obj = actor;
        let mut program = Instance::load(&plan.stem, bytes(plan), &mut world);
        program.call(&mut world, "map_enter_p_proc");
        Self {
            world,
            actor,
            program,
        }
    }

    fn turn(&mut self, ticks: i32) {
        self.world.game_time += ticks;
        self.program.call(&mut self.world, "critter_p_proc");
    }

    fn stand_on(&mut self, hex: u32) {
        self.world.objects.get_mut(&self.actor).unwrap().hex = hex as i32;
    }

    fn quest(&mut self, var: u32) -> &mut i32 {
        let i = global(&derived::quest_var(
            &SimId::of(SimKind::Quest, &key(QUEST)),
            var,
        ));
        &mut self.world.globals[i]
    }

    /// The lines said and the hexes walked to since the last call.
    fn events(&mut self) -> (Vec<String>, Vec<u32>) {
        let mut said = Vec::new();
        let mut moves = Vec::new();
        for event in std::mem::take(&mut self.world.transcript) {
            match event {
                Event::Float(t) => said.push(t),
                Event::Move(h) => moves.push(h as u32),
                _ => {}
            }
        }
        (said, moves)
    }
}

fn restrained() -> usize {
    global(&av_global(&key(R_GUIDE), RESTRAINED_AV))
}

fn guide_on_his_way() -> Run {
    let mut run = Run::new(GUIDE, R_GUIDE);
    run.turn(10);
    assert_eq!(run.events(), (vec![], vec![]), "no walk before the story");
    assert_eq!(run.world.locals[L_PKG], 2);
    // The dialogue result sets the variable and re-evaluates his packages.
    run.world.source_obj = DUDE;
    run.program.call(&mut run.world, "talk_p_proc");
    while run.program.choose(&mut run.world, 0) {}
    run.turn(10);
    assert_eq!(run.world.locals[L_PKG], 1, "the patrol");
    assert_eq!(run.events(), (vec![], vec![G[0]]));
    run
}

#[test]
fn every_program_passes_the_loader_and_the_stack_model() {
    for (path, bytes) in &yard().out.lowered.files {
        if path.ends_with(".int") {
            assert_program_ok(path, bytes);
        }
    }
}

#[test]
fn the_points_and_ends_of_each_chain() {
    let module = &yard().module;
    let place = |base: u32| &module.runs[&key(base)].slots[0].places[0];
    let guide = place(GUIDE);
    let hexes: Vec<u32> = guide.patrol.iter().map(|h: &HexAt| h.hex).collect();
    assert_eq!(hexes, G);
    let idle: Vec<u32> = guide.patrol_points.iter().map(|p| p.idle).collect();
    assert_eq!(idle, [0, 0, 50, 20, 0, 10]);
    let runs: Vec<bool> = guide
        .patrol_points
        .iter()
        .map(|p| p.script.is_some())
        .collect();
    assert_eq!(runs, [true, true, false, true, false, true]);
    assert_eq!(guide.patrol_end, PatrolEnd::Complete);

    let warden = place(WARDEN);
    assert_eq!(
        (warden.patrol_end, warden.patrol_loop),
        (PatrolEnd::Loop, 1)
    );
    assert_eq!(warden.patrol_points.len(), 3);
    // One point with a script is a patrol; the actor stays there.
    let piano = place(PIANO);
    assert_eq!(piano.patrol.len(), 1);
    assert_eq!(piano.patrol_end, PatrolEnd::Stand);
    // No data: a plain patrol, whatever the package says of its end.
    let sweeper = place(SWEEPER);
    assert_eq!(sweeper.patrol.len(), 2);
    assert!(sweeper.patrol_points.is_empty());
    assert_eq!(sweeper.patrol_end, PatrolEnd::Loop);
    let snapshot = module.to_json();
    assert_eq!(snapshot.matches("\"patrol_points\"").count(), 3);

    // Only the guide, whom a point's script restrains, has a restraint.
    let held: Vec<_> = module
        .globals
        .keys()
        .filter(|id| id.sub == transpile::ir::actor_sub::AV + RESTRAINED_AV)
        .collect();
    assert_eq!(held, [&av_global(&key(R_GUIDE), RESTRAINED_AV)]);
}

#[test]
fn the_guide_walks_his_story_to_its_end() {
    let mut run = guide_on_his_way();

    // Point 1: its script restrains him and he says the first line, once.
    run.stand_on(G[0]);
    run.turn(1);
    assert_eq!(run.events(), (vec!["This is the gate.".into()], vec![]));
    assert_eq!(run.world.globals[restrained()], 1);
    // The line is done: released, he goes on.
    run.turn(1);
    assert_eq!(run.world.globals[restrained()], 0);
    assert_eq!(run.events(), (vec![], vec![G[1]]));

    // Point 2, by `GetSelf`: its line's `SayToDone` says another, whose own
    // releases him.
    run.stand_on(G[1]);
    run.turn(1);
    assert_eq!(run.events(), (vec!["This is the pump.".into()], vec![]));
    assert_eq!(run.world.globals[restrained()], 1);
    run.turn(1);
    assert_eq!(run.events(), (vec!["It drips.".into()], vec![]));
    run.turn(1);
    assert_eq!(run.events(), (vec![], vec![G[2]]));
    assert_eq!(*run.quest(LAPS), 1, "the script ran once");

    // Point 3: a wait of five seconds.
    run.stand_on(G[2]);
    run.turn(1);
    run.turn(49);
    assert_eq!(run.events(), (vec![], vec![]));
    run.turn(1);
    assert_eq!(run.events(), (vec![], vec![G[3]]));

    // Point 4: its topic, after a script that returns; then its wait.
    run.stand_on(G[3]);
    run.turn(1);
    assert_eq!(run.events(), (vec!["Mind the step.".into()], vec![]));
    run.turn(19);
    assert_eq!(run.events(), (vec![], vec![]));
    run.turn(1);
    assert_eq!(run.events(), (vec![], vec![G[4]]));

    // Point 5 carries nothing: straight on.
    run.stand_on(G[4]);
    run.turn(1);
    assert_eq!(run.events(), (vec![], vec![G[5]]));

    // Point 6, the last: the line's `SayToDone` ends the story.
    run.stand_on(G[5]);
    run.turn(1);
    assert_eq!(run.events(), (vec!["That is all.".into()], vec![]));
    assert_eq!(*run.quest(OVER), 0);
    run.turn(1);
    assert_eq!(*run.quest(OVER), 1);
    assert!(run.world.transcript.contains(&Event::Xp(50)));
    // The package completes once its wait is over: its end script runs.
    assert_eq!(*run.quest(CLOSED), 0);
    run.turn(9);
    assert_eq!(*run.quest(CLOSED), 1);
    *run.quest(CLOSED) = 0;
    run.events();
    // The walk is over: he stands there, and nothing runs again, through
    // evaluations that keep the package.
    for _ in 0..5 {
        run.turn(300);
    }
    assert_eq!(run.events(), (vec![], vec![]));
    assert_eq!(*run.quest(LAPS), 1);
    assert_eq!(*run.quest(CLOSED), 0);
    assert_eq!(run.world.locals[L_PKG], 1);
    // The end does not run again when another package replaces it.
    *run.quest(GO) = 0;
    run.world.locals[L_EVP] = 1;
    run.turn(1);
    assert_eq!(run.world.locals[L_PKG], 2);
    assert_eq!(*run.quest(CLOSED), 0);
}

#[test]
fn a_restrained_guide_is_held_until_some_program_lets_him_go() {
    let mut run = guide_on_his_way();
    run.stand_on(G[0]);
    run.turn(1);
    run.turn(1);
    assert_eq!(run.events().1, [G[1]]);
    // Restrained again by other code, on his way: held, for any time.
    run.world.globals[restrained()] = 1;
    for _ in 0..20 {
        run.turn(100);
    }
    assert_eq!(run.events(), (vec![], vec![]));
    let hex = run.world.objects[&run.actor].hex;
    assert_eq!(hex, G[0] as i32, "not moved as a stuck walk either");
    // The warden's program clears it.
    let mut warden = Run::new(WARDEN, R_WARDEN);
    warden.world.globals[restrained()] = 1;
    warden.world.source_obj = DUDE;
    warden.program.call(&mut warden.world, "talk_p_proc");
    assert_eq!(warden.world.globals[restrained()], 0);
    run.world.globals[restrained()] = 0;
    run.turn(1);
    assert_eq!(run.events(), (vec![], vec![G[1]]));
}

#[test]
fn a_story_walk_with_no_route_is_moved_to_its_point() {
    let mut run = guide_on_his_way();
    // He never leaves his hex: after five seconds he is moved.
    for _ in 0..7 {
        run.turn(10);
    }
    assert_eq!(run.events().0, ["This is the gate."]);
    assert_eq!(run.world.objects[&run.actor].hex, G[0] as i32);
}

#[test]
fn a_chain_that_loops_waits_at_its_point_every_round() {
    let mut run = Run::new(WARDEN, R_WARDEN);
    run.turn(10);
    assert_eq!(run.events().1, [W[0]]);
    run.stand_on(W[0]);
    run.turn(1);
    assert_eq!(run.events().1, [W[1]], "no data: straight on");
    for _ in 0..2 {
        run.stand_on(W[1]);
        run.turn(1);
        run.turn(29);
        assert!(run.events().1.is_empty(), "three seconds");
        run.turn(1);
        assert_eq!(run.events().1, [W[2]]);
        run.stand_on(W[2]);
        run.turn(1);
        assert_eq!(run.events().1, [W[1]], "back to the second point");
    }
}

#[test]
fn a_single_scripted_point_runs_once_and_the_actor_stays() {
    let mut run = Run::new(PIANO, R_PIANO);
    run.turn(10);
    assert_eq!(run.events().1, [P]);
    run.stand_on(P);
    for _ in 0..5 {
        run.turn(300);
    }
    assert_eq!(*run.quest(TUNES), 1);
    assert!(run.events().1.is_empty());
}

#[test]
fn a_chain_without_data_walks_its_round_as_before() {
    let mut run = Run::new(SWEEPER, R_SWEEPER);
    let mut targets = Vec::new();
    for _ in 0..4 {
        run.turn(10);
        let target = *run.events().1.last().expect("it walks");
        targets.push(target);
        run.stand_on(target);
    }
    assert_eq!(targets, [S[0], S[1], S[0], S[1]]);
}
