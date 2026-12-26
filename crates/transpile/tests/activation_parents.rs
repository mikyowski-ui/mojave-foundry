//! Activation parents (`transpile::activation_parents`): an invented house
//! of switches, doors, traps and relays, written as a plugin with `XAPR`
//! and `XAPD`, extracted with `mir`, built, lowered, and run in the
//! engine's VM with the test host. Every object runs the program the plan
//! attaches to it, with its own instance locals.
//!
//! Everything is invented; no game data.

mod support;

use std::collections::BTreeMap;
use std::sync::OnceLock;

use emit::map::ScriptSite;
use fnv_esm::fixture::{CellSpec, FALLOUT3_PLUGIN_VERSION, PluginBuilder, WorldSpec};
use fnv_esm::{
    Cell, Creature, FormId, PlacedKind, PlacedRef, RawRecord, Script, ScriptReference, World,
};
use support::{DUDE, Event, Instance, Obj};
use transpile::activation_parents::{DUE_AV, WAVE_AV};
use transpile::actor_state::{ACTIVATION_AV, DOOR_AV, av_global};
use transpile::ir::{
    BaseFiles, FormKey, Module, PlacedKind as Kind, PlacedLock, PlacedObject, PlacedPart,
    Placement, SimConfig, SimId, SimKind, SimSlice,
};
use transpile::lower_layer;
use transpile::lowered::{LowerFacts, LowerOutput};
use transpile::mailbox::FIRST_PARENT;

const PLUGIN: &str = "TestSwitches.esm";

// Bases.
const SWITCH: u32 = 0x800;
const DOOR: u32 = 0x801;
const SECRET: u32 = 0x802;
const TRIPWIRE: u32 = 0x803;
const TRAP: u32 = 0x804;
const VOLUME: u32 = 0x805;
const RELAY: u32 = 0x806;
const CLOCK: u32 = 0x807;
const LAMP: u32 = 0x808;
const ROBOT: u32 = 0x809;
const POD: u32 = 0x80A;
/// A door whose base has no display name.
const GATE: u32 = 0x80B;
/// A door that shuts itself.
const TIMED: u32 = 0x80C;
const LEVER: u32 = 0x80D;
/// A great door that is an activator, and what is in a way until it goes.
const GEAR: u32 = 0x80E;
const RUBBLE: u32 = 0x80F;
/// A desk that slides aside and has no script.
const DESK: u32 = 0x810;
const BOOM: u32 = 0x811;
/// `base + 0x20`: its script.
const SCRIPT: u32 = 0x20;

// References.
const R_NEAR: u32 = 0xC01;
const R_SLOW: u32 = 0xC02;
const R_HALL: u32 = 0xC03;
const R_GUARD: u32 = 0xC04;
const R_VAULT: u32 = 0xC05;
const R_HIDDEN: u32 = 0xC06;
const R_SECRET: u32 = 0xC07;
const R_CUPBOARD: u32 = 0xC08;
const R_WIRE: u32 = 0xC09;
const R_TRAP: u32 = 0xC0A;
const R_VOLUME: u32 = 0xC0B;
const R_GRATE: u32 = 0xC0C;
/// A switch the map stage did not place.
const R_BURIED: u32 = 0xC0D;
const R_HATCH: u32 = 0xC0E;
/// A switch not placed that nothing activates.
const R_LOST: u32 = 0xC0F;
const R_ORPHAN: u32 = 0xC10;
const R_RELAY: [u32; 3] = [0xC11, 0xC12, 0xC13];
const R_START: u32 = 0xC14;
const R_FAR: u32 = 0xC15;
const R_MIDDLE: u32 = 0xC16;
const R_ATTIC: u32 = 0xC17;
const R_REMOTE: u32 = 0xC18;
const R_CELLAR: u32 = 0xC19;
const R_CLOCK: u32 = 0xC1A;
const R_LAMP: u32 = 0xC1B;
/// A door nothing is linked to.
const R_PLAIN: u32 = 0xC1C;
const R_CALLER: u32 = 0xC1D;
const R_ROBOT: u32 = 0xC1E;
const R_POD: u32 = 0xC1F;
/// A nameless door a script opens.
const R_GATE: u32 = 0xC20;
/// A nameless door nothing opens.
const R_WALL: u32 = 0xC21;
/// A door that stands open until a script activates it, its only parent a
/// switch not placed.
const R_SHUT: u32 = 0xC22;
/// Doors whose state scripts read and set, one of them on the other map.
const R_PORCH: u32 = 0xC23;
const R_COAL: u32 = 0xC24;
/// Two doors of one base whose script asks for its own state.
const R_TIMED: [u32; 2] = [0xC25, 0xC26];
/// A switch whose script moves its linked door.
const R_LEVER: u32 = 0xC27;
const R_LINKED: u32 = 0xC28;
/// A great door, the switch that opens it, and a rock fall in two pieces.
const R_GEAR: u32 = 0xC29;
const R_CRANK: u32 = 0xC2A;
const R_RUBBLE: u32 = 0xC2B;
const R_DESK: u32 = 0xC2C;
/// A gate only a script moves, by its animation, its parent the crank.
const R_BOOM: u32 = 0xC2D;
/// The objects of the closed hexes and the second piece in the test world.
const PARTS: u32 = 0xD00;

const GLOBALS: [(u32, &str); 12] = [
    (0x840, "TSRefused"),
    (0x841, "TSTrip"),
    (0x842, "TSFired"),
    (0x843, "TSByWire"),
    (0x844, "TSRelayed"),
    (0x845, "TSCall"),
    (0x846, "TSWoken"),
    (0x847, "TSPodOpen"),
    (0x848, "TSPorchState"),
    (0x849, "TSCoalState"),
    (0x84A, "TSLinkedState"),
    (0x84B, "TSGearState"),
];

/// The house's two maps.
const HOUSE: u32 = 3;
const CELLAR: u32 = 4;

fn key(id: u32) -> FormKey {
    FormKey::new(PLUGIN, id)
}

/// The placed references: base, kind, map.
fn placed() -> Vec<(u32, u32, Kind, u32)> {
    use Kind::{Door, Scenery};
    let mut out = vec![
        (R_NEAR, SWITCH, Scenery, HOUSE),
        (R_SLOW, SWITCH, Scenery, HOUSE),
        (R_HALL, DOOR, Door, HOUSE),
        (R_GUARD, SWITCH, Scenery, HOUSE),
        (R_VAULT, DOOR, Door, HOUSE),
        (R_HIDDEN, SWITCH, Scenery, HOUSE),
        (R_SECRET, SECRET, Door, HOUSE),
        (R_CUPBOARD, DOOR, Door, HOUSE),
        (R_WIRE, TRIPWIRE, Scenery, HOUSE),
        (R_TRAP, TRAP, Scenery, HOUSE),
        (R_VOLUME, VOLUME, Scenery, HOUSE),
        (R_GRATE, DOOR, Door, HOUSE),
        (R_HATCH, DOOR, Door, HOUSE),
        (R_ORPHAN, DOOR, Door, HOUSE),
        (R_START, SWITCH, Scenery, HOUSE),
        (R_FAR, SWITCH, Scenery, HOUSE),
        (R_ATTIC, DOOR, Door, HOUSE),
        (R_REMOTE, SWITCH, Scenery, HOUSE),
        (R_CELLAR, DOOR, Door, CELLAR),
        (R_CLOCK, CLOCK, Scenery, HOUSE),
        (R_LAMP, LAMP, Scenery, HOUSE),
        (R_PLAIN, DOOR, Door, HOUSE),
        (R_CALLER, SWITCH, Scenery, HOUSE),
        (R_ROBOT, ROBOT, Kind::Critter, HOUSE),
        (R_POD, POD, Scenery, HOUSE),
        (R_GATE, GATE, Door, HOUSE),
        (R_WALL, GATE, Door, HOUSE),
        (R_SHUT, DOOR, Door, HOUSE),
        (R_PORCH, DOOR, Door, HOUSE),
        (R_COAL, DOOR, Door, CELLAR),
        (R_LEVER, LEVER, Scenery, HOUSE),
        (R_LINKED, DOOR, Door, HOUSE),
        (R_GEAR, GEAR, Scenery, HOUSE),
        (R_CRANK, SWITCH, Scenery, HOUSE),
        (R_RUBBLE, RUBBLE, Scenery, HOUSE),
        (R_DESK, DESK, Scenery, HOUSE),
        (R_BOOM, BOOM, Scenery, HOUSE),
    ];
    out.extend(R_RELAY.map(|r| (r, RELAY, Scenery, HOUSE)));
    out.extend(R_TIMED.map(|r| (r, TIMED, Door, HOUSE)));
    out
}

const SCRIPTS: [(u32, &str, &str); 11] = [
    (
        GEAR,
        "TSGearScript",
        "scn TSGearScript\n\
         begin OnActivate\n\
         \tif IsActionRef player == 1\n\
         \t\tset TSRefused to TSRefused + 1\n\
         \telse\n\
         \t\tset TSWoken to TSWoken + 10\n\
         \t\tActivate\n\
         \tendif\n\
         end\n",
    ),
    (
        SECRET,
        "TSSecretScript",
        "scn TSSecretScript\n\
         begin OnActivate\n\
         \tif IsActionRef player == 1\n\
         \t\tset TSRefused to TSRefused + 1\n\
         \telse\n\
         \t\tActivate\n\
         \tendif\n\
         end\n",
    ),
    (
        TRIPWIRE,
        "TSWireScript",
        "scn TSWireScript\n\
         begin OnActivate\n\
         \tset TSTrip to 2\n\
         end\n\
         begin GameMode\n\
         \tif TSTrip == 1\n\
         \t\tset TSTrip to 0\n\
         \t\tActivate\n\
         \tendif\n\
         end\n",
    ),
    (
        TRAP,
        "TSTrapScript",
        "scn TSTrapScript\n\
         ref who\n\
         begin OnActivate\n\
         \tset who to GetActionRef\n\
         \tset TSFired to TSFired + 1\n\
         \tif who == TSWireRef\n\
         \t\tset TSByWire to TSByWire + 1\n\
         \tendif\n\
         end\n",
    ),
    (
        VOLUME,
        "TSVolumeScript",
        "scn TSVolumeScript\n\
         begin OnTriggerEnter player\n\
         \tActivate\n\
         end\n",
    ),
    (
        RELAY,
        "TSRelayScript",
        "scn TSRelayScript\n\
         begin OnActivate\n\
         \tset TSRelayed to TSRelayed + 1\n\
         \tActivate\n\
         end\n",
    ),
    (
        ROBOT,
        "TSRobotScript",
        "scn TSRobotScript\n\
         begin OnActivate\n\
         \tif IsActionRef player == 0\n\
         \t\tset TSWoken to TSWoken + 1\n\
         \t\tActivate\n\
         \tendif\n\
         end\n",
    ),
    (
        POD,
        "TSPodScript",
        "scn TSPodScript\n\
         ref who\n\
         begin OnActivate\n\
         \tset who to GetActionRef\n\
         \tif who == TSRobotRef\n\
         \t\tset TSPodOpen to TSPodOpen + 1\n\
         \tendif\n\
         end\n",
    ),
    (
        CLOCK,
        "TSClockScript",
        "scn TSClockScript\n\
         begin GameMode\n\
         \tif TSCall == 1\n\
         \t\tset TSCall to 0\n\
         \t\tTSBuriedRef.Activate\n\
         \telseif TSCall == 2\n\
         \t\tset TSCall to 0\n\
         \t\tTSNearRef.Activate player\n\
         \telseif TSCall == 3\n\
         \t\tset TSCall to 0\n\
         \t\tTSVaultRef.Activate player\n\
         \telseif TSCall == 4\n\
         \t\tset TSCall to 0\n\
         \t\tTSGateRef.SetOpenState 1\n\
         \telseif TSCall == 5\n\
         \t\tset TSCall to 0\n\
         \t\tTSShutRef.Activate\n\
         \telseif TSCall == 6\n\
         \t\tset TSCall to 0\n\
         \t\tTSPorchRef.SetOpenState 1\n\
         \t\tTSCoalRef.SetOpenState 0\n\
         \telseif TSCall == 7\n\
         \t\tset TSCall to 0\n\
         \t\tTSPorchRef.SetOpenState 3\n\
         \t\tTSPorchRef.Lock\n\
         \telseif TSCall == 8\n\
         \t\tset TSCall to 0\n\
         \t\tTSPorchRef.Activate player\n\
         \telseif TSCall == 9\n\
         \t\tset TSCall to 0\n\
         \t\tTSGearRef.SetOpenState 0\n\
         \telseif TSCall == 10\n\
         \t\tset TSCall to 0\n\
         \t\tTSRubbleRef.Disable\n\
         \telseif TSCall == 11\n\
         \t\tset TSCall to 0\n\
         \t\tTSRubbleRef.Enable\n\
         \telseif TSCall == 12\n\
         \t\tset TSCall to 0\n\
         \t\tTSGearRef.Activate player\n\
         \telseif TSCall == 13\n\
         \t\tset TSCall to 0\n\
         \t\tTSGearRef.Activate player 1\n\
         \telseif TSCall == 14\n\
         \t\tset TSCall to 0\n\
         \t\tTSGearRef.Activate TSRobotRef\n\
         \telseif TSCall == 15\n\
         \t\tset TSCall to 0\n\
         \t\tTSBoomRef.PlayGroup Forward 1\n\
         \telseif TSCall == 16\n\
         \t\tset TSCall to 0\n\
         \t\tTSBoomRef.playgroup backward 1\n\
         \telseif TSCall == 17\n\
         \t\tset TSCall to 0\n\
         \t\tTSGearRef.PlayGroup Forward 1\n\
         \t\tTSBoomRef.PlayGroup Left 1\n\
         \tendif\n\
         \tset TSGearState to TSGearRef.GetOpenState\n\
         \tset TSPorchState to TSPorchRef.GetOpenState\n\
         \tset TSCoalState to TSCoalRef.GetOpenState\n\
         end\n",
    ),
    (
        TIMED,
        "TSTimedScript",
        "scn TSTimedScript\n\
         short waited\n\
         begin OnActivate\n\
         \tif TSTrip != 9\n\
         \t\tActivate\n\
         \tendif\n\
         end\n\
         begin GameMode\n\
         \tif GetOpenState == 1\n\
         \t\tset waited to waited + 1\n\
         \t\tif waited > 2\n\
         \t\t\tset waited to 0\n\
         \t\t\tSetOpenState 0\n\
         \t\tendif\n\
         \tendif\n\
         end\n",
    ),
    (
        LEVER,
        "TSLeverScript",
        "scn TSLeverScript\n\
         ref mylink\n\
         begin OnActivate\n\
         \tset mylink to GetLinkedRef\n\
         \tif mylink.GetOpenState == 3\n\
         \t\tmylink.SetOpenState 1\n\
         \telse\n\
         \t\tmylink.SetOpenState 0\n\
         \tendif\n\
         \tset TSLinkedState to mylink.GetOpenState\n\
         end\n",
    ),
];

fn zstr(text: &str) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    bytes
}

fn plugin() -> Vec<u8> {
    let mut p = PluginBuilder::new();
    p.version(FALLOUT3_PLUGIN_VERSION)
        .master_file(true)
        .author("transpile tests");
    for (form, sig, name) in [
        (SWITCH, b"ACTI", "TSSwitch"),
        (DOOR, b"DOOR", "TSDoor"),
        (SECRET, b"DOOR", "TSSecret"),
        (GATE, b"DOOR", "TSGate"),
        (TRIPWIRE, b"ACTI", "TSWire"),
        (TRAP, b"ACTI", "TSTrap"),
        (VOLUME, b"ACTI", "TSVolume"),
        (RELAY, b"ACTI", "TSRelay"),
        (CLOCK, b"ACTI", "TSClock"),
        (LAMP, b"ACTI", "TSLamp"),
        (POD, b"ACTI", "TSPod"),
        (TIMED, b"DOOR", "TSTimed"),
        (LEVER, b"ACTI", "TSLever"),
        (GEAR, b"ACTI", "TSGear"),
        (RUBBLE, b"STAT", "TSRubble"),
        (DESK, b"ACTI", "TSDesk"),
        (BOOM, b"ACTI", "TSBoom"),
    ] {
        let mut record = RawRecord::new(sig, form).with(b"EDID", zstr(name));
        if form != GATE {
            record = record.with(b"FULL", zstr(name));
        }
        if SCRIPTS.iter().any(|(base, _, _)| *base == form) {
            record = record.with(b"SCRI", (form + SCRIPT).to_le_bytes().to_vec());
        }
        p.add_raw(record);
    }
    let mut robot = Creature::new(ROBOT, "TSRobot", "House Robot", "");
    robot.common.script = Some(FormId(ROBOT + SCRIPT));
    p.add(robot);
    for (form, name) in GLOBALS {
        p.add_raw(
            RawRecord::new(b"GLOB", form)
                .with(b"EDID", zstr(name))
                .with(b"FNAM", vec![b's'])
                .with(b"FLTV", 0.0f32.to_le_bytes().to_vec()),
        );
    }
    for (base, name, source) in SCRIPTS {
        let mut script = Script::new(base + SCRIPT, name, source);
        script.body.references = GLOBALS
            .iter()
            .map(|(form, _)| *form)
            .chain([R_WIRE, R_BURIED, R_NEAR, R_VAULT, R_ROBOT, R_GATE, R_SHUT])
            .chain([R_PORCH, R_COAL, R_GEAR, R_RUBBLE, R_BOOM])
            .map(|r| ScriptReference::Form(FormId(r)))
            .collect();
        let local = match base {
            TRAP | POD => Some("who"),
            TIMED => Some("waited"),
            LEVER => Some("mylink"),
            _ => None,
        };
        script.body.locals = local
            .map(|name| fnv_esm::LocalVariable {
                index: 1,
                flags: u8::from(base == TIMED),
                name: Some(name.into()),
            })
            .into_iter()
            .collect();
        p.add(script);
    }
    let place = |form: u32, base: u32| {
        let at = [f32::from((form & 0xFF) as u16) * 40.0, 300.0, 0.0];
        let kind = if base == ROBOT {
            PlacedKind::Creature
        } else {
            PlacedKind::Object
        };
        let mut r = PlacedRef::new(kind, form, base, at, [0.0; 3]);
        r.common.editor_id = match form {
            R_WIRE => Some("TSWireRef".to_owned()),
            R_BURIED => Some("TSBuriedRef".to_owned()),
            R_NEAR => Some("TSNearRef".to_owned()),
            R_VAULT => Some("TSVaultRef".to_owned()),
            R_ROBOT => Some("TSRobotRef".to_owned()),
            R_GATE => Some("TSGateRef".to_owned()),
            R_SHUT => Some("TSShutRef".to_owned()),
            R_PORCH => Some("TSPorchRef".to_owned()),
            R_COAL => Some("TSCoalRef".to_owned()),
            R_GEAR => Some("TSGearRef".to_owned()),
            R_RUBBLE => Some("TSRubbleRef".to_owned()),
            R_BOOM => Some("TSBoomRef".to_owned()),
            _ => None,
        };
        match form {
            // Two switches, one of them slow; only they open it.
            R_HALL => r
                .with_activate_parent(R_NEAR, 0.0)
                .with_activate_parent(R_SLOW, 2.5)
                .parent_activate_only(),
            R_VAULT => r.with_activate_parent(R_GUARD, 0.0).parent_activate_only(),
            R_SECRET => r.with_activate_parent(R_HIDDEN, 0.5),
            // A door and a tripwire set the trap off.
            R_TRAP => r
                .with_activate_parent(R_CUPBOARD, 0.0)
                .with_activate_parent(R_WIRE, 0.0),
            R_GRATE => r.with_activate_parent(R_VOLUME, 0.0),
            R_HATCH => r.with_activate_parent(R_BURIED, 0.0).parent_activate_only(),
            R_ORPHAN => r.with_activate_parent(R_LOST, 0.0).parent_activate_only(),
            R_LEVER => {
                let mut r = r;
                r.linked_ref = Some(FormId(R_LINKED));
                r
            }
            // Open at first, like the next one.
            R_COAL => {
                let mut r = r;
                r.unknown
                    .push(fnv_esm::RawSubrecord::new(b"ONAM", Vec::new()));
                r
            }
            R_SHUT => {
                let mut r = r.with_activate_parent(R_LOST, 0.0).parent_activate_only();
                r.unknown
                    .push(fnv_esm::RawSubrecord::new(b"ONAM", Vec::new()));
                r
            }
            // The loop, entered at the first relay.
            r1 if r1 == R_RELAY[0] => r
                .with_activate_parent(R_RELAY[2], 0.0)
                .with_activate_parent(R_START, 0.0),
            r2 if r2 == R_RELAY[1] => r.with_activate_parent(R_RELAY[0], 0.0),
            r3 if r3 == R_RELAY[2] => r.with_activate_parent(R_RELAY[1], 0.0),
            // A chain over a switch that is not placed.
            R_MIDDLE => r.with_activate_parent(R_FAR, 1.0),
            R_ATTIC => r.with_activate_parent(R_MIDDLE, 1.0),
            R_CELLAR => r.with_activate_parent(R_REMOTE, 0.0),
            R_GEAR | R_DESK | R_BOOM => r.with_activate_parent(R_CRANK, 0.0),
            // A robot a switch wakes, in its pod.
            R_ROBOT => r.with_activate_parent(R_CALLER, 1.5),
            R_POD => r.with_activate_parent(R_ROBOT, 0.0),
            // Nothing happens to a lamp with no script.
            R_LAMP => r.with_activate_parent(R_NEAR, 0.0),
            _ => r,
        }
    };
    let mut cell = CellSpec::new(Cell::exterior(0x901, 0, 0));
    cell.temporary = placed()
        .iter()
        .map(|(form, base, _, _)| place(*form, *base))
        .chain([R_BURIED, R_LOST, R_MIDDLE].map(|r| place(r, SWITCH)))
        .collect();
    p.world(WorldSpec::new(World::new(0x900, "TSWorld")).with_cell(cell));
    p.build()
}

fn hex_of(reference: u32) -> u32 {
    10_000 + (reference & 0xFF) * 10
}

/// The further objects of a thing: two closed hexes beside it, on the
/// second of which nobody has a way out; the rocks have a second piece too.
fn parts_of(reference: u32) -> Vec<PlacedPart> {
    let hex = hex_of(reference);
    let closed = |n: u32, out| PlacedPart {
        elevation: 0,
        hex: hex + n,
        pid: 0x0200_0900,
        out,
    };
    let piece = PlacedPart {
        elevation: 0,
        hex: hex + 3,
        pid: 0x0200_0000 + RUBBLE,
        out: None,
    };
    match reference {
        R_GEAR | R_DESK | R_BOOM => vec![closed(0, Some(hex + 5)), closed(1, Some(hex + 5))],
        R_RUBBLE => vec![piece, closed(4, Some(hex + 6))],
        _ => Vec::new(),
    }
}

fn slice() -> SimSlice {
    let objects = placed()
        .iter()
        .enumerate()
        .map(|(i, &(reference, base, kind, map))| {
            let volume = reference == R_VOLUME;
            PlacedObject {
                map: if map == HOUSE { "tshouse" } else { "tscellar" }.into(),
                map_number: map,
                elevation: 0,
                hex: hex_of(reference),
                kind,
                object_id: (!volume).then_some(i as u32 + 1),
                pid: Some(0x0200_0000 + base),
                reference: Some(key(reference)),
                base: Some(key(base)),
                lock: (reference == R_VAULT).then_some(PlacedLock {
                    locked: true,
                    level: 255,
                    key: None,
                    key_pid: None,
                }),
                marker: volume,
                trigger: volume.then_some(2),
                parts: parts_of(reference),
                opens: matches!(reference, R_GEAR | R_DESK | R_BOOM),
                played: reference == R_BOOM,
                ..PlacedObject::default()
            }
        })
        .collect();
    let mut placement = Placement::new(objects);
    placement.sort();
    SimSlice {
        name: "testswitches".into(),
        placement,
        ..SimSlice::default()
    }
}

struct House {
    module: Module,
    out: LowerOutput,
}

fn house() -> &'static House {
    static HOUSE: OnceLock<House> = OnceLock::new();
    HOUSE.get_or_init(|| {
        let dir = tempfile::tempdir().expect("a directory");
        let data = dir.path().join("Data");
        std::fs::create_dir_all(&data).expect("Data");
        std::fs::write(data.join(PLUGIN), plugin()).expect("the plugin");
        let out = dir.path().join("mir");
        mir::extract(&mir::ExtractOptions {
            data_dir: data,
            plugins: vec![PLUGIN.to_owned()],
            out: out.clone(),
            slice: mir::Slice {
                name: "testswitches".into(),
                worldspace: "TSWorld".into(),
                x: 0..=0,
                y: 0..=0,
                interior_depth: 0,
            },
            jobs: 1,
            raw_store: mir::RawStore::All,
        })
        .expect("extracts");
        let mir = mir::Mir::open(&out).expect("opens");
        let module = transpile::build(&mir, &slice(), &SimConfig::default()).expect("builds");
        let mut facts = LowerFacts::of_slice(&slice());
        for (base, _, _) in SCRIPTS {
            facts
                .base_scripts
                .insert(key(base), SimId::of(SimKind::Script, &key(base + SCRIPT)));
        }
        let out = lower_layer(
            &module,
            &facts,
            &BaseFiles::default(),
            &SimConfig::default(),
        )
        .expect("lowers");
        House { module, out }
    })
}

fn global_of(id: &SimId) -> Option<usize> {
    house()
        .module
        .globals_in_allocation_order()
        .iter()
        .position(|g| g.id == *id)
}

/// One running object: its program and its instance locals.
struct Running {
    vm: Instance,
    locals: Vec<i32>,
}

/// The house in play.
struct Play {
    world: support::World,
    running: BTreeMap<u32, Running>,
    maps: BTreeMap<u32, u32>,
}

impl Play {
    fn new() -> Self {
        let house = house();
        let mut world = support::World::new(house.module.globals.len(), 0);
        // As the game starts them.
        for (value, global) in world
            .globals
            .iter_mut()
            .zip(house.module.globals_in_allocation_order())
        {
            *value = global.initial;
        }
        world.map_index = HOUSE as i32;
        world.game_time = 302_400;
        world.objects.get_mut(&DUDE).expect("the player").hex = 30_000;
        // Every slot's object, as the map script exports them.
        for (k, form) in house.module.refs.keys().enumerate() {
            let id = support::local_id(form);
            world
                .exports
                .insert(format!("r{}", k + 1).into_bytes(), id as i32);
        }
        let mut play = Self {
            world,
            running: BTreeMap::new(),
            maps: BTreeMap::new(),
        };
        for (reference, base, _, map) in placed() {
            play.maps.insert(reference, map);
            for part in parts_of(reference) {
                let id = PARTS + play.world.objects.len() as u32;
                play.world.objects.insert(
                    id,
                    Obj {
                        pid: part.pid as i32,
                        hex: part.hex as i32,
                        ..Obj::default()
                    },
                );
            }
            play.world.objects.insert(
                reference,
                Obj {
                    pid: (0x0200_0000 + base) as i32,
                    hex: hex_of(reference) as i32,
                    locked: reference == R_VAULT,
                    ..Obj::default()
                },
            );
            let Some(row) = row_of(reference) else {
                continue;
            };
            let plan = house
                .out
                .plan
                .programs
                .iter()
                .find(|p| p.row == row)
                .expect("the row's program");
            let bytes = &house.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
            play.world.self_obj = reference;
            play.world.locals = vec![0; plan.local_vars as usize];
            let vm = Instance::load(&plan.stem, bytes, &mut play.world);
            let locals = std::mem::take(&mut play.world.locals);
            play.running.insert(reference, Running { vm, locals });
            if reference == R_ROBOT {
                play.run(reference, "map_enter_p_proc");
            }
        }
        play
    }

    fn run(&mut self, reference: u32, procedure: &str) {
        let Some(running) = self.running.get_mut(&reference) else {
            return;
        };
        if !running.vm.has(procedure) {
            return;
        }
        self.world.self_obj = reference;
        self.world.locals = std::mem::take(&mut running.locals);
        running.vm.call(&mut self.world, procedure);
        running.locals = std::mem::take(&mut self.world.locals);
    }

    /// The player uses an object by hand: its use procedure, then, unless
    /// it overrides, the engine's own use (a door that is not locked opens
    /// or closes). Returns whether the engine's use ran.
    fn hand(&mut self, reference: u32) -> bool {
        self.used_by(DUDE, reference)
    }

    /// The same for any user, as a walker who comes to a shut door.
    fn used_by(&mut self, user: u32, reference: u32) -> bool {
        self.world.source_obj = user;
        self.world.transcript.clear();
        self.run(reference, "use_p_proc");
        self.world.source_obj = 0;
        let free = !self.world.transcript.contains(&Event::Overrides);
        let object = self.world.objects.get_mut(&reference).expect("an object");
        if free && !object.locked {
            object.open = !object.open;
        }
        free
    }

    /// One frame in a fight: no time passes, no timer runs. The engine
    /// serves the map update asked for before it, once for all requests.
    fn frame(&mut self) {
        if std::mem::take(&mut self.world.map_update_requests) == 0 {
            return;
        }
        let here = self.world.map_index as u32;
        for (reference, _, _, map) in placed() {
            if map == here {
                self.run(reference, "map_update_p_proc");
            }
        }
    }

    /// One second: every object of the map in play ticks.
    fn second(&mut self) {
        self.world.game_time += 10;
        self.world.fixed = 1;
        let here = self.world.map_index as u32;
        for (reference, _, _, map) in placed() {
            if map == here {
                let critter = reference == R_ROBOT;
                self.run(
                    reference,
                    if critter {
                        "critter_p_proc"
                    } else {
                        "timed_event_p_proc"
                    },
                );
            }
        }
    }

    fn seconds(&mut self, n: u32) {
        (0..n).for_each(|_| self.second());
    }

    fn open(&self, reference: u32) -> bool {
        self.world.objects[&reference].open
    }

    /// Whether a thing and all its further objects are there (`Some(true)`),
    /// or none of them (`Some(false)`).
    fn there(&self, reference: u32) -> Option<bool> {
        let own = [hex_of(reference)].into_iter();
        let hexes: Vec<i32> = own
            .chain(parts_of(reference).iter().map(|p| p.hex))
            .map(|h| h as i32)
            .collect();
        let shown: Vec<bool> = self
            .world
            .objects
            .iter()
            .filter(|(id, o)| **id != DUDE && hexes.contains(&o.hex))
            .map(|(_, o)| !o.hidden)
            .collect();
        assert_eq!(shown.len(), 1 + parts_of(reference).len());
        shown.iter().all(|s| *s == shown[0]).then_some(shown[0])
    }

    fn get(&self, name: &str) -> i32 {
        self.world.globals[named(name)]
    }

    fn set(&mut self, name: &str, value: i32) {
        self.world.globals[named(name)] = value;
    }

    fn state(&self, reference: u32, av: u32) -> i32 {
        self.world.globals[global_of(&av_global(&key(reference), av)).expect("a global")]
    }
}

fn named(name: &str) -> usize {
    house()
        .module
        .globals_in_allocation_order()
        .iter()
        .position(|g| g.name.ends_with(&name.to_uppercase()))
        .unwrap_or_else(|| panic!("no global {name}"))
}

/// The `scripts.lst` row attached to a placed reference, if any.
fn row_of(reference: u32) -> Option<u32> {
    let slice = slice();
    let object = slice
        .placement
        .objects
        .iter()
        .find(|o| o.reference.as_ref() == Some(&key(reference)))?;
    house()
        .out
        .plan
        .maps
        .iter()
        .filter(|m| m.map == object.map)
        .flat_map(|m| &m.attachments)
        .find(|a| match &a.site {
            ScriptSite::Object { id, .. } => Some(*id) == object.object_id,
            ScriptSite::Spatial { hex, .. } => {
                object.trigger.is_some() && *hex == object.hex as i32
            }
        })
        .map(|a| a.script_index)
}

#[test]
fn the_links_of_the_source_reach_the_module() {
    let a = &house().module.activations;
    let children = |r: u32| -> Vec<(FormKey, u32)> {
        a.links
            .get(&key(r))
            .map(|l| l.iter().map(|x| (x.child.clone(), x.delay)).collect())
            .unwrap_or_default()
    };
    // The lamp, which nothing would happen to, is left out.
    assert_eq!(children(R_NEAR), [(key(R_HALL), 0)]);
    assert_eq!(children(R_SLOW), [(key(R_HALL), 25)]);
    assert_eq!(
        a.parents[&key(R_HALL)],
        [key(R_NEAR), key(R_SLOW)],
        "several parents of one child"
    );
    // Over the switch that is not placed, the delays added.
    assert_eq!(children(R_FAR), [(key(R_ATTIC), 20)]);
    // Not placed: only for the script that activates it.
    assert_eq!(children(R_BURIED), [(key(R_HATCH), 0)]);
    assert_eq!(children(R_LOST), []);
    assert_eq!(
        a.no_hand.iter().cloned().collect::<Vec<_>>(),
        [
            key(R_HALL),
            key(R_VAULT),
            key(R_HATCH),
            key(R_GATE),
            key(R_SHUT)
        ],
        "the orphan's parent cannot act: it stays open to the hand"
    );
    assert_eq!(
        a.loops.keys().cloned().collect::<Vec<_>>(),
        R_RELAY.map(key)
    );
    assert_eq!(
        a.asks.iter().cloned().collect::<Vec<_>>(),
        [key(R_TRAP), key(R_POD)]
    );
    assert!(
        house()
            .module
            .diagnostics
            .iter()
            .any(|d| d.subject == key(R_ORPHAN).to_string()),
        "the orphan is reported"
    );
}

#[test]
fn only_objects_on_a_link_get_a_program() {
    assert!(row_of(R_NEAR).is_some(), "a switch with no script");
    assert!(row_of(R_HALL).is_some(), "a door with no script");
    assert!(row_of(R_PLAIN).is_none(), "a door on no link");
    assert!(row_of(R_LAMP).is_none(), "a lamp nothing happens to");
    assert!(row_of(R_ORPHAN).is_none());
    for (reference, av) in [
        (R_NEAR, ACTIVATION_AV),
        (R_HALL, DUE_AV),
        (R_RELAY[0], WAVE_AV),
    ] {
        assert!(global_of(&av_global(&key(reference), av)).is_some());
    }
    assert!(global_of(&av_global(&key(R_VAULT), DUE_AV)).is_none());
    assert!(global_of(&av_global(&key(R_HALL), WAVE_AV)).is_none());
}

#[test]
fn a_switch_opens_its_door_and_the_hand_does_not() {
    let mut play = Play::new();
    assert!(!play.hand(R_HALL), "parent activate only");
    play.second();
    assert!(!play.open(R_HALL));
    assert!(!play.hand(R_NEAR), "a switch does nothing else");
    assert!(!play.open(R_HALL), "at the door's next tick");
    play.second();
    assert!(play.open(R_HALL));
    play.seconds(3);
    assert!(play.open(R_HALL), "once");
    // Again: it closes.
    play.hand(R_NEAR);
    play.second();
    assert!(!play.open(R_HALL));
    // A door on no link opens by hand as ever.
    assert!(play.hand(R_PLAIN));
    assert!(play.open(R_PLAIN));
}

#[test]
fn a_door_only_the_story_opens_refuses_the_hand() {
    let mut play = Play::new();
    play.world.one_frame = true;
    // No name: a script opens it.
    assert!(!play.hand(R_GATE));
    assert!(!play.open(R_GATE));
    play.set("TSCall", 4);
    play.second();
    assert!(play.open(R_GATE));
    assert!(!play.hand(R_GATE), "nor does the hand close it");
    // With nothing to open it, it is left to the hand.
    assert!(row_of(R_WALL).is_none());
    // Its parent cannot act, but a script activates the door itself, which
    // stands open until then, also on a later visit.
    assert!(!play.open(R_SHUT));
    play.run(R_SHUT, "map_enter_p_proc");
    assert!(play.open(R_SHUT));
    assert!(!play.hand(R_SHUT));
    play.set("TSCall", 5);
    play.seconds(2);
    assert!(!play.open(R_SHUT));
    play.run(R_SHUT, "map_enter_p_proc");
    assert!(!play.open(R_SHUT));
    assert!(!play.hand(R_SHUT));
    // A switch opens and closes its door by the program's own memory.
    for open in [true, false, true] {
        play.hand(R_NEAR);
        play.second();
        assert_eq!(play.open(R_HALL), open);
    }
}

#[test]
fn a_door_keeps_the_open_state_scripts_read() {
    let mut play = Play::new();
    play.world.one_frame = true;
    let state = |play: &Play, r: u32| play.state(r, DOOR_AV);
    // By hand: open, and shut again, though the picture has one frame.
    play.second();
    assert_eq!(play.get("TSPorchState"), 3);
    assert!(play.hand(R_PORCH), "the engine opens it");
    play.second();
    assert_eq!(play.get("TSPorchState"), 1);
    assert!(play.open(R_PORCH));
    assert!(!play.hand(R_PORCH), "its program shuts it");
    play.second();
    assert_eq!(play.get("TSPorchState"), 3);
    assert!(!play.open(R_PORCH));
    // Somebody walks through: open, and it stays so for the next one.
    assert!(play.used_by(R_ROBOT, R_PORCH));
    assert_eq!(state(&play, R_PORCH), 1);
    assert!(!play.used_by(R_ROBOT, R_PORCH));
    assert!(play.open(R_PORCH));
    assert_eq!(state(&play, R_PORCH), 1);
    // A script shuts it with the state "closed" (3) and locks it: the hand
    // gets nowhere, and it reads shut.
    play.set("TSCall", 7);
    play.second();
    assert_eq!(play.get("TSPorchState"), 3);
    assert!(!play.open(R_PORCH));
    assert!(!play.hand(R_PORCH));
    assert_eq!(state(&play, R_PORCH), 3);
    // `SetOpenState` opens a locked door, which stays locked.
    play.set("TSCall", 6);
    play.second();
    assert_eq!(play.get("TSPorchState"), 1);
    assert!(play.open(R_PORCH));
    assert!(play.world.objects[&R_PORCH].locked);
}

#[test]
fn a_door_a_script_activates_shuts_when_open() {
    let mut play = Play::new();
    play.world.one_frame = true;
    for open in [true, false, true] {
        play.set("TSCall", 8);
        play.seconds(2);
        assert_eq!(play.open(R_PORCH), open);
        play.second();
        assert_eq!(play.get("TSPorchState"), if open { 1 } else { 3 });
    }
}

#[test]
fn an_activation_acts_at_the_next_frame_though_time_stands_still() {
    let mut play = Play::new();
    play.world.one_frame = true;
    // A script activates a door, and the fight begins: only frames.
    play.world.fixed = 1;
    for open in [true, false, true] {
        play.set("TSCall", 8);
        play.run(R_CLOCK, "timed_event_p_proc");
        assert_eq!(play.state(R_PORCH, ACTIVATION_AV), -1, "asked");
        play.frame();
        assert_eq!(play.open(R_PORCH), open);
        assert_eq!(play.state(R_PORCH, DOOR_AV), if open { 1 } else { 3 });
        // Nothing is asked again: the next frame moves nothing.
        play.frame();
        assert_eq!(play.open(R_PORCH), open);
    }
    // A switch and its door.
    play.hand(R_NEAR);
    play.frame();
    assert!(play.open(R_HALL));
    // A script's switch, which passes it on to its door: one frame when the
    // door's program runs after the switch's, else two.
    play.set("TSCall", 2);
    play.run(R_CLOCK, "timed_event_p_proc");
    play.frame();
    play.frame();
    assert!(!play.open(R_HALL));
    // A door with a delay waits for the time, which stands still.
    play.hand(R_SLOW);
    play.frame();
    play.frame();
    assert!(!play.open(R_HALL));
    play.seconds(3);
    assert!(play.open(R_HALL));
    // A child on another map is left to that map's own timer.
    play.world.map_update_requests = 0;
    play.hand(R_REMOTE);
    assert_eq!(play.state(R_CELLAR, ACTIVATION_AV), FIRST_PARENT);
    assert_eq!(play.world.map_update_requests, 0);
}

#[test]
fn a_door_on_another_map_is_read_and_set_from_here() {
    let mut play = Play::new();
    play.world.one_frame = true;
    // The source has it open, which its own map has not shown yet.
    play.second();
    assert_eq!(play.get("TSCoalState"), 1);
    // Shut from here: found shut there.
    play.set("TSCall", 6);
    play.second();
    assert_eq!(play.get("TSCoalState"), 3);
    play.world.map_index = CELLAR as i32;
    play.run(R_COAL, "map_enter_p_proc");
    assert!(!play.open(R_COAL));
    // Opened there by hand, read from here; a later visit finds it open.
    play.hand(R_COAL);
    play.world.map_index = HOUSE as i32;
    play.second();
    assert_eq!(play.get("TSCoalState"), 1);
    play.run(R_COAL, "map_enter_p_proc");
    assert!(play.open(R_COAL));
}

#[test]
fn doors_of_one_base_each_keep_their_own_state() {
    let mut play = Play::new();
    play.world.one_frame = true;
    let [a, b] = R_TIMED;
    play.hand(a);
    assert_eq!((play.state(a, DOOR_AV), play.state(b, DOOR_AV)), (1, 3));
    assert!(play.open(a));
    // Its script counts while it reads open, then shuts it.
    play.seconds(2);
    assert!(play.open(a));
    play.second();
    assert!(!play.open(a));
    assert_eq!(play.state(a, DOOR_AV), 3);
    // A block that does not `Activate` moves nothing.
    play.set("TSTrip", 9);
    assert!(!play.hand(b));
    assert_eq!(play.state(b, DOOR_AV), 3);
}

#[test]
fn a_linked_door_is_read_and_set_through_a_variable() {
    let mut play = Play::new();
    play.world.one_frame = true;
    for open in [true, false, true] {
        play.hand(R_LEVER);
        assert_eq!(play.open(R_LINKED), open);
        assert_eq!(play.get("TSLinkedState"), if open { 1 } else { 3 });
        assert_eq!(play.state(R_LINKED, DOOR_AV), if open { 1 } else { 3 });
    }
}

#[test]
fn a_delay_runs_from_the_use() {
    let mut play = Play::new();
    play.hand(R_SLOW);
    play.seconds(2);
    assert!(!play.open(R_HALL), "2 of 2.5 seconds");
    play.second();
    assert!(play.open(R_HALL));
    // One activation waits at a time: the first.
    play.hand(R_SLOW);
    play.hand(R_NEAR);
    play.seconds(2);
    assert!(play.open(R_HALL));
    play.second();
    assert!(!play.open(R_HALL));
}

#[test]
fn a_door_locked_for_a_key_opens_for_its_switch() {
    let mut play = Play::new();
    assert!(!play.hand(R_VAULT));
    // Nor for a script that activates it for the player.
    play.set("TSCall", 3);
    play.seconds(2);
    assert!(!play.open(R_VAULT));
    play.hand(R_GUARD);
    play.second();
    assert!(play.open(R_VAULT));
}

#[test]
fn a_child_sees_its_parent_as_the_action_reference() {
    let mut play = Play::new();
    // The secret door refuses the player and opens for its switch.
    assert!(!play.hand(R_SECRET));
    assert_eq!(play.get("TSRefused"), 1);
    play.hand(R_HIDDEN);
    play.second();
    assert!(play.open(R_SECRET));
    assert_eq!(play.get("TSRefused"), 1);
    // The trap tells the tripwire from the cupboard.
    play.set("TSTrip", 1);
    play.seconds(2);
    assert_eq!((play.get("TSFired"), play.get("TSByWire")), (1, 1));
    // A door that is a parent opens by hand and sets it off.
    assert!(play.hand(R_CUPBOARD));
    assert!(play.open(R_CUPBOARD));
    play.second();
    assert_eq!((play.get("TSFired"), play.get("TSByWire")), (2, 1));
}

#[test]
fn a_parent_whose_blocks_do_not_activate_it_passes_nothing_on() {
    let mut play = Play::new();
    // The hand disarms the tripwire.
    play.hand(R_WIRE);
    assert_eq!(play.get("TSTrip"), 2);
    play.seconds(3);
    assert_eq!(play.get("TSFired"), 0);
}

#[test]
fn a_trigger_volume_activates_its_children() {
    let mut play = Play::new();
    let player = play.world.objects.get_mut(&DUDE).expect("the player");
    player.hex = hex_of(R_VOLUME) as i32;
    play.world.source_obj = DUDE;
    play.run(R_VOLUME, "spatial_p_proc");
    play.world.source_obj = 0;
    play.second();
    assert!(play.open(R_GRATE));
}

#[test]
fn a_script_activates_the_children_of_a_switch_with_no_object() {
    let mut play = Play::new();
    assert!(!play.hand(R_HATCH));
    play.set("TSCall", 1);
    play.seconds(2);
    assert!(play.open(R_HATCH));
    // And a placed switch by its name, for the player.
    play.set("TSCall", 2);
    play.seconds(3);
    assert!(play.open(R_HALL));
}

#[test]
fn a_child_no_parent_can_activate_stays_open_to_the_hand() {
    let mut play = Play::new();
    assert!(play.hand(R_ORPHAN));
    assert!(play.open(R_ORPHAN));
}

#[test]
fn a_loop_runs_each_member_once() {
    let mut play = Play::new();
    play.hand(R_START);
    play.seconds(12);
    assert_eq!(play.get("TSRelayed"), 3);
    // From the middle of the loop, by hand.
    play.hand(R_RELAY[1]);
    play.seconds(12);
    assert_eq!(play.get("TSRelayed"), 6);
    for r in R_RELAY {
        assert_eq!(play.state(r, ACTIVATION_AV), 0);
        assert_eq!(play.state(r, WAVE_AV), 0, "the next one starts anew");
    }
}

#[test]
fn a_chain_goes_on_over_a_switch_that_is_not_placed() {
    let mut play = Play::new();
    play.hand(R_FAR);
    play.second();
    assert!(!play.open(R_ATTIC));
    play.second();
    assert!(play.open(R_ATTIC));
}

#[test]
fn a_child_on_another_map_waits_for_it() {
    let mut play = Play::new();
    play.hand(R_REMOTE);
    play.seconds(5);
    assert!(!play.open(R_CELLAR));
    assert_eq!(play.state(R_CELLAR, ACTIVATION_AV), FIRST_PARENT);
    play.world.map_index = CELLAR as i32;
    play.second();
    assert!(play.open(R_CELLAR));
    assert_eq!(play.state(R_CELLAR, ACTIVATION_AV), 0);
}

#[test]
fn a_switch_wakes_a_robot_and_the_robot_opens_its_pod() {
    let mut play = Play::new();
    // The player talking to it is not its switch.
    play.world.source_obj = DUDE;
    play.run(R_ROBOT, "talk_p_proc");
    play.world.source_obj = 0;
    play.seconds(2);
    assert_eq!((play.get("TSWoken"), play.get("TSPodOpen")), (0, 0));
    play.hand(R_CALLER);
    play.second();
    assert_eq!(play.get("TSWoken"), 0, "1 of 1.5 seconds");
    play.seconds(2);
    assert_eq!((play.get("TSWoken"), play.get("TSPodOpen")), (1, 1));
    play.seconds(3);
    assert_eq!((play.get("TSWoken"), play.get("TSPodOpen")), (1, 1));
}

#[test]
fn a_great_door_gives_its_way_free_when_it_opens() {
    let mut play = Play::new();
    // Shut at first; the hand is refused by its script.
    play.run(R_GEAR, "map_enter_p_proc");
    assert_eq!(play.there(R_GEAR), Some(true));
    play.hand(R_GEAR);
    assert_eq!((play.get("TSRefused"), play.there(R_GEAR)), (1, Some(true)));
    play.second();
    assert_eq!(play.get("TSGearState"), 3);
    // Its switch opens it, at once, also in a fight.
    play.hand(R_CRANK);
    play.frame();
    assert_eq!(play.there(R_GEAR), Some(false));
    assert_eq!(play.there(R_DESK), Some(false), "with no script");
    assert_eq!(play.state(R_GEAR, DOOR_AV), 1);
    play.second();
    assert_eq!(play.state(R_GEAR, DOOR_AV), 1, "stays");
    assert_eq!(play.get("TSGearState"), 1);
    // Come back to its map: still open.
    play.world
        .objects
        .get_mut(&R_GEAR)
        .expect("the door")
        .hidden = false;
    play.run(R_GEAR, "map_enter_p_proc");
    assert_eq!(play.there(R_GEAR), Some(false));
    // It shuts by a script while the player stands in it: he is put out.
    let hex = hex_of(R_GEAR) as i32;
    play.world.objects.get_mut(&DUDE).expect("the player").hex = hex + 1;
    play.set("TSCall", 9);
    play.run(R_CLOCK, "timed_event_p_proc");
    assert_eq!(play.world.objects[&DUDE].hex, hex + 5);
    assert_eq!(play.there(R_GEAR), Some(true));
    assert_eq!(play.state(R_GEAR, DOOR_AV), 3);
    // Beside it he is left where he is.
    play.world.objects.get_mut(&DUDE).expect("the player").hex = hex + 2;
    play.set("TSCall", 9);
    play.run(R_CLOCK, "timed_event_p_proc");
    assert_eq!(play.world.objects[&DUDE].hex, hex + 2);
}

#[test]
fn a_gate_a_script_plays_opens_by_that_alone() {
    let mut play = Play::new();
    play.world.fixed = 1;
    play.run(R_BOOM, "map_enter_p_proc");
    assert_eq!(play.there(R_BOOM), Some(true));
    // Neither the hand nor a switch moves it.
    play.hand(R_BOOM);
    play.frame();
    play.hand(R_CRANK);
    play.frame();
    assert_eq!(play.there(R_GEAR), Some(false));
    assert_eq!(play.there(R_BOOM), Some(true));
    // Another animation does not either, and none moves what is activated.
    play.hand(R_CRANK);
    play.frame();
    assert_eq!(play.there(R_GEAR), Some(true));
    for (call, there) in [
        (17, true),
        (15, false),
        (15, false),
        (16, true),
        (15, false),
    ] {
        play.set("TSCall", call);
        play.run(R_CLOCK, "timed_event_p_proc");
        assert_eq!(play.there(R_BOOM), Some(there), "call {call}");
        assert_eq!(play.there(R_GEAR), Some(true));
    }
    // Come back to its map: still open.
    let gate = play.world.objects.get_mut(&R_BOOM);
    gate.expect("the gate").hidden = false;
    play.run(R_BOOM, "map_enter_p_proc");
    assert_eq!(play.there(R_BOOM), Some(false));
}

#[test]
fn a_script_takes_away_every_piece_of_a_thing_and_what_it_closes() {
    let mut play = Play::new();
    play.world.fixed = 1;
    let hex = hex_of(R_RUBBLE) as i32;
    for (call, there) in [(10, false), (11, true), (10, false)] {
        play.world.objects.get_mut(&DUDE).expect("the player").hex = hex + 4;
        play.set("TSCall", call);
        play.run(R_CLOCK, "timed_event_p_proc");
        // Whoever stands where it comes is put beside it.
        let stands = play.world.objects[&DUDE].hex;
        assert_eq!(stands, if there { hex + 6 } else { hex + 4 });
        play.world.objects.get_mut(&DUDE).expect("the player").hex = 30_000;
        assert_eq!(play.there(R_RUBBLE), Some(there));
    }
}

#[test]
fn a_script_opens_a_door_whose_blocks_refuse_the_player() {
    let mut play = Play::new();
    play.world.fixed = 1;
    play.run(R_GEAR, "map_enter_p_proc");
    // With the flag its blocks run, for the player: refused.
    play.set("TSCall", 13);
    play.run(R_CLOCK, "timed_event_p_proc");
    play.frame();
    assert_eq!((play.get("TSRefused"), play.there(R_GEAR)), (1, Some(true)));
    // Without it the door does what a door does, open and shut.
    for there in [false, true, false] {
        play.set("TSCall", 12);
        play.run(R_CLOCK, "timed_event_p_proc");
        assert_eq!(play.state(R_GEAR, ACTIVATION_AV), -1);
        play.frame();
        assert_eq!(play.there(R_GEAR), Some(there));
        assert_eq!(play.state(R_GEAR, ACTIVATION_AV), 0);
    }
    assert_eq!((play.get("TSRefused"), play.get("TSWoken")), (1, 0));
    // For anybody else its blocks run also without it.
    play.set("TSCall", 14);
    play.run(R_CLOCK, "timed_event_p_proc");
    assert_eq!(play.state(R_GEAR, ACTIVATION_AV), 2);
    play.frame();
    assert_eq!(play.there(R_GEAR), Some(true));
    assert_eq!(play.get("TSWoken"), 10);
}
