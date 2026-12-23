//! Presence across door-linked maps (spec 7.6, `transpile::packages`
//! notes, "Presence"): an invented town of three maps joined by teleport
//! doors (A to B, B to C), built from in-memory records and lowered, every
//! program checked by the engine's loader and stack model and run in its VM
//! with the test host.
//!
//! - **The doctor** stands on map A (her own reference) and has a presence
//!   copy on map B. From 8:00 to 18:00 her package walks her to the lab on
//!   B, otherwise to her bed on A. At map entry each instance decides at
//!   once: the copy shows itself on B by day and the original hides on A;
//!   by night the reverse. Watched, the shown instance walks to the door
//!   that leads where she belongs, then hides; the other appears at the
//!   door that leads from home. Her enable parent, her shared dead global
//!   and a quest's `MoveTo` (a presence move, which wins over her packages)
//!   decide too.
//! - **The farmer** stands on A; his package is on map C, two doors away,
//!   where his copy stands (none on B): he leaves A by the door to B.
//! - **The nomad**'s own reference is on no map of the layer; only his copy
//!   on B is: shown by day, hidden by night.
//! - **No copies**: the same town without them gains no presence code, and
//!   the doors change nothing.
//!
//! Everything is invented; no game data.

mod support;

use std::collections::BTreeMap;
use std::sync::OnceLock;

use support::{DUDE, Instance, Obj, World, assert_program_ok};
use transpile::ir::{
    BaseFiles, FormKey, HexAt, Module, PlacedGroup, PlacedKind, PlacedObject, Placement, SimConfig,
    SimId, SimKind, SimSlice, actor_sub, quest_sub,
};
use transpile::lowered::{LowerFacts, LowerOutput, ProgramPlan};
use transpile::package_bus::{at, presence_global};
use transpile::source::{
    SimSource, SourceActor, SourceBase, SourceBody, SourceLocation, SourceLogEntry, SourceName,
    SourcePackage, SourceQuest, SourceRef, SourceScript, SourceStage, SourceTarget,
};

const PLUGIN: &str = "doortown.esm";
const MAP_A: &str = "tpra";
const MAP_B: &str = "tprb";
const MAP_C: &str = "tprc";
const MAPS: [&str; 3] = [MAP_A, MAP_B, MAP_C];

const QUEST: u32 = 0x100;
const DOC: u32 = 0x110;
const FARMER: u32 = 0x111;
const NOMAD: u32 = 0x112;
const P_LAB: u32 = 0x120;
const P_BED: u32 = 0x121;
const P_YARD: u32 = 0x122;
const P_ROUNDS: u32 = 0x123;
const MARKER: u32 = 0x130;
const SWITCH: u32 = 0x131;
const DOC_SCRIPT: u32 = 0x132;
const R_DOC: u32 = 0x200;
const R_FARMER: u32 = 0x201;
const R_NOMAD: u32 = 0x202;
const R_LAB: u32 = 0x203;
const R_BED: u32 = 0x204;
const R_YARD: u32 = 0x205;
const R_SPOT: u32 = 0x206;
const R_SWITCH: u32 = 0x207;

const DOC_HEX: u32 = 10_100;
const FARMER_HEX: u32 = 10_110;
const BED_HEX: u32 = 10_200;
const SWITCH_HEX: u32 = 10_300;
const DOC_COPY_HEX: u32 = 12_100;
const NOMAD_COPY_HEX: u32 = 12_150;
const LAB_HEX: u32 = 12_200;
const SPOT_HEX: u32 = 12_300;
const FARMER_COPY_HEX: u32 = 14_100;
const YARD_HEX: u32 = 14_200;
/// The teleport doors: A to B, B to A, B to C, C to B.
const DOOR_AB: u32 = 10_500;
const DOOR_BA: u32 = 12_500;
const DOOR_BC: u32 = 12_600;
const DOOR_CB: u32 = 14_500;

/// Ticks of an hour (the test host's `game_time_hour`).
const HOUR: i32 = 36_000;

fn key(id: u32) -> FormKey {
    FormKey::new(PLUGIN, id)
}

fn number(map: &str) -> u32 {
    MAPS.iter().position(|m| *m == map).unwrap() as u32 + 1
}

/// The world object of a placement: map A objects 101.., B 201.., C 301...
fn object(map: &str, id: u32) -> u32 {
    number(map) * 100 + id
}

fn body(source: &str) -> SourceBody {
    SourceBody {
        source: source.to_owned(),
        vars: Vec::new(),
        references: Vec::new(),
    }
}

fn actor(editor_id: &str, packages: Vec<FormKey>) -> SourceActor {
    SourceActor {
        editor_id: Some(editor_id.to_owned()),
        sig: "NPC_".to_owned(),
        script: None,
        packages,
        factions: Vec::new(),
        voice: None,
        race: None,
        class: None,
        female: false,
        actor_flags: 0,
        ai: None,
    }
}

/// A travel package to a reference, from `hour` for 10 hours (or any
/// time).
fn travel(editor_id: &str, near: u32, hour: Option<i8>) -> SourcePackage {
    SourcePackage {
        editor_id: Some(editor_id.to_owned()),
        package_type: 6,
        flags: 0,
        behaviour_flags: 0,
        type_flags: 0,
        schedule: hour.map(|h| (-1, -1, 0, h, 10)),
        location: Some(SourceLocation {
            location_type: 0,
            form: Some(key(near)),
            value: 0,
            radius: 0,
        }),
        target: None,
        conditions: Vec::new(),
        events: Vec::new(),
        topic: None,
        patrol_repeats: None,
    }
}

fn placed(map: &str, reference: u32, base: u32, hex: u32, id: Option<u32>) -> PlacedObject {
    let marker = id.is_none();
    PlacedObject {
        map: map.to_owned(),
        map_number: number(map),
        elevation: 0,
        hex,
        kind: if base == MARKER || base == SWITCH {
            PlacedKind::Scenery
        } else {
            PlacedKind::Critter
        },
        object_id: id,
        pid: (!marker).then_some(0x0100_0000 + base),
        reference: Some(key(reference)),
        base: Some(key(base)),
        marker,
        ..PlacedObject::default()
    }
}

/// The map stage's hidden presence copy of a reference.
fn copy(map: &str, reference: u32, base: u32, hex: u32, id: u32) -> PlacedObject {
    let mut o = placed(map, reference, base, hex, Some(id));
    o.presence = true;
    o.hidden = true;
    o
}

fn door(map: &str, id: u32, hex: u32, to: &str) -> (FormKey, HexAt, String) {
    let _ = map;
    (key(0x300 + id), HexAt { elevation: 0, hex }, to.to_owned())
}

/// The town's records and its placement on three maps, with or without
/// the presence copies.
fn town_source(copies: bool) -> (SimSource, SimSlice) {
    let mut s = SimSource {
        game: "fallout3".to_owned(),
        plugins: vec![PLUGIN.to_owned()],
        ..SimSource::default()
    };
    let named: &[(u32, &str, &str)] = &[
        (QUEST, "QUST", "PrQuest"),
        (DOC, "NPC_", "PrDoc"),
        (FARMER, "NPC_", "PrFarmer"),
        (NOMAD, "NPC_", "PrNomad"),
        (P_LAB, "PACK", "PrLabPackage"),
        (P_BED, "PACK", "PrBedPackage"),
        (P_YARD, "PACK", "PrYardPackage"),
        (P_ROUNDS, "PACK", "PrRoundsPackage"),
        (MARKER, "STAT", "PrMarker"),
        (SWITCH, "STAT", "PrSwitch"),
        (DOC_SCRIPT, "SCPT", "PrDocScript"),
        (R_DOC, "ACHR", "PrDocRef"),
        (R_FARMER, "ACHR", "PrFarmerRef"),
        (R_NOMAD, "ACHR", "PrNomadRef"),
        (R_LAB, "REFR", "PrLab"),
        (R_BED, "REFR", "PrBed"),
        (R_YARD, "REFR", "PrYard"),
        (R_SPOT, "REFR", "PrSpot"),
        (R_SWITCH, "REFR", "PrSwitchRef"),
    ];
    for &(id, sig, name) in named {
        s.names.push(SourceName {
            form: key(id),
            sig: sig.to_owned(),
            editor_id: name.to_owned(),
        });
    }
    s.names.sort();
    let refs: &[(u32, &str, u32)] = &[
        (R_DOC, "ACHR", DOC),
        (R_FARMER, "ACHR", FARMER),
        (R_NOMAD, "ACHR", NOMAD),
        (R_LAB, "REFR", MARKER),
        (R_BED, "REFR", MARKER),
        (R_YARD, "REFR", MARKER),
        (R_SPOT, "REFR", MARKER),
        (R_SWITCH, "REFR", SWITCH),
    ];
    for &(reference, sig, base) in refs {
        let editor_id = named
            .iter()
            .find(|(id, _, _)| *id == reference)
            .map(|(_, _, n)| (*n).to_owned());
        s.refs.insert(
            key(reference),
            SourceRef {
                sig: sig.to_owned(),
                editor_id,
                base: Some(key(base)),
                linked_ref: None,
                // The doctor's enable parent: a switch on map A.
                enable_parent: (reference == R_DOC).then(|| (key(R_SWITCH), false)),
                initially_disabled: false,
                persistent: true,
                lock: None,
                cell: None,
                grid_cell: None,
            },
        );
        s.ref_bases.insert(key(reference), key(base));
    }
    for &(base, sig) in &[
        (DOC, "NPC_"),
        (FARMER, "NPC_"),
        (NOMAD, "NPC_"),
        (MARKER, "STAT"),
        (SWITCH, "STAT"),
    ] {
        let editor_id = named
            .iter()
            .find(|(id, _, _)| *id == base)
            .map(|(_, _, n)| (*n).to_owned());
        s.bases.insert(
            key(base),
            SourceBase {
                sig: sig.to_owned(),
                editor_id,
                script: (base == DOC).then(|| key(DOC_SCRIPT)),
            },
        );
    }
    // The doctor's script names the quest, so the build takes it.
    s.base_scripts.insert(key(DOC), key(DOC_SCRIPT));
    s.scripts.insert(
        key(DOC_SCRIPT),
        SourceScript {
            editor_id: Some("PrDocScript".to_owned()),
            script_type: 0,
            body: body("scn PrDocScript\nbegin OnLoad\nif GetStage PrQuest >= 100\nendif\nend\n"),
        },
    );
    for (base, reference) in [(DOC, R_DOC), (FARMER, R_FARMER), (NOMAD, R_NOMAD)] {
        s.unique_refs.insert(key(base), key(reference));
    }
    let mut doc = actor("PrDoc", vec![key(P_LAB), key(P_BED)]);
    doc.script = Some(key(DOC_SCRIPT));
    s.actors.insert(key(DOC), doc);
    s.actors
        .insert(key(FARMER), actor("PrFarmer", vec![key(P_YARD)]));
    s.actors
        .insert(key(NOMAD), actor("PrNomad", vec![key(P_ROUNDS)]));
    s.packages
        .insert(key(P_LAB), travel("PrLabPackage", R_LAB, Some(8)));
    s.packages
        .insert(key(P_BED), travel("PrBedPackage", R_BED, None));
    s.packages
        .insert(key(P_YARD), travel("PrYardPackage", R_YARD, None));
    s.packages
        .insert(key(P_ROUNDS), travel("PrRoundsPackage", R_LAB, Some(8)));
    // A quest stage moves the doctor to a spot on B (a presence move).
    s.quests.insert(
        key(QUEST),
        SourceQuest {
            editor_id: Some("PrQuest".to_owned()),
            name: Some("Doors".to_owned()),
            script: None,
            flags: 1,
            priority: 50,
            delay: None,
            stages: vec![SourceStage {
                index: 10,
                entries: vec![SourceLogEntry {
                    flags: 0,
                    conditions: Vec::new(),
                    text: None,
                    script: Some(body("PrDocRef.MoveTo PrSpot")),
                    next_quest: None,
                }],
            }],
            objectives: Vec::new(),
            conditions: Vec::new(),
        },
    );
    let group = PlacedGroup {
        root: key(R_SWITCH),
        opposite: false,
        initially_enabled: true,
    };
    let mut doc = placed(MAP_A, R_DOC, DOC, DOC_HEX, Some(1));
    doc.group = Some(group.clone());
    let mut switch = placed(MAP_A, R_SWITCH, SWITCH, SWITCH_HEX, Some(3));
    switch.group = Some(group.clone());
    let mut objects = vec![
        doc,
        switch,
        placed(MAP_A, R_FARMER, FARMER, FARMER_HEX, Some(2)),
        placed(MAP_A, R_BED, MARKER, BED_HEX, None),
        placed(MAP_B, R_LAB, MARKER, LAB_HEX, None),
        placed(MAP_B, R_SPOT, MARKER, SPOT_HEX, None),
        placed(MAP_C, R_YARD, MARKER, YARD_HEX, None),
    ];
    if copies {
        let mut doc_copy = copy(MAP_B, R_DOC, DOC, DOC_COPY_HEX, 1);
        doc_copy.group = Some(group);
        objects.push(doc_copy);
        objects.push(copy(MAP_B, R_NOMAD, NOMAD, NOMAD_COPY_HEX, 2));
        objects.push(copy(MAP_C, R_FARMER, FARMER, FARMER_COPY_HEX, 1));
    }
    let mut placement = Placement::new(objects);
    placement.sort();
    let exits = [
        (MAP_A.to_owned(), vec![door(MAP_A, 1, DOOR_AB, MAP_B)]),
        (
            MAP_B.to_owned(),
            vec![
                door(MAP_B, 2, DOOR_BA, MAP_A),
                door(MAP_B, 3, DOOR_BC, MAP_C),
            ],
        ),
        (MAP_C.to_owned(), vec![door(MAP_C, 4, DOOR_CB, MAP_B)]),
    ]
    .into_iter()
    .collect();
    let slice = SimSlice {
        name: "doortown".to_owned(),
        placement,
        exits,
        ..SimSlice::default()
    };
    (s, slice)
}

struct Town {
    module: Module,
    facts: LowerFacts,
    out: LowerOutput,
}

fn build(copies: bool, exits: bool) -> Town {
    let (source, mut slice) = town_source(copies);
    if !exits {
        slice.exits.clear();
    }
    let module = transpile::build_module(&source, &slice, &SimConfig::default()).expect("builds");
    let facts = LowerFacts::of_slice(&slice);
    let out = transpile::lower_layer(
        &module,
        &facts,
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .expect("lowers");
    Town { module, facts, out }
}

fn town() -> &'static Town {
    static TOWN: OnceLock<Town> = OnceLock::new();
    TOWN.get_or_init(|| build(true, true))
}

/// The guard: one base with two placed references, each its own enable
/// parent's child (a gate on A, a gate on C), each with a presence copy
/// on B, and a third in no group with a copy on C; its one package is a force-greet (a dialogue package aimed at the
/// player).
const GUARD: u32 = 0x113;
const P_GREET: u32 = 0x124;
const R_GUARD_A: u32 = 0x208;
const R_GUARD_C: u32 = 0x209;
const R_GATE_A: u32 = 0x20a;
const R_GATE_C: u32 = 0x20b;
/// A third guard reference, in no group, on A, with a copy on C.
const R_GUARD_X: u32 = 0x20c;
/// The player's reference (`PlayerRef`, local id 0x14 of the first
/// plugin).
const PLAYER_REF: u32 = 0x14;
/// Where the player stands on B in the greeting tests.
const PLAYER_HEX: u32 = 12_400;

/// The guard's instances: (map, object id) of its original on A, its
/// copies on B (of the A and of the C reference), its original on C.
const GUARD_A: (&str, u32) = (MAP_A, 4);
const GUARD_COPY_A: (&str, u32) = (MAP_B, 4);
const GUARD_COPY_C: (&str, u32) = (MAP_B, 5);
const GUARD_C: (&str, u32) = (MAP_C, 3);
const GUARD_X: (&str, u32) = (MAP_A, 6);
const GUARD_COPY_X: (&str, u32) = (MAP_C, 4);

/// The doortown's critters and the guard's four instances.
const GREET_INSTANCES: &[(u32, &str, u32)] = &[
    (DOC, MAP_A, 1),
    (DOC, MAP_B, 1),
    (GUARD, GUARD_A.0, GUARD_A.1),
    (GUARD, GUARD_COPY_A.0, GUARD_COPY_A.1),
    (GUARD, GUARD_COPY_C.0, GUARD_COPY_C.1),
    (GUARD, GUARD_C.0, GUARD_C.1),
    (GUARD, GUARD_X.0, GUARD_X.1),
    (GUARD, GUARD_COPY_X.0, GUARD_COPY_X.1),
];

/// A dialogue package (type 15) aimed at the player.
fn greet_package(editor_id: &str) -> SourcePackage {
    let mut package = travel(editor_id, R_LAB, None);
    package.package_type = 15;
    package.location = None;
    package.target = Some(SourceTarget {
        target_type: 0,
        form: Some(key(PLAYER_REF)),
        value: 0,
        count: 0,
    });
    package
}

/// The doortown where the doctor's day package is a force-greet (a
/// dialogue package aimed at the player, with no location: she stays
/// home, on A), with the guard.
fn greet_town() -> &'static Town {
    static TOWN: OnceLock<Town> = OnceLock::new();
    TOWN.get_or_init(|| {
        let (mut s, mut slice) = town_source(true);
        s.packages.insert(key(P_LAB), greet_package("PrLabPackage"));
        for (id, sig, name) in [
            (GUARD, "NPC_", "PrGuard"),
            (P_GREET, "PACK", "PrGreetPackage"),
            (R_GUARD_A, "ACHR", "PrGuardRefA"),
            (R_GUARD_C, "ACHR", "PrGuardRefC"),
            (R_GUARD_X, "ACHR", "PrGuardRefX"),
            (R_GATE_A, "REFR", "PrGateA"),
            (R_GATE_C, "REFR", "PrGateC"),
        ] {
            s.names.push(SourceName {
                form: key(id),
                sig: sig.to_owned(),
                editor_id: name.to_owned(),
            });
        }
        s.names.sort();
        for (reference, sig, base, parent) in [
            (R_GUARD_A, "ACHR", GUARD, Some(R_GATE_A)),
            (R_GUARD_C, "ACHR", GUARD, Some(R_GATE_C)),
            (R_GUARD_X, "ACHR", GUARD, None),
            (R_GATE_A, "REFR", SWITCH, None),
            (R_GATE_C, "REFR", SWITCH, None),
        ] {
            s.refs.insert(
                key(reference),
                SourceRef {
                    sig: sig.to_owned(),
                    editor_id: None,
                    base: Some(key(base)),
                    linked_ref: None,
                    enable_parent: parent.map(|g| (key(g), false)),
                    initially_disabled: false,
                    persistent: true,
                    lock: None,
                    cell: None,
                    grid_cell: None,
                },
            );
            s.ref_bases.insert(key(reference), key(base));
        }
        s.bases.insert(
            key(GUARD),
            SourceBase {
                sig: "NPC_".to_owned(),
                editor_id: Some("PrGuard".to_owned()),
                script: None,
            },
        );
        s.actors
            .insert(key(GUARD), actor("PrGuard", vec![key(P_GREET)]));
        s.packages
            .insert(key(P_GREET), greet_package("PrGreetPackage"));
        let group = |root: u32| PlacedGroup {
            root: key(root),
            opposite: false,
            initially_enabled: true,
        };
        let mut objects = slice.placement.objects.clone();
        for (map, reference, hex, id, root, is_copy) in [
            (MAP_A, R_GUARD_A, 10_120, GUARD_A.1, R_GATE_A, false),
            (MAP_B, R_GUARD_A, 12_120, GUARD_COPY_A.1, R_GATE_A, true),
            (MAP_B, R_GUARD_C, 12_130, GUARD_COPY_C.1, R_GATE_C, true),
            (MAP_C, R_GUARD_C, 14_120, GUARD_C.1, R_GATE_C, false),
        ] {
            let mut o = if is_copy {
                copy(map, reference, GUARD, hex, id)
            } else {
                placed(map, reference, GUARD, hex, Some(id))
            };
            o.group = Some(group(root));
            objects.push(o);
        }
        objects.push(placed(MAP_A, R_GUARD_X, GUARD, 10_130, Some(GUARD_X.1)));
        objects.push(copy(MAP_C, R_GUARD_X, GUARD, 14_130, GUARD_COPY_X.1));
        for (map, reference, hex, id) in
            [(MAP_A, R_GATE_A, 10_310, 5), (MAP_C, R_GATE_C, 14_310, 2)]
        {
            let mut o = placed(map, reference, SWITCH, hex, Some(id));
            o.group = Some(group(reference));
            objects.push(o);
        }
        let mut placement = Placement::new(objects);
        placement.sort();
        slice.placement = placement;
        let module = transpile::build_module(&s, &slice, &SimConfig::default()).expect("builds");
        let facts = LowerFacts::of_slice(&slice);
        let out = transpile::lower_layer(
            &module,
            &facts,
            &BaseFiles::default(),
            &SimConfig::default(),
        )
        .expect("lowers");
        Town { module, facts, out }
    })
}

/// The doortown where, off duty, the doctor has no bed to go to: her other
/// package is a wander near her current location.
fn stay_town() -> &'static Town {
    static TOWN: OnceLock<Town> = OnceLock::new();
    TOWN.get_or_init(|| {
        let (mut s, slice) = town_source(true);
        let mut wander = travel("PrBedPackage", R_BED, None);
        wander.package_type = 5;
        wander.location = Some(SourceLocation {
            location_type: 2,
            form: None,
            value: 0,
            radius: 128,
        });
        s.packages.insert(key(P_BED), wander);
        let module = transpile::build_module(&s, &slice, &SimConfig::default()).expect("builds");
        let facts = LowerFacts::of_slice(&slice);
        let out = transpile::lower_layer(
            &module,
            &facts,
            &BaseFiles::default(),
            &SimConfig::default(),
        )
        .expect("lowers");
        Town { module, facts, out }
    })
}

fn gate_global(gate: u32) -> SimId {
    SimId::of(SimKind::Group, &key(gate))
}

fn global_index_in(town: &Town, id: &SimId) -> usize {
    town.module
        .globals_in_allocation_order()
        .iter()
        .position(|g| g.id == *id)
        .unwrap_or_else(|| panic!("no global {id}"))
}

fn program(town: &'static Town, kind: &str, owner: Option<String>) -> Option<&'static ProgramPlan> {
    town.out
        .plan
        .programs
        .iter()
        .find(|p| p.kind == kind && owner.as_ref().is_none_or(|o| p.owner == *o))
}

fn bytes(town: &'static Town, plan: &ProgramPlan) -> &'static [u8] {
    &town.out.lowered.files[&format!("scripts/{}.int", plan.stem)]
}

/// The critter instances: (base, map, object id on that map).
const INSTANCES: &[(u32, &str, u32)] = &[
    (DOC, MAP_A, 1),
    (DOC, MAP_B, 1),
    (FARMER, MAP_A, 2),
    (FARMER, MAP_C, 1),
    (NOMAD, MAP_B, 2),
];

/// A critter instance: its program, its locals and its object.
type Critter = (Instance, Vec<i32>, u32);

/// The town running at a time of day: the world, the quest, the map
/// scripts, and each critter instance with its own locals.
struct Run {
    town: &'static Town,
    world: World,
    quest: Instance,
    maps: BTreeMap<&'static str, Instance>,
    /// By (base, map, object id on that map).
    critters: BTreeMap<(u32, &'static str, u32), Critter>,
}

impl Run {
    fn at(hour: i32) -> Self {
        Self::in_town(town(), INSTANCES, hour)
    }

    /// The town `town` at `hour`, with its critter instances `instances`.
    fn in_town(town: &'static Town, instances: &[(u32, &'static str, u32)], hour: i32) -> Self {
        let mut world = World::new(town.module.globals.len(), 32);
        for (i, g) in town.module.globals_in_allocation_order().iter().enumerate() {
            world.globals[i] = g.initial;
        }
        world.game_time = hour * HOUR;
        for o in &town.facts.placement.objects {
            let Some(id) = o.object_id else {
                continue;
            };
            world.objects.insert(
                object(&o.map, id),
                Obj {
                    pid: o.pid.unwrap_or(0) as i32,
                    hex: o.hex as i32,
                    hidden: o.hidden,
                    ..Obj::default()
                },
            );
        }
        let quest_plan = program(town, "dispatcher", None).expect("a dispatcher");
        world.self_obj = 0;
        let quest = Instance::load(&quest_plan.stem, bytes(town, quest_plan), &mut world);
        let mut maps = BTreeMap::new();
        for map in MAPS {
            if let Some(plan) = program(town, "map", Some(map.to_owned())) {
                world.map_index = number(map) as i32;
                maps.insert(
                    map,
                    Instance::load(&plan.stem, bytes(town, plan), &mut world),
                );
            }
        }
        let mut critters = BTreeMap::new();
        for &(base, map, id) in instances {
            let plan = program(town, "critter", Some(key(base).to_string())).expect("a program");
            world.map_index = number(map) as i32;
            world.locals = vec![0; plan.local_vars as usize];
            world.self_obj = object(map, id);
            let mut instance = Instance::load(&plan.stem, bytes(town, plan), &mut world);
            instance.call(&mut world, "start");
            let locals = std::mem::take(&mut world.locals);
            critters.insert((base, map, id), (instance, locals, object(map, id)));
        }
        Self {
            town,
            world,
            quest,
            maps,
            critters,
        }
    }

    fn global(&self, id: &SimId) -> i32 {
        self.world.globals[global_index_in(self.town, id)]
    }

    fn set_global(&mut self, id: &SimId, value: i32) {
        self.world.globals[global_index_in(self.town, id)] = value;
    }

    /// Runs a procedure of the base's (first) instance on `map`.
    fn critter(&mut self, base: u32, map: &'static str, procedure: &str) {
        let id = self
            .critters
            .keys()
            .find(|(b, m, _)| *b == base && *m == map)
            .map(|k| k.2)
            .expect("an instance");
        self.critter_id(base, map, id, procedure);
    }

    /// Runs a procedure of a critter instance with its own locals.
    fn critter_id(&mut self, base: u32, map: &'static str, id: u32, procedure: &str) {
        let (instance, locals, me) = self
            .critters
            .get_mut(&(base, map, id))
            .expect("an instance");
        std::mem::swap(&mut self.world.locals, locals);
        self.world.self_obj = *me;
        if instance.has(procedure) {
            instance.call(&mut self.world, procedure);
        }
        std::mem::swap(&mut self.world.locals, locals);
    }

    /// The player enters a map: its map script, then its critters' map
    /// entries (E4).
    fn enter(&mut self, map: &'static str) {
        self.world.map_index = number(map) as i32;
        self.world.self_obj = 0;
        // 1 on a fresh map, 0 on one restored from its saved state.
        self.world.fixed = i32::from(!self.world.restoring);
        // The map script's entry is its first request: the engine runs its
        // `start` alone, with the entry's event number, then the startup
        // request of every script (SPEC-006 section 3.5).
        if let Some(instance) = self.maps.get_mut(map) {
            for event in [15, 1] {
                self.world.event = event;
                instance.call(&mut self.world, "start");
            }
        }
        let here: Vec<(u32, u32)> = self
            .critters
            .keys()
            .filter(|(_, m, _)| *m == map)
            .map(|(base, _, id)| (*base, *id))
            .collect();
        for (base, id) in here {
            self.critter_id(base, map, id, "map_enter_p_proc");
        }
    }

    /// The map-update broadcast on the current map: its map script, then
    /// its critters (SPEC-006 step 9).
    fn update(&mut self, map: &'static str) {
        self.world.map_index = number(map) as i32;
        self.world.self_obj = 0;
        if let Some(instance) = self.maps.get_mut(map) {
            instance.call(&mut self.world, "map_update_p_proc");
        }
        let here: Vec<(u32, u32)> = self
            .critters
            .keys()
            .filter(|(_, m, _)| *m == map)
            .map(|(base, _, id)| (*base, *id))
            .collect();
        for (base, id) in here {
            self.critter_id(base, map, id, "map_update_p_proc");
        }
    }

    /// One tick of an instance on the current map.
    fn tick(&mut self, base: u32, map: &'static str) {
        self.world.map_index = number(map) as i32;
        self.critter(base, map, "critter_p_proc");
    }

    /// `n` ticks of the instance `id` of `base` on `map`.
    fn ticks_of(&mut self, base: u32, map: &'static str, id: u32, n: usize) {
        self.world.map_index = number(map) as i32;
        for _ in 0..n {
            self.critter_id(base, map, id, "critter_p_proc");
        }
    }

    /// The objects that asked the engine to open their dialogue.
    fn dialogue_requests(&self) -> Vec<u32> {
        self.world
            .transcript
            .iter()
            .filter_map(|e| match e {
                support::Event::DialogueRequest(o) => Some(*o),
                _ => None,
            })
            .collect()
    }

    fn stage(&mut self, index: i16) {
        let town = self.town;
        let quest = &town.module.quests[&SimId::of(SimKind::Quest, &key(QUEST))];
        let (word, bit) = transpile::quest::stage_bit(quest, index).expect("a stage");
        let pend = global_index_in(
            town,
            &SimId::quest_state(&key(QUEST), quest_sub::PEND + word),
        );
        self.world.globals[pend] |= 1 << bit;
        self.world.self_obj = 0;
        self.quest.call(&mut self.world, "pend");
    }

    fn obj(&self, map: &str, id: u32) -> &Obj {
        &self.world.objects[&object(map, id)]
    }

    fn obj_mut(&mut self, map: &str, id: u32) -> &mut Obj {
        self.world.objects.get_mut(&object(map, id)).unwrap()
    }

    fn hidden(&self, map: &str, id: u32) -> bool {
        self.obj(map, id).hidden
    }

    fn moves(&self) -> Vec<i32> {
        self.world
            .transcript
            .iter()
            .filter_map(|e| match e {
                support::Event::Move(h) => Some(*h),
                _ => None,
            })
            .collect()
    }
}

fn dead_global() -> SimId {
    SimId::new(SimKind::Ref, key(R_DOC), actor_sub::DEAD)
}

fn group_global() -> SimId {
    SimId::of(SimKind::Group, &key(R_SWITCH))
}

#[test]
fn every_program_passes_the_engines_loader_and_stack_model() {
    let files = &town().out.lowered.files;
    let mut count = 0;
    for (path, bytes) in files.iter().filter(|(p, _)| p.ends_with(".int")) {
        assert_program_ok(path, bytes);
        count += 1;
    }
    assert!(count >= 4, "{count} programs");
    // Deterministic.
    assert_eq!(build(true, true).out.lowered.files, *files);
}

#[test]
fn a_dialogue_package_puts_the_actor_at_its_location_or_its_target() {
    // The doctor's day package becomes a dialogue package aimed at the
    // farmer. With its location (the lab, on B) she is on B while it runs,
    // as for a travel; without one she is where the farmer stands (A, his
    // home, and C, his copy), not at her own home only.
    let build_with = |with_location: bool| {
        let (mut source, slice) = town_source(true);
        let lab = source
            .packages
            .get_mut(&key(P_LAB))
            .expect("the lab package");
        lab.package_type = 15;
        lab.target = Some(transpile::source::SourceTarget {
            target_type: 0,
            form: Some(key(R_FARMER)),
            value: 0,
            count: 0,
        });
        if !with_location {
            lab.location = None;
        }
        transpile::build_module(&source, &slice, &SimConfig::default()).expect("builds")
    };
    let m = build_with(true);
    let doc = &m.runs[&key(DOC)];
    let [a, b] = doc.slots[0].presence.as_slice() else {
        panic!("{:?}", doc.slots[0].presence)
    };
    assert!(
        !a.here,
        "not at home while the conversation's place is on B"
    );
    assert!(b.here, "on B, the dialogue package's location");
    let m = build_with(false);
    let doc = &m.runs[&key(DOC)];
    let here: Vec<&str> = doc.slots[0]
        .presence
        .iter()
        .filter(|r| r.here)
        .map(|r| r.map.as_str())
        .collect();
    assert_eq!(here, vec![MAP_A], "where the farmer stands among her maps");
}

#[test]
fn the_rows_follow_the_door_paths() {
    let m = &town().module;
    let hex = |h: u32| {
        Some(HexAt {
            elevation: 0,
            hex: h,
        })
    };
    // The doctor: by day in the lab (B), else in bed (A).
    let doc = &m.runs[&key(DOC)];
    assert_eq!(doc.presence, vec![MAP_A.to_owned(), MAP_B.to_owned()]);
    let [a, b] = doc.slots[0].presence.as_slice() else {
        panic!("{:?}", doc.slots[0].presence)
    };
    assert!(!a.here && a.door == hex(DOOR_AB));
    assert!(b.here && b.enter == hex(LAB_HEX) && b.arrive == hex(DOOR_BA));
    let [a, b] = doc.slots[1].presence.as_slice() else {
        panic!()
    };
    assert!(a.here && a.enter == hex(BED_HEX) && a.arrive.is_none());
    assert!(!b.here && b.door == hex(DOOR_BA));
    // No package: home, where she was placed.
    assert!(doc.idle[0].here && doc.idle[0].enter == hex(DOC_HEX));
    assert!(!doc.idle[1].here);
    // The farmer: two doors away; he leaves A by the door to B, and his
    // copy on C arrives by the door from B.
    let farmer = &m.runs[&key(FARMER)];
    assert_eq!(farmer.presence, vec![MAP_A.to_owned(), MAP_C.to_owned()]);
    let [a, c] = farmer.slots[0].presence.as_slice() else {
        panic!()
    };
    assert!(!a.here && a.door == hex(DOOR_AB));
    assert!(c.here && c.enter == hex(YARD_HEX) && c.arrive == hex(DOOR_CB));
    // The nomad: no home on the layer; by day on B, else nowhere.
    let nomad = &m.runs[&key(NOMAD)];
    assert_eq!(nomad.presence, vec![MAP_B.to_owned()]);
    assert!(nomad.slots[0].presence[0].here);
    assert!(nomad.slots[0].presence[0].arrive.is_none());
    assert!(!nomad.idle[0].here && nomad.idle[0].door.is_none());
    // The shared dead globals.
    for r in [R_DOC, R_FARMER, R_NOMAD] {
        let id = SimId::new(SimKind::Ref, key(r), actor_sub::DEAD);
        assert!(m.globals.contains_key(&id), "{r:x}");
    }
}

#[test]
fn by_day_the_copy_shows_at_map_entry_and_the_original_hides() {
    let mut run = Run::at(10);
    // The player enters the lab's map: the copy shows itself at once, on
    // its place, before any tick.
    assert!(run.hidden(MAP_B, 1));
    run.enter(MAP_B);
    assert!(!run.hidden(MAP_B, 1), "the copy shows at map entry");
    assert_eq!(run.obj(MAP_B, 1).hex, LAB_HEX as i32, "on its place");
    // The copy stores its object in the actor's slot, so that other
    // programs on this map reach the actor (its reference) there.
    let copy = object(MAP_B, 1) as i32;
    assert!(
        run.world.exports.values().any(|v| *v == copy),
        "{:?}",
        run.world.exports
    );
    // Its ticks keep it there.
    run.tick(DOC, MAP_B);
    run.tick(DOC, MAP_B);
    assert!(!run.hidden(MAP_B, 1));
    // Her own map: the original hides at once, put on the door she left
    // by.
    run.enter(MAP_A);
    assert!(run.hidden(MAP_A, 1), "the original hides at map entry");
    assert_eq!(run.obj(MAP_A, 1).hex, DOOR_AB as i32);
    run.tick(DOC, MAP_A);
    assert!(run.hidden(MAP_A, 1));
}

#[test]
fn by_night_the_copy_stays_hidden_and_the_original_is_home() {
    let mut run = Run::at(20);
    run.enter(MAP_B);
    assert!(run.hidden(MAP_B, 1), "she belongs on another map");
    run.tick(DOC, MAP_B);
    assert!(run.hidden(MAP_B, 1));
    run.enter(MAP_A);
    assert!(!run.hidden(MAP_A, 1));
    assert_eq!(run.obj(MAP_A, 1).hex, BED_HEX as i32, "at her bed");
}

#[test]
fn watched_she_walks_to_the_door_then_hides_and_appears_by_the_other() {
    // The evening on A: home and shown.
    let mut run = Run::at(20);
    run.enter(MAP_A);
    run.tick(DOC, MAP_A);
    assert!(!run.hidden(MAP_A, 1));
    // The next morning, at her next evaluation: she walks to the door,
    // still shown.
    run.world.game_time = (24 + 9) * HOUR;
    run.world.transcript.clear();
    run.tick(DOC, MAP_A);
    assert!(!run.hidden(MAP_A, 1));
    assert_eq!(run.moves(), vec![DOOR_AB as i32]);
    // At the door: hidden.
    run.obj_mut(MAP_A, 1).hex = DOOR_AB as i32;
    run.tick(DOC, MAP_A);
    assert!(run.hidden(MAP_A, 1), "hides at the door");

    // The same morning watched on B: the copy appears at the door from A
    // and walks to the lab.
    let mut run = Run::at(20);
    run.enter(MAP_B);
    run.tick(DOC, MAP_B);
    assert!(run.hidden(MAP_B, 1));
    run.world.game_time = (24 + 9) * HOUR;
    run.world.transcript.clear();
    run.tick(DOC, MAP_B);
    assert!(!run.hidden(MAP_B, 1));
    assert_eq!(run.obj(MAP_B, 1).hex, DOOR_BA as i32, "at the door from A");
    assert_eq!(run.moves(), vec![LAB_HEX as i32]);
}

#[test]
fn left_while_she_was_leaving_she_returns_to_her_place_on_entry() {
    // The morning on A: she starts her walk to the door, still shown.
    let mut run = Run::at(20);
    run.enter(MAP_A);
    run.tick(DOC, MAP_A);
    run.world.game_time = (24 + 9) * HOUR;
    run.tick(DOC, MAP_A);
    assert_eq!(run.moves(), vec![DOOR_AB as i32]);
    // The player leaves before she reaches the door: her walk stops
    // half-way. That evening the player is back on A, where she belongs:
    // she is at her bed, not where her walk out stopped.
    run.obj_mut(MAP_A, 1).hex = (BED_HEX + 2) as i32;
    run.world.game_time = (24 + 20) * HOUR;
    run.enter(MAP_A);
    assert!(!run.hidden(MAP_A, 1));
    assert_eq!(run.obj(MAP_A, 1).hex, BED_HEX as i32, "at her bed");
}

#[test]
fn two_doors_away_the_farmer_leaves_by_the_first_door() {
    let mut run = Run::at(12);
    run.enter(MAP_A);
    assert!(run.hidden(MAP_A, 2));
    assert_eq!(run.obj(MAP_A, 2).hex, DOOR_AB as i32);
    run.enter(MAP_C);
    assert!(!run.hidden(MAP_C, 1));
    assert_eq!(run.obj(MAP_C, 1).hex, YARD_HEX as i32);
}

#[test]
fn dead_she_stays_hidden_and_her_body_stays_where_it_lies() {
    let mut run = Run::at(10);
    run.set_global(&dead_global(), 1);
    run.enter(MAP_B);
    assert!(
        run.hidden(MAP_B, 1),
        "a dead actor's other copies stay hidden"
    );
    run.tick(DOC, MAP_B);
    assert!(run.hidden(MAP_B, 1));
    // The body on A (she died there): left as it lies, though by day she
    // would be away.
    let mut run = Run::at(10);
    run.set_global(&dead_global(), 1);
    run.obj_mut(MAP_A, 1).dead = true;
    run.enter(MAP_A);
    assert!(!run.hidden(MAP_A, 1));
    assert_eq!(run.obj(MAP_A, 1).hex, DOC_HEX as i32);
    // Whichever instance dies sets the shared global.
    let mut run = Run::at(10);
    run.enter(MAP_B);
    assert_eq!(run.global(&dead_global()), 0);
    run.critter(DOC, MAP_B, "destroy_p_proc");
    assert_eq!(run.global(&dead_global()), 1);
}

#[test]
fn a_disabled_group_keeps_every_instance_hidden() {
    let mut run = Run::at(10);
    run.set_global(&group_global(), 0);
    run.enter(MAP_B);
    assert!(run.hidden(MAP_B, 1));
    run.tick(DOC, MAP_B);
    assert!(run.hidden(MAP_B, 1));
    let mut run = Run::at(20);
    run.set_global(&group_global(), 0);
    run.enter(MAP_A);
    assert!(run.hidden(MAP_A, 1));
}

#[test]
fn a_presence_move_wins_over_her_packages() {
    // By night she belongs home; the quest moves her to the spot on B.
    let mut run = Run::at(20);
    run.enter(MAP_A);
    assert!(!run.hidden(MAP_A, 1));
    run.stage(10);
    let presence = presence_global(&key(R_DOC));
    assert_eq!(run.global(&presence), at::pack(2, SPOT_HEX, 0));
    assert!(run.hidden(MAP_A, 1));
    run.tick(DOC, MAP_A);
    assert!(run.hidden(MAP_A, 1));
    run.enter(MAP_B);
    assert!(!run.hidden(MAP_B, 1));
    assert_eq!(run.obj(MAP_B, 1).hex, SPOT_HEX as i32);
    run.world.game_time += 400;
    run.tick(DOC, MAP_B);
    assert!(!run.hidden(MAP_B, 1));
    run.enter(MAP_A);
    assert!(run.hidden(MAP_A, 1));
}

#[test]
fn with_no_home_on_the_layer_the_copy_shows_only_while_its_package_is_here() {
    let mut run = Run::at(10);
    run.enter(MAP_B);
    assert!(!run.hidden(MAP_B, 2));
    assert_eq!(run.obj(MAP_B, 2).hex, LAB_HEX as i32);
    let mut run = Run::at(20);
    run.enter(MAP_B);
    assert!(run.hidden(MAP_B, 2));
    run.tick(NOMAD, MAP_B);
    assert!(run.hidden(MAP_B, 2));
    // Morning comes while watched: shown where it stands (no door leads
    // from a home it does not have).
    run.world.game_time = (24 + 9) * HOUR;
    run.tick(NOMAD, MAP_B);
    assert!(!run.hidden(MAP_B, 2));
}

#[test]
fn without_copies_nothing_is_added_and_the_doors_change_nothing() {
    let plain = build(false, true);
    for run in plain.module.runs.values() {
        assert!(run.presence.is_empty() && run.idle.is_empty());
        assert!(run.slots.iter().all(|s| s.presence.is_empty()));
    }
    for plan in plain
        .out
        .plan
        .programs
        .iter()
        .filter(|p| p.kind == "critter")
    {
        assert!(
            !plan.procedures.iter().any(|p| p == "pk_pick"),
            "{}",
            plan.owner
        );
    }
    let dead = |m: &Module| {
        m.globals
            .keys()
            .filter(|g| g.kind == SimKind::Ref && g.sub == actor_sub::DEAD)
            .count()
    };
    assert_eq!(dead(&plain.module), 0);
    let doorless = build(false, false);
    assert_eq!(doorless.module.globals, plain.module.globals);
    assert_eq!(doorless.out.lowered.files, plain.out.lowered.files);
}

#[test]
fn a_hidden_copy_whose_dialogue_package_targets_the_player_opens_no_talk() {
    let town = greet_town();
    for (path, bytes) in town
        .out
        .lowered
        .files
        .iter()
        .filter(|(p, _)| p.ends_with(".int"))
    {
        assert_program_ok(path, bytes);
    }
    let start = |group: i32| {
        let mut run = Run::in_town(town, GREET_INSTANCES, 10);
        run.set_global(&group_global(), group);
        run.world.objects.get_mut(&DUDE).unwrap().hex = PLAYER_HEX as i32;
        run
    };
    // Her force-greet (no location) keeps her home, on A: shown
    // there, she walks up to the player and asks for her dialogue.
    let mut run = start(1);
    run.enter(MAP_A);
    assert!(!run.hidden(MAP_A, 1));
    run.ticks_of(DOC, MAP_A, 1, 3);
    assert!(
        run.moves().contains(&(PLAYER_HEX as i32)),
        "{:?}",
        run.moves()
    );
    run.world.objs_distance = Some(1);
    run.ticks_of(DOC, MAP_A, 1, 3);
    assert_eq!(run.dialogue_requests(), vec![object(MAP_A, 1)]);
    // Her group disabled while she walks up: hidden, she neither opens
    // the talk nor walks on.
    let mut run = start(1);
    run.enter(MAP_A);
    run.ticks_of(DOC, MAP_A, 1, 3);
    assert!(run.moves().contains(&(PLAYER_HEX as i32)));
    run.set_global(&group_global(), 0);
    run.world.transcript.clear();
    run.ticks_of(DOC, MAP_A, 1, 3);
    run.world.objs_distance = Some(1);
    run.ticks_of(DOC, MAP_A, 1, 3);
    assert!(run.dialogue_requests().is_empty());
    assert!(!run.moves().contains(&(PLAYER_HEX as i32)));
    // Disabled from the start: hidden at entry, nothing.
    let mut run = start(0);
    run.enter(MAP_A);
    assert!(run.hidden(MAP_A, 1));
    run.ticks_of(DOC, MAP_A, 1, 3);
    run.world.objs_distance = Some(1);
    run.ticks_of(DOC, MAP_A, 1, 3);
    assert!(run.dialogue_requests().is_empty());
    assert!(!run.moves().contains(&(PLAYER_HEX as i32)));
    // Her copy on B, which the presence rule keeps hidden (she is home):
    // the same force-greet is selected there, and it opens no talk.
    let mut run = start(1);
    run.enter(MAP_B);
    assert!(run.hidden(MAP_B, 1));
    run.ticks_of(DOC, MAP_B, 1, 3);
    run.world.objs_distance = Some(1);
    run.ticks_of(DOC, MAP_B, 1, 3);
    assert!(run.dialogue_requests().is_empty());
    assert!(!run.moves().contains(&(PLAYER_HEX as i32)));
    // The guard's copy on C of a reference in no group: written hidden,
    // nothing shows it (an actor with several placements has no presence
    // rule), so its force-greet opens no talk; the reference's own
    // instance on A greets.
    let greets = |(map, id): (&'static str, u32)| {
        let mut run = start(1);
        run.enter(map);
        let hidden = run.hidden(map, id);
        run.world.objs_distance = Some(1);
        run.ticks_of(GUARD, map, id, 6);
        (hidden, !run.dialogue_requests().is_empty())
    };
    assert_eq!(greets(GUARD_COPY_X), (true, false), "the hidden copy");
    assert_eq!(greets(GUARD_X), (false, true), "the shown original");
}

#[test]
fn with_two_placements_each_instance_and_copy_follows_its_own_group() {
    let town = greet_town();
    assert_eq!(
        town.module.actors[&key(GUARD)].placements.len(),
        3,
        "the guard has several placed references"
    );
    // Gate A closed, gate C open: the A reference and its copy on B stay
    // out of the way; the C reference greets on C, and its copy on B
    // follows the C gate, not the A one.
    let greets = |gate_a: i32, gate_c: i32, (map, id): (&'static str, u32)| {
        let mut run = Run::in_town(town, GREET_INSTANCES, 10);
        run.set_global(&gate_global(R_GATE_A), gate_a);
        run.set_global(&gate_global(R_GATE_C), gate_c);
        run.enter(map);
        run.world.objs_distance = Some(1);
        run.ticks_of(GUARD, map, id, 6);
        !run.dialogue_requests().is_empty()
    };
    assert!(!greets(0, 1, GUARD_A), "the A original: its gate is closed");
    assert!(
        !greets(0, 1, GUARD_COPY_A),
        "the A copy: its gate is closed"
    );
    assert!(greets(0, 1, GUARD_COPY_C), "the C copy: its gate is open");
    assert!(greets(0, 1, GUARD_C), "the C original: its gate is open");
    // The other way round.
    assert!(greets(1, 0, GUARD_A));
    assert!(greets(1, 0, GUARD_COPY_A));
    assert!(!greets(1, 0, GUARD_COPY_C));
    assert!(!greets(1, 0, GUARD_C));
}

/// The town with the doctor's own reference initially disabled (no enable
/// parent; written hidden, her copy on B too) and a quest stage that
/// enables her: her own state is a group of one, which a script switches.
fn enabled_town() -> &'static Town {
    static TOWN: OnceLock<Town> = OnceLock::new();
    TOWN.get_or_init(|| {
        let (mut s, mut slice) = town_source(true);
        let doc = s.refs.get_mut(&key(R_DOC)).expect("the doctor");
        doc.enable_parent = None;
        doc.initially_disabled = true;
        let quest = s.quests.get_mut(&key(QUEST)).expect("the quest");
        quest.stages.push(SourceStage {
            index: 20,
            entries: vec![SourceLogEntry {
                flags: 0,
                conditions: Vec::new(),
                text: None,
                script: Some(body("PrDocRef.Enable")),
                next_quest: None,
            }],
        });
        let mut objects = slice.placement.objects.clone();
        for o in objects
            .iter_mut()
            .filter(|o| o.reference == Some(key(R_DOC)))
        {
            o.group = None;
            o.hidden = true;
        }
        let mut placement = Placement::new(objects);
        placement.sort();
        slice.placement = placement;
        let module = transpile::build_module(&s, &slice, &SimConfig::default()).expect("builds");
        let facts = LowerFacts::of_slice(&slice);
        let out = transpile::lower_layer(
            &module,
            &facts,
            &BaseFiles::default(),
            &SimConfig::default(),
        )
        .expect("lowers");
        Town { module, facts, out }
    })
}

#[test]
fn an_initially_disabled_original_and_its_copy_show_once_a_script_enables_it() {
    let town = enabled_town();
    let own = SimId::of(SimKind::Group, &key(R_DOC));
    // By night she belongs at home on A: hidden until the stage enables
    // her, then shown there; her copy on B stays hidden.
    let mut run = Run::in_town(town, INSTANCES, 20);
    assert_eq!(run.global(&own), 0, "initially disabled");
    run.enter(MAP_A);
    run.tick(DOC, MAP_A);
    assert!(run.hidden(MAP_A, 1), "disabled: hidden at home");
    run.stage(20);
    assert_eq!(run.global(&own), 1, "the stage enables her");
    run.tick(DOC, MAP_A);
    assert!(!run.hidden(MAP_A, 1), "enabled: shown at home");
    run.enter(MAP_B);
    run.tick(DOC, MAP_B);
    assert!(run.hidden(MAP_B, 1), "the copy: she is not on B by night");
    // By day her package is on B: enabled while the player is away, the
    // copy shows on B when he arrives, and the original hides on A.
    let mut run = Run::in_town(town, INSTANCES, 10);
    run.enter(MAP_B);
    assert!(run.hidden(MAP_B, 1), "disabled: the copy stays hidden");
    run.stage(20);
    run.enter(MAP_B);
    run.tick(DOC, MAP_B);
    assert!(!run.hidden(MAP_B, 1), "enabled: the copy shows on B");
    run.enter(MAP_A);
    run.tick(DOC, MAP_A);
    assert!(run.hidden(MAP_A, 1), "the original: she is on B by day");
}

/// The town with the doctor's enable parent (the switch on A) initially
/// disabled, written hidden with her, and quest stages that enable (20)
/// and disable (30) the switch.
fn switched_town() -> &'static Town {
    static TOWN: OnceLock<Town> = OnceLock::new();
    TOWN.get_or_init(|| {
        let (mut s, mut slice) = town_source(true);
        s.refs
            .get_mut(&key(R_SWITCH))
            .expect("the switch")
            .initially_disabled = true;
        let quest = s.quests.get_mut(&key(QUEST)).expect("the quest");
        for (index, line) in [(20, "PrSwitchRef.Enable"), (30, "PrSwitchRef.Disable")] {
            quest.stages.push(SourceStage {
                index,
                entries: vec![SourceLogEntry {
                    flags: 0,
                    conditions: Vec::new(),
                    text: None,
                    script: Some(body(line)),
                    next_quest: None,
                }],
            });
        }
        let mut objects = slice.placement.objects.clone();
        for o in objects
            .iter_mut()
            .filter(|o| o.reference == Some(key(R_DOC)) || o.reference == Some(key(R_SWITCH)))
        {
            if let Some(group) = o.group.as_mut() {
                group.initially_enabled = false;
            }
            o.hidden = true;
        }
        let mut placement = Placement::new(objects);
        placement.sort();
        slice.placement = placement;
        let module = transpile::build_module(&s, &slice, &SimConfig::default()).expect("builds");
        let facts = LowerFacts::of_slice(&slice);
        let out = transpile::lower_layer(
            &module,
            &facts,
            &BaseFiles::default(),
            &SimConfig::default(),
        )
        .expect("lowers");
        Town { module, facts, out }
    })
}

#[test]
fn a_critter_child_shows_and_hides_mid_map_when_its_enable_parent_switches() {
    let town = switched_town();
    // By night the doctor is at home on A, where the player stands.
    let mut run = Run::in_town(town, INSTANCES, 20);
    assert_eq!(run.global(&group_global()), 0, "the switch starts disabled");
    run.enter(MAP_A);
    run.tick(DOC, MAP_A);
    assert!(run.hidden(MAP_A, 1), "her parent is off: hidden");

    // The stage switches her parent on while the player stays on A: the
    // code asks for one map update, which shows her without a new entry.
    run.stage(20);
    assert_eq!(run.global(&group_global()), 1);
    assert_eq!(run.world.map_update_requests, 1, "one map update asked for");
    run.update(MAP_A);
    assert!(!run.hidden(MAP_A, 1), "the map update shows her");

    // And off again.
    run.stage(30);
    assert_eq!(run.world.map_update_requests, 2);
    run.update(MAP_A);
    assert!(run.hidden(MAP_A, 1), "the map update hides her");
}

#[test]
fn a_group_switch_with_no_other_critter_child_asks_for_no_map_update() {
    // The doctor's own reference is her group (no enable parent): the
    // `Enable` shows her at once, so no map update is asked for.
    let town = enabled_town();
    let mut run = Run::in_town(town, INSTANCES, 20);
    run.enter(MAP_A);
    run.stage(20);
    assert_eq!(run.world.map_update_requests, 0);
}

#[test]
fn a_critter_enable_parent_switched_from_another_map_shows_on_entry() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| {
        let (mut s, mut slice) = town_source(true);
        let doc = s.refs.get_mut(&key(R_DOC)).expect("the doctor");
        doc.enable_parent = None;
        doc.initially_disabled = true;
        let farmer = s.refs.get_mut(&key(R_FARMER)).expect("the farmer");
        farmer.enable_parent = Some((key(R_DOC), false));
        let quest = s.quests.get_mut(&key(QUEST)).expect("the quest");
        quest.stages.push(SourceStage {
            index: 20,
            entries: vec![SourceLogEntry {
                flags: 0,
                conditions: Vec::new(),
                text: None,
                script: Some(body("PrDocRef.Enable")),
                next_quest: None,
            }],
        });
        let mut objects = slice.placement.objects.clone();
        for o in objects
            .iter_mut()
            .filter(|o| o.reference == Some(key(R_DOC)) || o.reference == Some(key(R_FARMER)))
        {
            o.group = Some(PlacedGroup {
                root: key(R_DOC),
                opposite: false,
                initially_enabled: false,
            });
            o.hidden = true;
        }
        let mut placement = Placement::new(objects);
        placement.sort();
        slice.placement = placement;
        let module = transpile::build_module(&s, &slice, &SimConfig::default()).expect("builds");
        let facts = LowerFacts::of_slice(&slice);
        let out = transpile::lower_layer(
            &module,
            &facts,
            &BaseFiles::default(),
            &SimConfig::default(),
        )
        .expect("lowers");
        Town { module, facts, out }
    });

    // Night (20:00): both belong on A. Switch the critter enable-parent on
    // while the player is on B, then enter A: the parent critter itself
    // must show on entry, not only its child.
    let own = SimId::of(SimKind::Group, &key(R_DOC));
    let mut run = Run::in_town(town, INSTANCES, 20);
    assert_eq!(run.global(&own), 0, "initially disabled");
    run.enter(MAP_B);
    run.stage(20);
    assert_eq!(run.global(&own), 1, "stage enabled the parent group");
    run.enter(MAP_A);
    assert!(
        !run.hidden(MAP_A, 1),
        "critter enable-parent must show on map entry"
    );
    run.enter(MAP_C);
    assert!(
        !run.hidden(MAP_C, 1),
        "critter child must also show on its map entry"
    );
}

#[test]
fn a_package_with_no_place_of_its_own_leaves_her_where_she_was_last_seen() {
    // Never seen: her package names no place, so she is at home.
    let mut run = Run::in_town(stay_town(), INSTANCES, 20);
    run.enter(MAP_B);
    assert!(run.hidden(MAP_B, 1));
    run.enter(MAP_A);
    assert!(!run.hidden(MAP_A, 1), "home until she was seen elsewhere");
    // Seen at the lab by day, she stays there once her shift ends.
    let mut run = Run::in_town(stay_town(), INSTANCES, 10);
    run.enter(MAP_B);
    run.tick(DOC, MAP_B);
    assert!(!run.hidden(MAP_B, 1));
    let at = run.obj(MAP_B, 1).hex;
    run.world.game_time = 20 * HOUR;
    run.tick(DOC, MAP_B);
    assert!(!run.hidden(MAP_B, 1), "she does not vanish");
    assert_eq!(run.obj(MAP_B, 1).hex, at);
    // Nor is she at home, and she is still there when the player returns.
    run.enter(MAP_A);
    assert!(run.hidden(MAP_A, 1));
    run.enter(MAP_B);
    assert!(!run.hidden(MAP_B, 1));
}

/// The engine changes no visibility while it restores a map the player
/// comes back to; the map's script asks for one update, which then shows and
/// hides what was switched meanwhile. A fresh map needs none.
#[test]
fn a_map_entered_again_asks_for_an_update() {
    let mut run = Run::at(20);
    run.enter(MAP_A);
    assert_eq!(run.world.map_update_requests, 0, "a fresh map");
    assert!(!run.hidden(MAP_A, 3));
    // Switched off while the player is on another map.
    run.enter(MAP_B);
    run.set_global(&group_global(), 0);
    run.world.restoring = true;
    run.enter(MAP_A);
    run.world.restoring = false;
    assert!(!run.hidden(MAP_A, 3), "nothing changes during the load");
    assert_eq!(run.world.map_update_requests, 1);
    run.update(MAP_A);
    assert!(run.hidden(MAP_A, 3), "the update hides the switch");
}
