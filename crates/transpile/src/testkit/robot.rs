//! A small synthetic office for the activation chain (an invented robot
//! guard, not any record of a game): a terminal whose linked reference is
//! a robot creature, the robot standing in a pod activator, a looping
//! patrol of four heading markers, the robot's script and four packages,
//! a talk topic and an ID-check topic said with `Say`/`SayTo`, a pass
//! item, and a raider. Everything in it is invented; the names and the
//! wording are the test's own.
//!
//! The chain: the terminal's first item (shown while the robot's
//! `Variable01` is 0) activates the robot through `GetLinkedRef`; the
//! robot's `OnActivate`, run with the terminal as the action reference,
//! sets `Variable01` to 1 and wakes it (`SetUnconscious 0`); its packages
//! re-evaluate (wake, then talk 1 -> 2 -> 3 -> 4, a check near the player
//! for 4 to 8 while it sees the player, a patrol from 3); the ID check
//! either takes the pass and
//! sets 9 (patrol), or counts 4 -> 5 -> 6 -> 9 and starts combat with the
//! player.

use std::sync::atomic::{AtomicU32, Ordering};

use fnv_esm::fixture::{CellSpec, FALLOUT3_PLUGIN_VERSION, PluginBuilder, WorldSpec};
use fnv_esm::{
    AiData, Cell, CombatReaction, Comparison, Condition, Creature, Faction, FactionRank, FormId,
    Info, LocalVariable, MiscItem, Npc, Package, PackageData, PackageLocation, PlacedKind,
    PlacedRef, Quest, RawRecord, Response, Script, ScriptBody, ScriptReference, Static, Terminal,
    TerminalData, TerminalMenuItem, Topic, TopicData, World,
};

use crate::ir::{FormKey, Module, PlacedObject, Placement, SimConfig, SimSlice};

/// The plugin's file name.
pub const PLUGIN: &str = "TestRobot.esm";

/// The map the office is placed on.
pub const MAP: &str = "troffice";

/// The office's form ids (local ids of [`PLUGIN`]).
pub mod forms {
    #![allow(missing_docs)]
    pub const MARKER: u32 = 0x800;
    pub const POD: u32 = 0x801;
    pub const TERMINAL: u32 = 0x802;
    pub const PASS: u32 = 0x803;
    pub const BOT: u32 = 0x810;
    pub const RAIDER: u32 = 0x811;
    pub const PLAYER_FACTION: u32 = 0x820;
    pub const RAIDER_FACTION: u32 = 0x821;
    pub const CHECK: u32 = 0x830;
    pub const PATROL: u32 = 0x831;
    pub const WAKE: u32 = 0x832;
    pub const IDLE: u32 = 0x833;
    pub const BOT_SCRIPT: u32 = 0x840;
    pub const POD_SCRIPT: u32 = 0x841;
    pub const QUEST: u32 = 0x850;
    pub const TALK: u32 = 0x860;
    pub const TALK_1: u32 = 0x861;
    pub const TALK_2: u32 = 0x862;
    pub const TALK_3: u32 = 0x863;
    pub const CHECK_TOPIC: u32 = 0x870;
    pub const CHECK_PASS: u32 = 0x871;
    pub const CHECK_4: u32 = 0x872;
    pub const CHECK_5: u32 = 0x873;
    pub const CHECK_6: u32 = 0x874;
    pub const WORLD: u32 = 0x900;
    pub const CELL: u32 = 0x901;
    pub const R_BOT: u32 = 0xC01;
    pub const R_POD: u32 = 0xC02;
    pub const R_TERMINAL: u32 = 0xC03;
    pub const R_M1: u32 = 0xC04;
    pub const R_M2: u32 = 0xC05;
    pub const R_M3: u32 = 0xC06;
    pub const R_M4: u32 = 0xC07;
    pub const R_RAIDER: u32 = 0xC08;
}

use forms::*;

/// The `Variable01` actor value's number.
pub const VARIABLE01: u32 = 62;

/// The form key of a local id of the office plugin.
pub fn key(id: u32) -> FormKey {
    FormKey::new(PLUGIN, id)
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

fn is_bot() -> Condition {
    Condition::float(72, Comparison::Equal, 1.0).with_params(BOT, 0)
}

/// `GetActorValue Variable01 op value` on the subject (run on 0) or
/// another run-on.
fn variable(op: Comparison, value: f32, run_on: u32) -> Condition {
    let mut c = Condition::float(14, op, value).with_params(VARIABLE01, 0);
    c.run_on = run_on;
    c
}

fn info(form: u32, line: &str, conditions: Vec<Condition>) -> Info {
    let mut info = Info::new(form, QUEST, vec![Response::new(1, line)]);
    info.conditions = conditions;
    info
}

const BOT_SOURCE: &str = "scn TRBotScript\n\
short chatter\n\
short speaking\n\
float wait\n\
\n\
begin OnLoad\n\
\tif GetAV Variable01 == 0\n\
\t\tset chatter to 0\n\
\t\tSetUnconscious 1\n\
\tendif\n\
end\n\
\n\
begin OnActivate\n\
\tif IsActionRef player == 0\n\
\t\tif GetAV Variable01 == 0\n\
\t\t\tset wait to 5\n\
\t\t\tset chatter to 1\n\
\t\t\tSetAV Variable01 1\n\
\t\t\tSetUnconscious 0\n\
\t\t\tActivate\n\
\t\telse\n\
\t\t\tSetAV Variable01 0\n\
\t\t\tset chatter to 0\n\
\t\t\tEVP\n\
\t\tendif\n\
\telse\n\
\t\tActivate\n\
\tendif\n\
end\n\
\n\
begin GameMode\n\
\tif chatter == 1 && speaking == 0\n\
\t\tif wait > 0\n\
\t\t\tset wait to wait - GetSecondsPassed\n\
\t\telseif GetIsCurrentPackage TRBotCheck == 1\n\
\t\t\tSayTo player TRBotCheckTopic 1\n\
\t\t\tset speaking to 1\n\
\t\t\tset wait to 3\n\
\t\telse\n\
\t\t\tif GetAV Variable01 == 3\n\
\t\t\t\tset chatter to 0\n\
\t\t\tendif\n\
\t\t\tset speaking to 1\n\
\t\t\tSay TRBotTalkTopic\n\
\t\t\tset wait to 1\n\
\t\tendif\n\
\tendif\n\
end\n\
\n\
begin OnPackageEnd TRBotIdle\n\
\tif GetAV Variable01 == 0\n\
\t\tActivate\n\
\t\tSetUnconscious 1\n\
\tendif\n\
end\n\
\n\
begin OnPackageStart TRBotCheck\n\
\tset chatter to 1\n\
end\n\
\n\
begin SayToDone\n\
\tset speaking to 0\n\
end\n";

const POD_SOURCE: &str = "scn TRPodScript\n\
ref opener\n\
\n\
begin OnActivate\n\
\tif IsActionRef player == 0\n\
\t\tset opener to GetActionRef\n\
\t\tif opener.GetAV Variable01 == 0\n\
\t\t\tSetOpenState 0\n\
\t\telse\n\
\t\t\tSetOpenState 1\n\
\t\tendif\n\
\tendif\n\
end\n";

fn zstr(text: &str) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    bytes
}

fn records(p: &mut PluginBuilder) {
    p.add(Static::new(MARKER, "TRHeadingMarker", ""));
    p.add_raw(
        RawRecord::new(b"ACTI", POD)
            .with(b"EDID", zstr("TRPod"))
            .with(b"SCRI", POD_SCRIPT.to_le_bytes().to_vec()),
    );
    p.add(MiscItem::new(PASS, "TRPass", "Office Pass", "", 1, 0.1));
    p.add(Faction::new(PLAYER_FACTION, "PlayerFaction"));
    p.add(
        Faction::new(RAIDER_FACTION, "TRRaiderFaction").with_relation(
            PLAYER_FACTION,
            -100,
            CombatReaction::Enemy,
        ),
    );

    // The robot.
    let mut bot = Creature::new(BOT, "TRBot", "Office Robot", "");
    bot.common.script = Some(FormId(BOT_SCRIPT));
    bot.packages = vec![FormId(CHECK), FormId(PATROL), FormId(WAKE), FormId(IDLE)];
    bot.factions = vec![FactionRank {
        faction: FormId(PLAYER_FACTION),
        rank: 0,
    }];
    bot.ai = Some(AiData {
        aggression: 2,
        confidence: 4,
        assistance: 2,
        ..AiData::default()
    });
    p.add(bot);
    let mut raider = Npc::new(RAIDER, "TRRaider", "Raider");
    raider.factions = vec![FactionRank {
        faction: FormId(RAIDER_FACTION),
        rank: 0,
    }];
    raider.ai = Some(AiData {
        aggression: 1,
        confidence: 2,
        ..AiData::default()
    });
    p.add(raider);

    // Its packages, in the order it walks them.
    let mut check = Package::new(CHECK, "TRBotCheck", 6).with_data(PackageData::new(6, 0, 0, 0));
    check.location = Some(PackageLocation {
        location_type: 0,
        value: 0x14,
        radius: 250,
    });
    check.conditions = vec![
        // The player is in view (`GetDetected PlayerRef`, raw id 0x14).
        Condition::float(45, Comparison::Equal, 1.0).with_params(0x14, 0),
        variable(Comparison::GreaterOrEqual, 4.0, 0),
        variable(Comparison::Less, 9.0, 0),
    ];
    p.add(check);
    let mut patrol =
        Package::new(PATROL, "TRBotPatrol", 13).with_data(PackageData::new(13, 0, 0, 0));
    patrol.location = Some(PackageLocation {
        location_type: 6,
        value: 0,
        radius: 0,
    });
    patrol.conditions = vec![variable(Comparison::GreaterOrEqual, 3.0, 0)];
    p.add(patrol);
    let mut wake = Package::new(WAKE, "TRBotWake", 6).with_data(PackageData::new(6, 0, 0, 0));
    wake.location = Some(PackageLocation {
        location_type: 3,
        value: 0,
        radius: 0,
    });
    wake.conditions = vec![variable(Comparison::GreaterOrEqual, 1.0, 0)];
    p.add(wake);
    let mut idle = Package::new(IDLE, "TRBotIdle", 6).with_data(PackageData::new(6, 0, 0, 0));
    idle.location = Some(PackageLocation {
        location_type: 3,
        value: 0,
        radius: 0,
    });
    p.add(idle);

    // The scripts.
    let mut script = Script::new(BOT_SCRIPT, "TRBotScript", BOT_SOURCE);
    script.body.references = vec![
        ScriptReference::Form(FormId(CHECK)),
        ScriptReference::Form(FormId(IDLE)),
        ScriptReference::Form(FormId(TALK)),
        ScriptReference::Form(FormId(CHECK_TOPIC)),
    ];
    script.body.locals = ["chatter", "speaking", "wait"]
        .iter()
        .enumerate()
        .map(|(i, name)| LocalVariable {
            index: i as u32 + 1,
            flags: if i < 2 { 1 } else { 0 },
            name: Some((*name).into()),
        })
        .collect();
    p.add(script);
    let mut script = Script::new(POD_SCRIPT, "TRPodScript", POD_SOURCE);
    script.body.locals = vec![LocalVariable {
        index: 1,
        flags: 1,
        name: Some("opener".into()),
    }];
    p.add(script);

    // The terminal: one item while the robot is off, one while it is on.
    let mut start = TerminalMenuItem::new("Run the service cycle", "...starting");
    start.script = body("ref bot\nset bot to GetLinkedRef\nbot.Activate door 1", &[]);
    start.conditions = vec![variable(Comparison::Equal, 0.0, 4)];
    let mut busy = TerminalMenuItem::new("Run the service cycle", "Service already running");
    busy.conditions = vec![variable(Comparison::GreaterOrEqual, 1.0, 4)];
    let mut terminal = Terminal::new(TERMINAL, "TRTerminal", "Service Desk", "SERVICE DESK");
    terminal.data = Some(TerminalData {
        difficulty: 0,
        flags: crate::terminals::UNLOCKED,
        server_type: 0,
    });
    terminal.items = vec![start, busy];
    p.add(terminal);

    // The dialogue: a quest holding both topics.
    // Started with the game, so that its INFOs can be said.
    let mut quest = Quest::new(QUEST, "TRBotQuest", "");
    if let Some(data) = &mut quest.data {
        data.flags = 1;
    }
    p.add(quest);
    let topic = |form: u32, edid: &str| {
        let mut t = Topic::new(form, edid, "", QUEST);
        t.data = Some(TopicData {
            topic_type: 1,
            flags: Some(0),
        });
        t
    };
    let step = |form: u32, line: &str, at: f32, begin: &str| {
        let mut i = info(
            form,
            line,
            vec![is_bot(), variable(Comparison::Equal, at, 0)],
        );
        i.result_begin = body(begin, &[]);
        i
    };
    p.topic(
        topic(TALK, "TRBotTalkTopic"),
        vec![
            step(TALK_1, "Unit online.", 1.0, "SetAV Variable01 2"),
            step(TALK_2, "Running checks.", 2.0, "SetAV Variable01 3"),
            step(TALK_3, "Checks complete.", 3.0, "SetAV Variable01 4\nEVP"),
        ],
    );
    let mut pass = info(
        CHECK_PASS,
        "Pass accepted.",
        vec![is_bot(), variable(Comparison::GreaterOrEqual, 4.0, 0), {
            let mut c = Condition::float(47, Comparison::Greater, 0.0).with_params(PASS, 0);
            c.run_on = 1;
            c
        }],
    );
    pass.result_end = body(
        "player.RemoveItem TRPass 1\nSetAV Variable01 9\nEVP",
        &[PASS],
    );
    let mut last = step(CHECK_6, "Intruder.", 6.0, "SetAV Variable01 9");
    last.result_end = body("StartCombat player", &[]);
    p.topic(
        topic(CHECK_TOPIC, "TRBotCheckTopic"),
        vec![
            pass,
            step(CHECK_4, "Show your pass.", 4.0, "SetAV Variable01 5"),
            step(CHECK_5, "Show your pass now.", 5.0, "SetAV Variable01 6"),
            last,
        ],
    );
}

/// Hexes of the placed references.
pub mod hexes {
    #![allow(missing_docs)]
    pub const BOT: u32 = 20_100;
    pub const TERMINAL: u32 = 20_104;
    pub const M1: u32 = 20_120;
    pub const M2: u32 = 21_120;
    pub const M3: u32 = 21_140;
    pub const M4: u32 = 20_140;
    pub const RAIDER: u32 = 24_150;
}

fn references() -> Vec<PlacedRef> {
    let at = |i: u32| [100.0 + 150.0 * i as f32, 300.0, 0.0];
    let named = |mut r: PlacedRef, edid: &str| {
        r.common.editor_id = Some(edid.to_owned());
        r
    };
    let linked = |mut r: PlacedRef, to: u32| {
        r.linked_ref = Some(FormId(to));
        r
    };
    let object = |form: u32, base: u32, i: u32| {
        PlacedRef::new(PlacedKind::Object, form, base, at(i), [0.0; 3])
    };
    vec![
        named(
            linked(
                PlacedRef::new(PlacedKind::Creature, R_BOT, BOT, at(1), [0.0; 3]),
                R_M1,
            ),
            "TRBotRef",
        ),
        object(R_POD, POD, 1),
        linked(object(R_TERMINAL, TERMINAL, 2), R_BOT),
        linked(object(R_M1, MARKER, 3), R_M2),
        linked(object(R_M2, MARKER, 4), R_M3),
        linked(object(R_M3, MARKER, 5), R_M4),
        // The chain loops back to its second point.
        linked(object(R_M4, MARKER, 6), R_M2),
        PlacedRef::new(PlacedKind::Npc, R_RAIDER, RAIDER, at(7), [0.0; 3]),
    ]
}

/// The office plugin's bytes.
pub fn plugin() -> Vec<u8> {
    let mut plugin = PluginBuilder::new();
    plugin
        .version(FALLOUT3_PLUGIN_VERSION)
        .master_file(true)
        .author("transpile testkit");
    records(&mut plugin);
    let mut cell = CellSpec::new(Cell::exterior(CELL, 0, 0));
    cell.temporary = references();
    plugin.world(WorldSpec::new(World::new(WORLD, "TRWorld")).with_cell(cell));
    plugin.build()
}

/// What the map stage would place: the robot (a critter, as the wiring
/// will give a creature), the pod at its hex, the terminal, the raider
/// (hostile), and the four markers as positions with no object
/// (`marker`), each with its linked reference.
pub fn slice() -> SimSlice {
    use crate::ir::PlacedKind::*;
    let placed = [
        (R_BOT, BOT, Critter, hexes::BOT, Some(R_M1)),
        (R_POD, POD, Scenery, hexes::BOT, None),
        (R_TERMINAL, TERMINAL, Terminal, hexes::TERMINAL, Some(R_BOT)),
        (R_M1, MARKER, Scenery, hexes::M1, Some(R_M2)),
        (R_M2, MARKER, Scenery, hexes::M2, Some(R_M3)),
        (R_M3, MARKER, Scenery, hexes::M3, Some(R_M4)),
        (R_M4, MARKER, Scenery, hexes::M4, Some(R_M2)),
        (R_RAIDER, RAIDER, Critter, hexes::RAIDER, None),
    ];
    let objects: Vec<PlacedObject> = placed
        .iter()
        .enumerate()
        .map(|(i, &(reference, base, kind, hex, link))| {
            let marker = base == MARKER;
            PlacedObject {
                map: MAP.into(),
                map_number: 3,
                elevation: 0,
                hex,
                kind,
                object_id: (!marker).then_some(i as u32 + 1),
                pid: None,
                marker,
                reference: Some(key(reference)),
                base: Some(key(base)),
                linked_ref: link.map(key),
                hostile: reference == R_RAIDER,
                ..PlacedObject::default()
            }
        })
        .collect();
    SimSlice {
        name: "testrobot".into(),
        placement: Placement::new(objects),
        ..SimSlice::default()
    }
}

/// Builds the office: writes the plugin, extracts it with `mir` into a
/// fresh temporary directory, builds the module and removes the directory.
///
/// # Panics
///
/// When the directory cannot be written, or the extraction or the build
/// fails: the testkit is for tests.
pub fn module() -> Module {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "transpile-testkit-robot-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let data = dir.join("Data");
    std::fs::create_dir_all(&data).expect("testkit: create Data");
    std::fs::write(data.join(PLUGIN), plugin()).expect("testkit: write the plugin");
    let out = dir.join("mir");
    mir::extract(&mir::ExtractOptions {
        data_dir: data,
        plugins: vec![PLUGIN.to_owned()],
        out: out.clone(),
        slice: mir::Slice {
            name: "testrobot".into(),
            worldspace: "TRWorld".into(),
            x: 0..=0,
            y: 0..=0,
            interior_depth: 0,
        },
        jobs: 1,
        raw_store: mir::RawStore::All,
    })
    .expect("testkit: extract the office");
    let mir = mir::Mir::open(&out).expect("testkit: open the MIR");
    let module =
        crate::build(&mir, &slice(), &SimConfig::default()).expect("testkit: build the office");
    drop(mir);
    let _ = std::fs::remove_dir_all(&dir);
    module
}
