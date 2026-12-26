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
    Anchor, BaseFiles, FormKey, HexAt, Module, PackageEvent, PlacedGroup, PlacedKind, PlacedObject,
    Placement, RunTarget, SimConfig, SimId, SimKind, SimSlice, actor_sub, quest_sub,
};
use transpile::lowered::{LowerFacts, LowerOutput, ProgramPlan};
use transpile::obscript::DeclaredVar;
use transpile::package_bus::{at, presence_global};
use transpile::source::{
    SimSource, SourceActor, SourceBase, SourceBody, SourceCondition, SourceGlobal, SourceLocation,
    SourceLogEntry, SourceMessage, SourceName, SourcePackage, SourcePatrolPoint, SourcePosition,
    SourceQuest, SourceRef, SourceScript, SourceStage, SourceTarget,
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
/// A travel to the lab on B, given to one guard by a script.
const P_POST: u32 = 0x125;
const GUARD_SCRIPT: u32 = 0x126;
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
    TOWN.get_or_init(|| guard_town(None))
}

/// The same, the guard's base running a script.
fn guard_town(script: Option<&str>) -> Town {
    guard_town_with(script, |_| {})
}

fn guard_town_with(script: Option<&str>, change: impl FnOnce(&mut SimSource)) -> Town {
    let (mut s, mut slice) = town_source(true);
    s.packages.insert(key(P_LAB), greet_package("PrLabPackage"));
    for (id, sig, name) in [
        (GUARD, "NPC_", "PrGuard"),
        (P_GREET, "PACK", "PrGreetPackage"),
        (P_POST, "PACK", "PrPostPackage"),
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
            script: script.map(|_| key(GUARD_SCRIPT)),
        },
    );
    let mut guard = actor("PrGuard", vec![key(P_GREET)]);
    if let Some(source) = script {
        guard.script = Some(key(GUARD_SCRIPT));
        s.base_scripts.insert(key(GUARD), key(GUARD_SCRIPT));
        s.names.push(SourceName {
            form: key(GUARD_SCRIPT),
            sig: "SCPT".to_owned(),
            editor_id: "PrGuardScript".to_owned(),
        });
        s.names.sort();
        s.scripts.insert(
            key(GUARD_SCRIPT),
            SourceScript {
                editor_id: Some("PrGuardScript".to_owned()),
                script_type: 0,
                body: body(source),
            },
        );
    }
    s.actors.insert(key(GUARD), guard);
    s.packages
        .insert(key(P_GREET), greet_package("PrGreetPackage"));
    // Scripts that name one of the guards: a move to the spot on B, and
    // a package that leads to the lab there.
    s.packages
        .insert(key(P_POST), travel("PrPostPackage", R_LAB, None));
    let quest = s.quests.get_mut(&key(QUEST)).expect("the quest");
    for (index, script) in [
        (20, "PrGuardRefA.MoveTo PrSpot"),
        (30, "PrGuardRefC.AddScriptPackage PrPostPackage"),
    ] {
        quest.stages.push(SourceStage {
            index,
            entries: vec![SourceLogEntry {
                flags: 0,
                conditions: Vec::new(),
                text: None,
                script: Some(body(script)),
                next_quest: None,
            }],
        });
    }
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
    for (map, reference, hex, id) in [(MAP_A, R_GATE_A, 10_310, 5), (MAP_C, R_GATE_C, 14_310, 2)] {
        let mut o = placed(map, reference, SWITCH, hex, Some(id));
        o.group = Some(group(reference));
        objects.push(o);
    }
    let mut placement = Placement::new(objects);
    placement.sort();
    slice.placement = placement;
    change(&mut s);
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
fn a_presence_move_puts_her_there_and_then_her_packages_go_on() {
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
    // The move is made. Her bed is on A, so she walks to the door.
    // (The spot itself is beside that door.)
    run.obj_mut(MAP_B, 1).hex = DOC_COPY_HEX as i32;
    run.world.transcript.clear();
    run.tick(DOC, MAP_B);
    assert!(!run.hidden(MAP_B, 1), "she does not vanish");
    assert_eq!(run.moves().last(), Some(&(DOOR_BA as i32)));
    assert_eq!(run.global(&presence), 0);
    run.obj_mut(MAP_B, 1).hex = DOOR_BA as i32;
    run.tick(DOC, MAP_B);
    assert!(run.hidden(MAP_B, 1));
    run.enter(MAP_A);
    assert!(!run.hidden(MAP_A, 1), "at home again");
}

const CROWD: u32 = 0x113;
const P_CROWD: u32 = 0x124;
/// The crowd's references, the first with no link, and where each stands.
const R_CROWD: [u32; 4] = [0x220, 0x221, 0x222, 0x223];
const CROWD_HEX: [u32; 4] = [20_100, 22_100, 24_100, 26_100];
/// The markers the others link to, and the one each of those links to.
const R_LINKS: [u32; 3] = [0x231, 0x232, 0x233];
const LINK_HEX: [u32; 3] = [22_110, 24_110, 26_110];
const R_NEXT: [u32; 3] = [0x241, 0x242, 0x243];
const NEXT_HEX: [u32; 3] = [22_120, 24_120, 26_120];
const CROWD_INSTANCES: &[(u32, &str, u32)] = &[
    (CROWD, MAP_A, 20),
    (CROWD, MAP_A, 21),
    (CROWD, MAP_A, 22),
    (CROWD, MAP_A, 23),
];

/// Four people of one base on A, three of them each linked to a marker of
/// its own, whose only package is `package`.
fn crowd_town(package: SourcePackage) -> &'static Town {
    crowd_town_with(package, |_| {})
}

/// The same, with a change to its slice.
fn crowd_town_with(package: SourcePackage, change: impl FnOnce(&mut SimSlice)) -> &'static Town {
    Box::leak(Box::new(changed_town(|s, slice| {
        let mut refs = vec![(CROWD, "NPC_", "PrCrowd".to_owned())];
        refs.push((P_CROWD, "PACK", "PrCrowdPackage".to_owned()));
        for (name, sig, list) in [
            ("PrCrowdRef", "ACHR", &R_CROWD[..]),
            ("PrLink", "REFR", &R_LINKS),
            ("PrNext", "REFR", &R_NEXT),
        ] {
            for (i, r) in list.iter().enumerate() {
                refs.push((*r, sig, format!("{name}{i}")));
            }
        }
        for (form, sig, name) in refs {
            s.names.push(SourceName {
                form: key(form),
                sig: sig.to_owned(),
                editor_id: name,
            });
        }
        s.names.sort();
        let person = s.refs[&key(R_FARMER)].clone();
        let marker = s.refs[&key(R_LAB)].clone();
        for i in 0..4usize {
            let mut row = person.clone();
            row.base = Some(key(CROWD));
            row.editor_id = None;
            row.linked_ref = i.checked_sub(1).map(|k| key(R_LINKS[k]));
            s.refs.insert(key(R_CROWD[i]), row);
            s.ref_bases.insert(key(R_CROWD[i]), key(CROWD));
            let mut o = placed(MAP_A, R_CROWD[i], CROWD, CROWD_HEX[i], Some(20 + i as u32));
            o.linked_ref = i.checked_sub(1).map(|k| key(R_LINKS[k]));
            slice.placement.objects.push(o);
        }
        for i in 0..3 {
            for (r, hex, next) in [
                (R_LINKS[i], LINK_HEX[i], Some(R_NEXT[i])),
                (R_NEXT[i], NEXT_HEX[i], None),
            ] {
                let mut row = marker.clone();
                row.editor_id = None;
                row.linked_ref = next.map(key);
                s.refs.insert(key(r), row);
                s.ref_bases.insert(key(r), key(MARKER));
                let mut o = placed(MAP_A, r, MARKER, hex, None);
                o.linked_ref = next.map(key);
                slice.placement.objects.push(o);
            }
        }
        s.bases.insert(
            key(CROWD),
            SourceBase {
                sig: "NPC_".to_owned(),
                editor_id: Some("PrCrowd".to_owned()),
                script: None,
            },
        );
        s.actors
            .insert(key(CROWD), actor("PrCrowd", vec![key(P_CROWD)]));
        s.packages.insert(key(P_CROWD), package);
        // Open ground all round them.
        slice.walkable.insert(
            MAP_A.to_owned(),
            vec![transpile::ir::WalkMask {
                elevation: 0,
                hexes: (18_000..28_000).collect(),
            }],
        );
        change(slice);
    })))
}

/// A package at the linked reference.
fn at_link(package_type: u8) -> SourcePackage {
    let mut package = travel("PrCrowdPackage", R_LAB, None);
    package.package_type = package_type;
    package.location = Some(SourceLocation {
        location_type: 6,
        form: None,
        value: 0,
        radius: 0,
    });
    package
}

/// Where each of the crowd is told to walk on its first ticks.
fn crowd_walks(run: &mut Run, ticks: usize) -> [Vec<i32>; 4] {
    [20, 21, 22, 23].map(|id| {
        run.world.transcript.clear();
        for _ in 0..ticks {
            run.world.game_time += 20;
            run.ticks_of(CROWD, MAP_A, id, 1);
        }
        let mut moves = run.moves();
        moves.dedup();
        moves
    })
}

/// `count` people of one base, five on each of as many maps as that takes.
/// Each walks a post of its own by day, greets the player at another of its
/// own in the evening and wanders round where it stands at night; all run
/// one script that reacts to a hit, a fight and a death. The town with them
/// and the plan of the program they share.
fn many_people(count: u32) -> (Town, ProgramPlan) {
    many_people_with(count, |_| {})
}

fn many_people_with(count: u32, change: impl FnOnce(&mut SimSource)) -> (Town, ProgramPlan) {
    const PER_MAP: u32 = 5;
    const PEOPLE: u32 = 0x1000;
    const POSTS: u32 = 0x2000;
    const NIGHT: u32 = 0x125;
    const GREET: u32 = 0x126;
    const SCRIPT: u32 = 0x127;
    let town = changed_town(|s, slice| {
        let mut names = vec![
            (CROWD, "NPC_", "PrCrowd".to_owned()),
            (P_CROWD, "PACK", "PrCrowdPackage".to_owned()),
            (NIGHT, "PACK", "PrCrowdNight".to_owned()),
            (GREET, "PACK", "PrCrowdGreet".to_owned()),
            (SCRIPT, "SCPT", "PrCrowdScript".to_owned()),
        ];
        let person = s.refs[&key(R_FARMER)].clone();
        let marker = s.refs[&key(R_LAB)].clone();
        for i in 0..count {
            let map = format!("cr{:03}", i / PER_MAP);
            let hex = 10_100 + (i % PER_MAP) * 2_000;
            names.push((PEOPLE + i, "ACHR", format!("PrCrowdRef{i}")));
            names.push((POSTS + i, "REFR", format!("PrPost{i}")));
            for (reference, base, hex, id, row) in [
                (PEOPLE + i, CROWD, hex, Some(20 + i % PER_MAP), &person),
                (POSTS + i, MARKER, hex + 15, None, &marker),
            ] {
                let mut row = row.clone();
                row.base = Some(key(base));
                row.editor_id = None;
                row.linked_ref = (base == CROWD).then(|| key(POSTS + i));
                let mut o = placed(MAP_A, reference, base, hex, id);
                o.map.clone_from(&map);
                o.map_number = 20 + i / PER_MAP;
                o.linked_ref = row.linked_ref.clone();
                s.refs.insert(key(reference), row);
                s.ref_bases.insert(key(reference), key(base));
                slice.placement.objects.push(o);
            }
            slice.walkable.entry(map).or_insert_with(|| {
                vec![transpile::ir::WalkMask {
                    elevation: 0,
                    hexes: (8_000..20_000).collect(),
                }]
            });
        }
        s.names
            .extend(names.into_iter().map(|(form, sig, name)| SourceName {
                form: key(form),
                sig: sig.to_owned(),
                editor_id: name,
            }));
        s.names.sort();
        s.bases.insert(
            key(CROWD),
            SourceBase {
                sig: "NPC_".to_owned(),
                editor_id: Some("PrCrowd".to_owned()),
                script: Some(key(SCRIPT)),
            },
        );
        s.base_scripts.insert(key(CROWD), key(SCRIPT));
        s.scripts.insert(
            key(SCRIPT),
            SourceScript {
                editor_id: Some("PrCrowdScript".to_owned()),
                script_type: 0,
                body: body(
                    "scn PrCrowdScript\n\
                     begin GameMode\nif GetDistance Player < 300\nevp\nendif\nend\n\
                     begin OnHit Player\nif GetStage PrQuest < 10\nevp\nendif\nend\n\
                     begin OnStartCombat Player\nSetStage PrQuest 10\nend\n\
                     begin OnDeath\nSetStage PrQuest 10\nend\n",
                ),
            },
        );
        let mut crowd = actor("PrCrowd", vec![key(P_CROWD), key(GREET), key(NIGHT)]);
        crowd.script = Some(key(SCRIPT));
        s.actors.insert(key(CROWD), crowd);
        let mut post = at_link(6);
        post.schedule = Some((-1, -1, 0, 8, 10));
        s.packages.insert(key(P_CROWD), post);
        let mut greet = greet_package("PrCrowdGreet");
        greet.schedule = Some((-1, -1, 0, 18, 4));
        greet.location = at_link(6).location;
        s.packages.insert(key(GREET), greet);
        s.packages.insert(key(NIGHT), idle_at_home(0));
        change(s);
    });
    let plan = program_of(&town, CROWD).clone();
    (town, plan)
}

fn program_of(town: &Town, base: u32) -> &ProgramPlan {
    let owner = key(base).to_string();
    let programs = &town.out.plan.programs;
    let found = programs.iter().find(|p| p.owner == owner);
    found.expect("the base's program")
}

/// The raiders of Fallout 3 (155 of one base): each person, each map and
/// each package had its own temporaries, and the program came out empty.
#[test]
fn two_hundred_people_share_one_program() {
    let (few, small) = many_people(20);
    let (many, large) = many_people(200);
    for town in [&few, &many] {
        assert_eq!(town.out.plan.fallbacks, [], "no program is empty");
    }
    for name in [
        "pk_tick",
        "critter_p_proc",
        "damage_p_proc",
        "combat_p_proc",
    ] {
        assert!(large.procedures.iter().any(|p| p == name), "{name}");
    }
    let most = transpile::codegen::MAX_FRAME_VALUES;
    assert!(
        large.size.compact && large.size.held <= most / 2,
        "{large:?}"
    );
    // What it holds does not grow with the people.
    let (compact, town) = (0..)
        .map(|i| 40 + 20 * i)
        .find_map(|n| {
            let (town, plan) = many_people(n);
            plan.size.compact.then_some((plan, town))
        })
        .expect("some crowd needs compact code");
    assert_eq!(town.out.plan.fallbacks, []);
    assert_eq!(
        (compact.size.held, compact.size.peak),
        (large.size.held, large.size.peak)
    );
    assert!(!small.size.compact || small.size.held <= most);
}

/// A script that names each of the 200 gives each a mailbox, which the
/// program they share empties: one after the other, in the same room.
#[test]
fn two_hundred_named_people_share_one_program() {
    let (town, plan) = many_people_with(200, |s| {
        let everyone: String = (0..200)
            .map(|i| format!("PrCrowdRef{i}.evp\nPrCrowdRef{i}.MoveTo PrSpot\n"))
            .collect();
        let quest = s.quests.get_mut(&key(QUEST)).expect("the quest");
        quest.stages.push(SourceStage {
            index: 30,
            entries: vec![SourceLogEntry {
                flags: 0,
                conditions: Vec::new(),
                text: None,
                script: Some(body(&everyone)),
                next_quest: None,
            }],
        });
    });
    assert_eq!(town.out.plan.fallbacks, []);
    let most = transpile::codegen::MAX_FRAME_VALUES;
    assert!(plan.size.held <= most, "{:?}", plan.size);
}

#[test]
fn each_of_a_crowd_goes_to_its_own_link() {
    let town = crowd_town(at_link(6));
    let mut run = Run::in_town(town, CROWD_INSTANCES, 9);
    run.enter(MAP_A);
    let walks = crowd_walks(&mut run, 2);
    assert!(walks[0].is_empty(), "no link: it stays");
    for (walk, hex) in walks[1..].iter().zip(LINK_HEX) {
        assert_eq!(*walk, [hex as i32]);
    }
}

#[test]
fn each_of_a_crowd_walks_its_own_patrol() {
    let town = crowd_town(at_link(13));
    let mut run = Run::in_town(town, CROWD_INSTANCES, 9);
    run.enter(MAP_A);
    let walks = crowd_walks(&mut run, 2);
    assert!(walks[0].is_empty(), "no chain: it stays");
    for (walk, hex) in walks[1..].iter().zip(LINK_HEX) {
        assert_eq!(*walk, [hex as i32]);
    }
    // At its first point each goes on to its own second.
    for (id, hex) in (21..).zip(LINK_HEX) {
        run.obj_mut(MAP_A, id).hex = hex as i32;
    }
    let walks = crowd_walks(&mut run, 3);
    for (walk, hex) in walks[1..].iter().zip(NEXT_HEX) {
        assert_eq!(walk.last(), Some(&(hex as i32)));
    }
}

#[test]
fn each_of_a_crowd_follows_its_own_link() {
    let mut package = at_link(1);
    package.location = None;
    package.target = Some(SourceTarget {
        target_type: 3,
        form: None,
        value: 0,
        count: 0,
    });
    // What they link to are objects here.
    let town = crowd_town_with(package, |slice| {
        for (i, link) in R_LINKS.iter().enumerate() {
            let list = &mut slice.placement.objects;
            let o = list
                .iter_mut()
                .find(|o| o.reference == Some(key(*link)))
                .expect("the link");
            o.marker = false;
            o.object_id = Some(40 + i as u32);
            o.pid = Some(0x0200_0001);
        }
    });
    let mut run = Run::in_town(town, CROWD_INSTANCES, 9);
    run.world.objs_distance = Some(20);
    run.enter(MAP_A);
    let walks = crowd_walks(&mut run, 2);
    assert!(walks[0].is_empty(), "nobody to follow");
    for (walk, link) in walks[1..].iter().zip(LINK_HEX) {
        assert!(!walk.is_empty(), "nobody goes to {link}");
        for hex in walk {
            assert!((hex - link as i32).abs() <= 401, "sent to {hex}");
        }
    }
}

/// A sandbox near the editor location, within 512 units; `flags`: the
/// package's type flags.
fn idle_at_home(flags: u16) -> SourcePackage {
    let mut package = at_link(12);
    package.type_flags = flags;
    package.location = Some(SourceLocation {
        location_type: 3,
        form: None,
        value: 0,
        radius: 512,
    });
    package
}

#[test]
fn each_of_a_crowd_wanders_round_its_own_place() {
    let town = crowd_town(idle_at_home(0));
    let mut run = Run::in_town(town, CROWD_INSTANCES, 9);
    run.world.objs_distance = Some(20);
    run.enter(MAP_A);
    // Clamped to what each draw asks for.
    run.world.randoms = (0..4_000).map(|i| i * 7 % 16 + 1).collect();
    let mut seen = [0; 4];
    for (i, walks) in crowd_walks(&mut run, 400).iter().enumerate() {
        for hex in walks {
            let own = CROWD_HEX[i] as i32;
            assert!(
                (hex / 200 - own / 200).abs() <= 9 && (hex % 200 - own % 200).abs() <= 9,
                "person {i} of {own} sent to {hex}"
            );
        }
        seen[i] = walks
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len();
    }
    assert!(
        seen.iter().all(|n| *n > 3),
        "hexes each was sent to: {seen:?}"
    );
}

/// The same package round where they stand (contracts 14.183).
fn idle_where_they_stand(flags: u16) -> SourcePackage {
    let mut package = idle_at_home(flags);
    if let Some(location) = &mut package.location {
        location.location_type = 2;
    }
    package
}

#[test]
fn round_where_they_stand_each_of_a_crowd_wanders_round_its_own_place() {
    let town = crowd_town(idle_where_they_stand(0));
    let mut run = Run::in_town(town, CROWD_INSTANCES, 9);
    run.world.objs_distance = Some(20);
    run.enter(MAP_A);
    run.world.randoms = (0..4_000).map(|i| i * 7 % 16 + 1).collect();
    for (i, walks) in crowd_walks(&mut run, 400).iter().enumerate() {
        let own = CROWD_HEX[i] as i32;
        let seen: std::collections::BTreeSet<_> = walks.iter().collect();
        assert!(seen.len() > 3, "person {i} was sent to {seen:?}");
        for hex in seen {
            assert!(
                (hex / 200 - own / 200).abs() <= 9 && (hex % 200 - own % 200).abs() <= 9,
                "person {i} of {own} sent to {hex}"
            );
        }
    }
    // With the player beside them they stand, as anybody does (16).
    run.world.objs_distance = Some(3);
    assert!(crowd_walks(&mut run, 40).iter().all(Vec::is_empty));
}

#[test]
fn who_was_moved_before_wanders_round_where_the_package_found_them() {
    let town = crowd_town(idle_where_they_stand(0));
    let mut run = Run::in_town(town, CROWD_INSTANCES, 9);
    // Not held by the player: they may have stopped in a door.
    run.world.objs_distance = Some(3);
    run.enter(MAP_A);
    for id in 20..24 {
        run.obj_mut(MAP_A, id).hex = 30_100;
    }
    run.world.randoms = (0..4_000).map(|i| i * 7 % 16 + 1).collect();
    for walks in crowd_walks(&mut run, 400) {
        assert!(!walks.is_empty(), "somebody only stands");
        for hex in walks {
            assert!(
                (hex / 200 - 150).abs() <= 6 && (hex % 200 - 100).abs() <= 6,
                "sent to {hex}"
            );
        }
    }
}

#[test]
fn round_where_they_stand_who_does_not_wander_stands() {
    let flags = transpile::packages::SANDBOX_NO_WANDERING;
    let town = crowd_town(idle_where_they_stand(flags));
    let mut run = Run::in_town(town, CROWD_INSTANCES, 9);
    run.world.objs_distance = Some(20);
    run.enter(MAP_A);
    for id in 20..24 {
        run.obj_mut(MAP_A, id).hex = 30_100;
    }
    assert!(crowd_walks(&mut run, 40).iter().all(Vec::is_empty));
}

#[test]
fn who_does_not_wander_goes_back_to_its_own_place_though_the_player_is_near() {
    let town = crowd_town(idle_at_home(transpile::packages::SANDBOX_NO_WANDERING));
    let mut run = Run::in_town(town, CROWD_INSTANCES, 9);
    run.world.objs_distance = Some(3);
    run.enter(MAP_A);
    // Their first ticks, where they were placed; then all are away.
    assert!(crowd_walks(&mut run, 2).iter().all(Vec::is_empty));
    for id in 20..24 {
        run.obj_mut(MAP_A, id).hex = 30_100;
    }
    let walks = crowd_walks(&mut run, 40);
    for (walk, own) in walks.iter().zip(CROWD_HEX) {
        assert!(!walk.is_empty(), "the one of {own} stays away");
        assert!(
            walk.iter().all(|hex| *hex == own as i32),
            "the one of {own} sent to {walk:?}"
        );
    }
}

/// The town with one change to its records and its slice.
fn changed_town(change: impl FnOnce(&mut SimSource, &mut SimSlice)) -> Town {
    let (mut source, mut slice) = town_source(true);
    change(&mut source, &mut slice);
    slice.placement.sort();
    let module = transpile::build_module(&source, &slice, &SimConfig::default()).expect("builds");
    let facts = LowerFacts::of_slice(&slice);
    let out = transpile::lower_layer(
        &module,
        &facts,
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .expect("lowers");
    for (path, bytes) in &out.lowered.files {
        if path.ends_with(".int") {
            assert_program_ok(path, bytes);
        }
    }
    Town { module, facts, out }
}

#[test]
fn a_move_the_player_did_not_see_ends_only_where_her_package_puts_her() {
    let presence = presence_global(&key(R_DOC));
    let mut run = Run::at(20);
    run.enter(MAP_A);
    run.stage(10);
    // While the player stays she is gone, and by no way back yet.
    run.world.game_time += 400;
    run.tick(DOC, MAP_A);
    assert!(run.hidden(MAP_A, 1));
    assert_ne!(run.global(&presence), 0);
    // A map she does not belong to changes nothing; her bed's map does.
    run.enter(MAP_C);
    assert_ne!(run.global(&presence), 0);
    run.enter(MAP_A);
    assert_eq!(run.global(&presence), 0);
    assert!(!run.hidden(MAP_A, 1));
}

#[test]
fn a_move_to_the_map_of_her_package_lasts() {
    // By day her place is the lab, on B as the spot is.
    let presence = presence_global(&key(R_DOC));
    let mut run = Run::at(10);
    run.enter(MAP_A);
    run.stage(10);
    run.enter(MAP_B);
    run.tick(DOC, MAP_B);
    assert!(!run.hidden(MAP_B, 1));
    run.enter(MAP_A);
    run.tick(DOC, MAP_A);
    assert!(run.hidden(MAP_A, 1));
    assert_eq!(run.global(&presence), at::pack(2, 0, 0) + at::SETTLED);
    // The evening's bed ends it while the player is on A: she comes home.
    run.world.game_time = 20 * HOUR;
    run.tick(DOC, MAP_A);
    assert_eq!(run.global(&presence), 0);
    assert!(!run.hidden(MAP_A, 1));
}

#[test]
fn a_move_into_a_closed_room_lasts_and_one_across_country_ends_unseen() {
    static CLOSED: OnceLock<Town> = OnceLock::new();
    static OPEN: OnceLock<Town> = OnceLock::new();
    let presence = presence_global(&key(R_DOC));
    let closed = CLOSED.get_or_init(|| changed_town(|_, slice| slice.exits.clear()));
    let mut run = Run::in_town(closed, INSTANCES, 20);
    run.enter(MAP_A);
    run.stage(10);
    run.enter(MAP_B);
    run.tick(DOC, MAP_B);
    run.enter(MAP_A);
    run.tick(DOC, MAP_A);
    assert_ne!(run.global(&presence), 0, "no way leads back");
    assert!(run.hidden(MAP_A, 1));
    // Two exteriors no door joins: she goes, but not before the player's
    // eyes, for want of a door to leave by.
    let open = OPEN.get_or_init(|| {
        changed_town(|_, slice| {
            slice.exits.clear();
            slice.outdoors = [MAP_A, MAP_B].map(str::to_owned).into();
        })
    });
    let mut run = Run::in_town(open, INSTANCES, 20);
    run.enter(MAP_A);
    run.stage(10);
    run.enter(MAP_B);
    run.world.game_time += 400;
    run.tick(DOC, MAP_B);
    assert!(!run.hidden(MAP_B, 1));
    assert_ne!(run.global(&presence), 0);
    run.enter(MAP_A);
    assert_eq!(run.global(&presence), 0);
    assert!(!run.hidden(MAP_A, 1));
}

#[test]
fn a_move_to_a_map_without_a_copy_leaves_him_where_he_is() {
    // The farmer has a copy on C only; moved to C he goes, to B he stays.
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| {
        changed_town(|s, _| {
            let quest = s.quests.get_mut(&key(QUEST)).unwrap();
            for (index, target) in [(20, "PrSpot"), (30, "PrYard")] {
                quest.stages.push(SourceStage {
                    index,
                    entries: vec![SourceLogEntry {
                        flags: 0,
                        conditions: Vec::new(),
                        text: None,
                        script: Some(body(&format!("PrFarmerRef.MoveTo {target}"))),
                        next_quest: None,
                    }],
                });
            }
            s.packages
                .insert(key(P_YARD), travel("PrYardPackage", R_BED, None));
        })
    });
    let presence = presence_global(&key(R_FARMER));
    let mut run = Run::in_town(town, INSTANCES, 10);
    run.enter(MAP_A);
    run.stage(20);
    assert_eq!(run.global(&presence), 0);
    assert!(!run.hidden(MAP_A, 2));
    run.stage(30);
    assert_eq!(run.global(&presence), at::pack(3, YARD_HEX, 0));
    assert!(run.hidden(MAP_A, 2));
}

const R_FAR: u32 = 0x208;

/// The doortown where nobody's packages take the nomad anywhere and her home
/// is on no map: she has a copy on B alone. `PrFar` stands on no map either.
/// Each stage and the doctor's death run the code given.
fn fetched_town(stages: &[(i16, &str)], death: &str) -> Town {
    changed_town(|s, _| {
        s.names.push(SourceName {
            form: key(R_FAR),
            sig: "REFR".to_owned(),
            editor_id: "PrFar".to_owned(),
        });
        s.names.sort();
        let mut far = s.refs[&key(R_SPOT)].clone();
        far.editor_id = Some("PrFar".to_owned());
        s.refs.insert(key(R_FAR), far);
        s.ref_bases.insert(key(R_FAR), key(MARKER));
        s.actors.get_mut(&key(NOMAD)).unwrap().packages.clear();
        // The farmer's own place is on his own map.
        s.packages
            .insert(key(P_YARD), travel("PrYardPackage", R_BED, None));
        let quest = s.quests.get_mut(&key(QUEST)).unwrap();
        for (index, code) in stages {
            quest.stages.push(SourceStage {
                index: *index,
                entries: vec![SourceLogEntry {
                    flags: 0,
                    conditions: Vec::new(),
                    text: None,
                    script: Some(body(code)),
                    next_quest: None,
                }],
            });
        }
        let script = s.scripts.get_mut(&key(DOC_SCRIPT)).unwrap();
        script.body = body(&format!(
            "scn PrDocScript\nref Who\nbegin OnLoad\nif GetStage PrQuest >= 100\n\
             endif\nend\nbegin OnDeath\n{death}\nend\n"
        ));
        script.body.vars = vec![DeclaredVar {
            index: 1,
            name: "Who".to_owned(),
            flags: 1,
        }];
    })
}

#[test]
fn someone_without_a_home_is_fetched_and_sent_away() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| {
        fetched_town(
            &[
                (20, "PrNomadRef.MoveTo PrSpot"),
                (30, "PrNomadRef.MoveTo PrFar"),
                (40, "PrFarmerRef.MoveTo PrFar"),
            ],
            "",
        )
    });
    let presence = presence_global(&key(R_NOMAD));
    let mut run = Run::in_town(town, INSTANCES, 10);
    run.enter(MAP_B);
    assert!(run.hidden(MAP_B, 2), "nobody has fetched her yet");
    run.stage(20);
    assert!(!run.hidden(MAP_B, 2), "fetched while the player watches");
    assert_eq!(run.obj(MAP_B, 2).hex, SPOT_HEX as i32);
    run.enter(MAP_A);
    run.enter(MAP_B);
    assert!(!run.hidden(MAP_B, 2), "still there on return");
    run.stage(30);
    assert!(run.hidden(MAP_B, 2), "sent back to where no map is");
    assert_eq!(run.global(&presence), at::NOWHERE);
    run.enter(MAP_A);
    run.enter(MAP_B);
    assert!(run.hidden(MAP_B, 2), "and away on return");
    // Fetched from elsewhere, she stands there when the player comes.
    run.enter(MAP_A);
    run.stage(20);
    run.enter(MAP_B);
    assert!(!run.hidden(MAP_B, 2));
    // One whose home is built stays where he is, as before.
    run.enter(MAP_A);
    run.stage(40);
    assert!(!run.hidden(MAP_A, 2));
}

#[test]
fn a_variable_fetches_whom_it_holds() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| {
        fetched_town(
            &[(30, "PrNomadRef.MoveTo PrFar")],
            "set Who to PrNomadRef\nWho.MoveTo PrSpot",
        )
    });
    let presence = presence_global(&key(R_NOMAD));
    let mut run = Run::in_town(town, INSTANCES, 23);
    run.enter(MAP_A);
    run.critter(DOC, MAP_A, "destroy_p_proc");
    assert_eq!(run.global(&presence), at::pack(2, SPOT_HEX, 0));
    run.enter(MAP_B);
    assert!(!run.hidden(MAP_B, 2));
    assert_eq!(run.obj(MAP_B, 2).hex, SPOT_HEX as i32);
}

#[test]
fn a_variable_sends_away_whom_it_holds() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| {
        fetched_town(
            &[(20, "PrNomadRef.MoveTo PrSpot")],
            "set Who to PrNomadRef\nWho.MoveTo PrFar",
        )
    });
    let presence = presence_global(&key(R_NOMAD));
    let mut run = Run::in_town(town, INSTANCES, 23);
    run.enter(MAP_A);
    run.stage(20);
    assert_eq!(run.global(&presence), at::pack(2, SPOT_HEX, 0));
    run.critter(DOC, MAP_A, "destroy_p_proc");
    assert_eq!(run.global(&presence), at::NOWHERE);
    run.enter(MAP_B);
    assert!(run.hidden(MAP_B, 2));
}

/// The farmer follows `whom`, with copies on both other maps; the doctor is
/// at the lab on B by day and at home on A by night.
fn follow_town(whom: u32) -> Town {
    follow_town_with(whom, |_| {})
}

/// The same, with one more change to its records.
fn follow_town_with(whom: u32, change: impl FnOnce(&mut SimSource)) -> Town {
    bound_town(1, whom, 0, None, change)
}

/// The farmer's package of `package_type` names no place, only `whom` and
/// how far from there; from `hour` on for ten hours.
fn bound_town(
    package_type: u8,
    whom: u32,
    units: i32,
    hour: Option<i8>,
    change: impl FnOnce(&mut SimSource),
) -> Town {
    changed_town(|s, slice| {
        change(s);
        s.packages.insert(
            key(P_YARD),
            SourcePackage {
                package_type,
                location: None,
                target: Some(SourceTarget {
                    target_type: 0,
                    form: Some(key(whom)),
                    value: 0,
                    count: units,
                }),
                ..travel("PrYardPackage", R_YARD, hour)
            },
        );
        let mut objects = slice.placement.objects.clone();
        objects.push(copy(MAP_B, R_FARMER, FARMER, FARMER_ON_B, 7));
        slice.placement = Placement::new(objects);
    })
}

const FARMER_ON_B: u32 = 12_170;

const FOLLOWERS: &[(u32, &str, u32)] = &[
    (DOC, MAP_A, 1),
    (DOC, MAP_B, 1),
    (FARMER, MAP_A, 2),
    (FARMER, MAP_B, 7),
    (FARMER, MAP_C, 1),
];

#[test]
fn a_follower_is_where_the_one_he_follows_is() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| follow_town(R_DOC));
    let see = |run: &mut Run| {
        [(MAP_A, 2), (MAP_B, 7), (MAP_C, 1)].map(|(map, id)| {
            run.enter(map);
            for base in [FARMER, DOC, FARMER] {
                if base == FARMER || map != MAP_C {
                    run.world.game_time += 400;
                    run.tick(base, map);
                }
            }
            // On his way out by the door.
            if !run.hidden(map, id) && run.moves().last() == Some(&(DOOR_AB as i32)) {
                run.obj_mut(map, id).hex = DOOR_AB as i32;
                run.tick(FARMER, map);
            }
            run.world.transcript.clear();
            !run.hidden(map, id)
        })
    };
    // By day with her on B, by night at home with her.
    let mut run = Run::in_town(town, FOLLOWERS, 9);
    assert_eq!(see(&mut run), [false, true, false]);
    let mut run = Run::in_town(town, FOLLOWERS, 20);
    assert_eq!(see(&mut run), [true, false, false]);
    // She is dead: he stays at home.
    let mut run = Run::in_town(town, FOLLOWERS, 9);
    run.set_global(&dead_global(), 1);
    for (map, id) in [(MAP_A, 1), (MAP_B, 1)] {
        run.obj_mut(map, id).hidden = true;
    }
    assert_eq!(see(&mut run), [true, false, false]);
}

/// Contracts 14.201: a fight may open before anybody's first turn, and nobody
/// gets one while it lasts. The farmer goes with the nomad, she with the
/// doctor; the farmer's program is the first of the two in the broadcast.
#[test]
fn who_goes_with_another_is_there_before_the_first_turn() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| {
        changed_town(|s, slice| {
            for (package, whom) in [(P_YARD, R_NOMAD), (P_ROUNDS, R_DOC)] {
                let mut along = travel("PrAlongPackage", R_YARD, None);
                (along.package_type, along.location) = (1, None);
                along.target = Some(SourceTarget {
                    target_type: 0,
                    form: Some(key(whom)),
                    value: 0,
                    count: 0,
                });
                s.packages.insert(key(package), along);
            }
            let mut objects = slice.placement.objects.clone();
            objects.push(copy(MAP_B, R_FARMER, FARMER, FARMER_ON_B, 7));
            objects.push(placed(MAP_A, R_NOMAD, NOMAD, FARMER_HEX + 6, Some(4)));
            slice.placement = Placement::new(objects);
        })
    });
    let all = &[
        (DOC, MAP_A, 1),
        (DOC, MAP_B, 1),
        (FARMER, MAP_A, 2),
        (FARMER, MAP_B, 7),
        (NOMAD, MAP_A, 4),
        (NOMAD, MAP_B, 2),
    ];
    // The entry with its map update, and the updates asked for in it.
    let enter = |run: &mut Run, map: &'static str| {
        run.enter(map);
        run.world.map_update_requests = 0;
        run.update(map);
        let mut asked = 0;
        while std::mem::take(&mut run.world.map_update_requests) > 0 {
            asked += 1;
            assert!(asked < 5, "updates without an end");
            run.update(map);
        }
        asked
    };
    let there = |run: &Run| [1, 2, 7].map(|id| !run.hidden(MAP_B, id));
    // By day the doctor is on B, and both with her; nobody has had a turn.
    let mut run = Run::in_town(town, all, 9);
    assert_eq!(enter(&mut run, MAP_B), 1, "she asks for the farmer");
    assert_eq!(there(&run), [true, true, true]);
    let stands = |run: &Run| [2, 7].map(|id| run.obj(MAP_B, id).hex);
    let placed_at = [NOMAD_COPY_HEX as i32, FARMER_ON_B as i32];
    assert_eq!(stands(&run), placed_at, "beside her, not at the door");
    // Their turns keep them there, and no later update moves them.
    for (base, id) in [(FARMER, 7), (NOMAD, 2)] {
        run.ticks_of(base, MAP_B, id, 1);
    }
    run.update(MAP_B);
    assert_eq!(there(&run), [true, true, true]);
    // Night: she is at home, and so are they. Who was here is gone at once.
    run.world.game_time = 20 * HOUR;
    enter(&mut run, MAP_B);
    assert_eq!(there(&run), [false, false, false]);
    enter(&mut run, MAP_A);
    assert_eq!([1, 4, 2].map(|id| run.hidden(MAP_A, id)), [false; 3]);
}

#[test]
fn who_follows_the_player_is_on_the_players_map_once() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| follow_town(PLAYER_REF));
    let mut run = Run::in_town(town, FOLLOWERS, 9);
    for (map, id) in [(MAP_A, 2), (MAP_B, 7), (MAP_C, 1)] {
        run.enter(map);
        run.ticks_of(FARMER, map, id, 2);
        assert!(!run.hidden(map, id), "with the player on {map}");
    }
    // In the party the object that comes along is the one shown.
    run.world.party = vec![object(MAP_A, 2)];
    run.enter(MAP_B);
    run.ticks_of(FARMER, MAP_B, 7, 2);
    assert!(run.hidden(MAP_B, 7));
    run.enter(MAP_A);
    run.ticks_of(FARMER, MAP_A, 2, 2);
    assert!(!run.hidden(MAP_A, 2));
}

/// Contracts 14.127: what else is known of a follower wins over his follow.
/// By day she is on B, and he would be at her side there.
#[test]
fn a_follower_is_never_there_twice() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| {
        follow_town_with(R_DOC, |s| {
            let quest = s.quests.get_mut(&key(QUEST)).unwrap();
            let mut moved = quest.stages[0].clone();
            moved.index = 20;
            moved.entries[0].script = Some(body("PrFarmerRef.MoveTo PrYard"));
            quest.stages.push(moved);
            // One who can be in the party has a follow of the player too.
            let mut along = travel("PrAlongPackage", R_YARD, None);
            (along.package_type, along.location) = (1, None);
            along.target = Some(SourceTarget {
                target_type: 0,
                form: Some(key(PLAYER_REF)),
                value: 0,
                count: 0,
            });
            s.packages.insert(key(0x150), along);
            let farmer = s.actors.get_mut(&key(FARMER)).unwrap();
            farmer.packages.push(key(0x150));
        })
    });
    let day = || {
        let mut run = Run::in_town(town, FOLLOWERS, 9);
        run.enter(MAP_A);
        run
    };
    // Whether his object on `map` shows after a while there.
    let shows = |run: &mut Run, map: &'static str, id: u32| {
        run.enter(map);
        run.ticks_of(FARMER, map, id, 2);
        !run.hidden(map, id)
    };
    assert!(shows(&mut day(), MAP_B, 7), "with her on B");
    // Dead on A: his body is there.
    let mut run = day();
    run.obj_mut(MAP_A, 2).dead = true;
    run.set_global(&transpile::numbering::derived::dead(&key(R_FARMER)), 1);
    assert!(!shows(&mut run, MAP_B, 7), "dead on A");
    // In the party: the one that comes along is another object.
    let mut run = day();
    run.world.party = vec![object(MAP_A, 2)];
    assert!(!shows(&mut run, MAP_B, 7), "in the party");
    // A script put him on C, and there he is until his follow takes him on.
    let mut run = day();
    run.stage(20);
    assert_eq!(
        run.global(&presence_global(&key(R_FARMER))),
        at::pack(3, YARD_HEX, 0)
    );
    let here = [(MAP_A, 2), (MAP_B, 7), (MAP_C, 1)].map(|(map, id)| {
        run.enter(map);
        !run.hidden(map, id)
    });
    assert_eq!(
        here.iter().filter(|h| **h).count(),
        1,
        "moved to C: {here:?}"
    );
}

const FARMER_SCRIPT: u32 = 0x133;
const QUEST_SCRIPT: u32 = 0x134;

/// Gives the quest the variables `Called`, `Seen` and `Waited`, the doctor
/// a `GameMode` that answers a call, and the farmer one that takes a call
/// away and counts the seconds.
fn call_scripts(s: &mut SimSource) {
    let var = |index: u32, name: &str, flags: u8| DeclaredVar {
        index,
        name: name.to_owned(),
        flags,
    };
    for (form, name, script_type, source, vars) in [
        (
            QUEST_SCRIPT,
            "PrQuestScript",
            1,
            "scn PrQuestScript\nshort Called\nshort Seen\nfloat Waited\n",
            vec![
                var(CALLED, "Called", 1),
                var(SEEN, "Seen", 1),
                var(WAITED, "Waited", 0),
            ],
        ),
        (
            DOC_SCRIPT,
            "PrDocScript",
            0,
            "scn PrDocScript\nbegin GameMode\nif PrQuest.Called == 1\nset PrQuest.Seen to 1\n\
             set PrQuest.Called to 2\nendif\nend\n",
            Vec::new(),
        ),
        (
            FARMER_SCRIPT,
            "PrFarmerScript",
            0,
            "scn PrFarmerScript\nbegin GameMode\nif PrQuest.Called == 1\n\
             set PrQuest.Called to -1\nendif\n\
             set PrQuest.Waited to PrQuest.Waited + GetSecondsPassed\nend\n",
            Vec::new(),
        ),
    ] {
        if !s.names.iter().any(|n| n.form == key(form)) {
            s.names.push(SourceName {
                form: key(form),
                sig: "SCPT".to_owned(),
                editor_id: name.to_owned(),
            });
        }
        s.scripts.insert(
            key(form),
            SourceScript {
                editor_id: Some(name.to_owned()),
                script_type,
                body: SourceBody {
                    vars,
                    ..body(source)
                },
            },
        );
    }
    s.names.sort();
    s.quests.get_mut(&key(QUEST)).expect("the quest").script = Some(key(QUEST_SCRIPT));
    s.base_scripts.insert(key(FARMER), key(FARMER_SCRIPT));
    s.bases.get_mut(&key(FARMER)).expect("his base").script = Some(key(FARMER_SCRIPT));
    s.actors.get_mut(&key(FARMER)).expect("the farmer").script = Some(key(FARMER_SCRIPT));
}

/// The quest's variable `index`.
fn quest_var(index: u32) -> SimId {
    transpile::numbering::derived::quest_var(&SimId::of(SimKind::Quest, &key(QUEST)), index)
}

const CALLED: u32 = 1;
const SEEN: u32 = 2;
const WAITED: u32 = 3;

#[test]
fn who_is_elsewhere_does_nothing_here() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| changed_town(|s, _| call_scripts(s)));
    let [called, seen, waited] = [CALLED, SEEN, WAITED].map(quest_var);
    // At night the doctor is at home on A. The farmer is on C: his own
    // object stands hidden on A.
    let mut run = Run::in_town(town, INSTANCES, 2);
    run.enter(MAP_A);
    assert!(run.hidden(MAP_A, 2) && !run.hidden(MAP_A, 1));
    run.set_global(&called, 1);
    // The hidden one has its tick first, and leaves the call alone.
    for _ in 0..3 {
        run.world.game_time += 20;
        run.tick(FARMER, MAP_A);
    }
    assert_eq!((run.global(&called), run.global(&waited)), (1, 0));
    run.tick(DOC, MAP_A);
    assert_eq!((run.global(&called), run.global(&seen)), (2, 1));
    // Where he is, his script runs.
    run.enter(MAP_C);
    assert!(!run.hidden(MAP_C, 1));
    run.set_global(&called, 1);
    run.world.game_time += 20;
    run.tick(FARMER, MAP_C);
    assert_eq!(run.global(&called), -1);
}

#[test]
fn a_hidden_copy_puts_nobody_into_its_cell() {
    const CELL_B: u32 = 0x140;
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| {
        let (mut s, slice) = town_source(true);
        call_scripts(&mut s);
        s.names.push(SourceName {
            form: key(CELL_B),
            sig: "CELL".to_owned(),
            editor_id: "PrCellB".to_owned(),
        });
        s.names.sort();
        let stages = &mut s.quests.get_mut(&key(QUEST)).expect("the quest").stages;
        let mut asks = stages[0].clone();
        asks.index = 20;
        asks.entries[0].script = Some(body("set PrQuest.Seen to 5 + PrDocRef.GetInCell PrCellB"));
        stages.push(asks);
        let module = transpile::build_module(&s, &slice, &SimConfig::default()).expect("builds");
        let mut facts = LowerFacts::of_slice(&slice);
        for (map, cell) in [(MAP_A, 0x141), (MAP_B, CELL_B), (MAP_C, 0x142)] {
            facts.map_cells.insert(map.to_owned(), [key(cell)].into());
        }
        let config = SimConfig::default();
        let out = transpile::lower_layer(&module, &facts, &BaseFiles::default(), &config);
        let out = out.expect("lowers");
        for (path, bytes) in &out.lowered.files {
            if path.ends_with(".int") {
                assert_program_ok(path, bytes);
            }
        }
        Town { module, facts, out }
    });
    // At night she is at home on A, and her copy waits hidden on B; by day
    // it is the copy that stands there.
    for (hour, on_b) in [(2, 5), (9, 6)] {
        for (map, wanted) in [(MAP_A, 5), (MAP_B, on_b)] {
            let mut run = Run::in_town(town, INSTANCES, hour);
            run.enter(map);
            run.stage(20);
            assert_eq!(run.global(&quest_var(SEEN)), wanted, "{map} at {hour}");
        }
    }
    // Her body lies on B: she is in that cell still, also by night.
    let mut run = Run::in_town(town, INSTANCES, 9);
    run.enter(MAP_B);
    run.obj_mut(MAP_B, 1).dead = true;
    run.set_global(&dead_global(), 1);
    run.world.game_time = 20 * HOUR;
    run.enter(MAP_B);
    run.stage(20);
    assert_eq!(run.global(&quest_var(SEEN)), 6, "dead on B");
    // Dead on A, her copy on B stays hidden and says nothing.
    let mut run = Run::in_town(town, INSTANCES, 9);
    run.set_global(&dead_global(), 1);
    run.enter(MAP_B);
    run.stage(20);
    assert_eq!(run.global(&quest_var(SEEN)), 5, "dead elsewhere");
    // In the player's party she comes along; the copy on B stays hidden.
    let mut run = Run::in_town(town, INSTANCES, 2);
    run.world.party = vec![object(MAP_A, 1)];
    run.enter(MAP_B);
    assert!(run.hidden(MAP_B, 1));
    run.stage(20);
    assert_eq!(run.global(&quest_var(SEEN)), 6, "in the party");
}

#[test]
fn a_hidden_copy_is_far_from_everybody() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| {
        changed_town(|s, slice| {
            call_scripts(s);
            let stages = &mut s.quests.get_mut(&key(QUEST)).expect("the quest").stages;
            for (index, asks) in [
                (20, "if Player.GetDistance PrDocRef > 5000"),
                (21, "if PrDocRef.GetDistance PrSpot >= 50000"),
                (22, "if Player.GetInSameCell PrDocRef == 0"),
                (23, "if Player.GetDistance PrNomadRef > 5000"),
            ] {
                let mut stage = stages[0].clone();
                stage.index = index;
                stage.entries[0].script = Some(body(&format!(
                    "{asks}\nset PrQuest.Seen to 9\nelse\nset PrQuest.Seen to 3\nendif"
                )));
                stages.push(stage);
            }
            let mut off = stages[0].clone();
            off.index = 30;
            off.entries[0].script = Some(body("PrSwitchRef.Disable"));
            stages.push(off);
            // The nomad has copies alone, and hangs on the switch too.
            let nomad = s.refs.get_mut(&key(R_NOMAD)).unwrap();
            nomad.enable_parent = Some((key(R_SWITCH), false));
            for o in &mut slice.placement.objects {
                if o.base == Some(key(NOMAD)) {
                    o.group = Some(PlacedGroup {
                        root: key(R_SWITCH),
                        opposite: false,
                        initially_enabled: true,
                    });
                }
            }
        })
    });
    let answers = |run: &mut Run, stages: &[i16]| -> Vec<i32> {
        let ask = |stage: &i16| {
            run.set_global(&quest_var(SEEN), 0);
            run.stage(*stage);
            run.global(&quest_var(SEEN))
        };
        stages.iter().map(ask).collect()
    };
    let on = |hour: i32, map: &'static str| {
        let mut run = Run::in_town(town, INSTANCES, hour);
        run.enter(map);
        run
    };
    // At night she is at home on A, and her copy waits hidden on B, on the
    // floor of the player and a few steps from the spot: she is far away.
    let mut run = on(2, MAP_B);
    assert!(run.hidden(MAP_B, 1));
    assert_eq!(answers(&mut run, &[20, 21, 22]), [9, 9, 9]);
    // By day it is the copy that is near.
    let mut run = on(9, MAP_B);
    assert!(!run.hidden(MAP_B, 1));
    assert_eq!(answers(&mut run, &[20, 21, 22]), [3, 3, 3]);
    // Her own body on A: near at night, by day hidden and far.
    assert_eq!(answers(&mut on(2, MAP_A), &[20, 22]), [3, 3]);
    let mut run = on(9, MAP_A);
    assert!(run.hidden(MAP_A, 1));
    assert_eq!(answers(&mut run, &[20, 22]), [9, 9]);
    // Switched off she stands at home unseen, and the source still measures
    // to her; the copy on B is nobody.
    let mut run = on(2, MAP_A);
    run.stage(30);
    run.tick(DOC, MAP_A);
    assert!(run.hidden(MAP_A, 1));
    assert_eq!(answers(&mut run, &[20, 22]), [3, 3]);
    run.enter(MAP_B);
    assert!(run.hidden(MAP_B, 1));
    assert_eq!(answers(&mut run, &[20, 21, 22]), [9, 9, 9]);
    // Who has copies alone is at home nowhere: switched off, far away.
    let mut run = on(9, MAP_B);
    assert!(!run.hidden(MAP_B, 2));
    assert_eq!(answers(&mut run, &[23]), [3]);
    run.stage(30);
    run.tick(NOMAD, MAP_B);
    assert!(run.hidden(MAP_B, 2));
    assert_eq!(answers(&mut run, &[23]), [9]);
    // In the player's party she is where the player is.
    let mut run = on(2, MAP_B);
    run.world.party = vec![object(MAP_A, 1)];
    assert!(run.hidden(MAP_B, 1));
    assert_eq!(answers(&mut run, &[20, 22]), [3, 3]);
}

/// A package for who is already near its goal: a hidden copy beside the goal
/// is no answer, neither for the way nor for its end.
#[test]
fn a_hidden_copy_is_not_near_its_own_goal() {
    const P_NEAR: u32 = 0x135;
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| {
        changed_town(|s, _| {
            call_scripts(s);
            s.names.push(SourceName {
                form: key(P_NEAR),
                sig: "PACK".to_owned(),
                editor_id: "PrNearPackage".to_owned(),
            });
            s.names.sort();
            let mut near = travel("PrNearPackage", R_SPOT, None);
            near.conditions =
                vec![SourceCondition::literal(1, "<", 50_000.0).with_form(key(R_SPOT))];
            s.packages.insert(key(P_NEAR), near);
            let doc = s.actors.get_mut(&key(DOC)).unwrap();
            doc.packages.insert(0, key(P_NEAR));
            s.scripts.get_mut(&key(DOC_SCRIPT)).unwrap().body = body(
                "scn PrDocScript\nbegin OnPackageDone PrNearPackage\n\
                 set PrQuest.Seen to 7\nend\n",
            );
        })
    });
    let seen = quest_var(SEEN);
    // At night she is at home on A. Her copy waits hidden on B, near the spot.
    let mut run = Run::in_town(town, INSTANCES, 2);
    run.enter(MAP_B);
    for _ in 0..5 {
        run.world.game_time += 60;
        run.tick(DOC, MAP_B);
    }
    assert!(run.hidden(MAP_B, 1), "she stays at home");
    assert_eq!(run.global(&seen), 0, "and has arrived nowhere");
    run.enter(MAP_A);
    assert!(!run.hidden(MAP_A, 1));
    // By day she is on B herself, and goes on to the spot.
    let mut run = Run::in_town(town, INSTANCES, 9);
    run.enter(MAP_B);
    assert!(!run.hidden(MAP_B, 1));
    for _ in 0..5 {
        run.world.game_time += 60;
        run.tick(DOC, MAP_B);
    }
    assert!(!run.hidden(MAP_B, 1));
    let goal = SPOT_HEX as i32;
    assert!(run.moves().contains(&goal) || run.obj(MAP_B, 1).hex == goal);
}

const CELL_B: u32 = 0x140;
const HOUSE: u32 = 0x143;

/// A package to `near`, for who is (1) or is not (0) in `cell`.
fn if_in_cell(near: u32, cell: u32, is: f64) -> SourcePackage {
    let mut package = travel("PrCellPackage", near, None);
    package.conditions = vec![SourceCondition::literal(67, "==", is).with_form(key(cell))];
    package
}

/// The town with its cells named, where these packages come first in the
/// doctor's day. Maps B and C are the hall and a room of one house.
fn town_with_cells(first: Vec<SourcePackage>) -> Town {
    let (mut s, mut slice) = town_source(true);
    call_scripts(&mut s);
    // A copy of the doctor in the room too, as the map stage makes for a goal.
    let mut in_room = copy(MAP_C, R_DOC, DOC, YARD_HEX, 9);
    let hers = |o: &&PlacedObject| o.reference == Some(key(R_DOC));
    let objects = &mut slice.placement.objects;
    in_room.group = objects.iter().find(hers).expect("her").group.clone();
    objects.push(in_room);
    for (form, name) in [(CELL_B, "PrHouseHall"), (HOUSE, "PrHouse")] {
        s.names.push(SourceName {
            form: key(form),
            sig: "CELL".to_owned(),
            editor_id: name.to_owned(),
        });
    }
    for (n, package) in first.into_iter().enumerate() {
        let form = key(0x150 + n as u32);
        s.names.push(SourceName {
            form: form.clone(),
            sig: "PACK".to_owned(),
            editor_id: format!("PrFirstPackage{n}"),
        });
        s.packages.insert(form.clone(), package);
        s.actors
            .get_mut(&key(DOC))
            .unwrap()
            .packages
            .insert(n, form);
    }
    s.names.sort();
    let module = transpile::build_module(&s, &slice, &SimConfig::default()).expect("builds");
    let mut facts = LowerFacts::of_slice(&slice);
    for (map, cell, name) in [
        (MAP_A, 0x141, "PrHome"),
        (MAP_B, CELL_B, "PrHouseHall"),
        (MAP_C, 0x142, "PrHouseRoom"),
    ] {
        facts.map_cells.insert(map.to_owned(), [key(cell)].into());
        let fact = transpile::lowered::CellFact {
            editor_id: Some(name.to_owned()),
            interior: true,
            ..Default::default()
        };
        facts.cells.insert(key(cell), fact);
    }
    let whole = transpile::lowered::CellFact {
        editor_id: Some("PrHouse".to_owned()),
        interior: true,
        ..Default::default()
    };
    facts.cells.insert(key(HOUSE), whole);
    let config = SimConfig::default();
    let out = transpile::lower_layer(&module, &facts, &BaseFiles::default(), &config);
    let out = out.expect("lowers");
    for (path, bytes) in &out.lowered.files {
        if path.ends_with(".int") {
            assert_program_ok(path, bytes);
        }
    }
    Town { module, facts, out }
}

/// Whoever walks into a house is in it at the hall: a package for who is not
/// in the house is over there, and the next one says where they stay
/// (contracts 14.181).
#[test]
fn who_walks_into_a_house_is_met_where_the_next_package_says() {
    static HALL: OnceLock<Town> = OnceLock::new();
    static HOME: OnceLock<Town> = OnceLock::new();
    let met = |town: &'static Town, hour: i32, wanted: bool| {
        let mut run = Run::in_town(town, INSTANCES, hour);
        run.enter(MAP_B);
        assert_eq!(!run.hidden(MAP_B, 1), wanted, "in the hall at {hour}");
        for _ in 0..4 {
            run.world.game_time += 310;
            run.tick(DOC, MAP_B);
            assert_eq!(!run.hidden(MAP_B, 1), wanted, "and still at {hour}");
        }
    };
    // For a room of the house, and stopped in the hall on the way. Until noon
    // something else keeps her at home.
    let town = HALL.get_or_init(|| {
        town_with_cells(vec![
            if_in_cell(R_SPOT, CELL_B, 1.0),
            travel("PrKeptPackage", R_BED, Some(2)),
            if_in_cell(R_YARD, HOUSE, 0.0),
        ])
    });
    for (hour, wanted) in [(3, false), (13, true), (22, true)] {
        met(town, hour, wanted);
    }
    // For the hall, but nothing holds her there: she is back at home.
    let town = HOME.get_or_init(|| town_with_cells(vec![if_in_cell(R_SPOT, HOUSE, 0.0)]));
    met(town, 22, false);
}

/// A package for who is in a cell, or is not: the hidden copy that waits in
/// the cell does not put its own actor there (contracts 14.181).
#[test]
fn a_hidden_copy_does_not_put_its_own_actor_into_the_cell() {
    static IN: OnceLock<Town> = OnceLock::new();
    static OUT: OnceLock<Town> = OnceLock::new();
    let town = IN.get_or_init(|| town_with_cells(vec![if_in_cell(R_SPOT, CELL_B, 1.0)]));
    let goal = SPOT_HEX as i32;
    let evening = |run: &mut Run| {
        for _ in 0..5 {
            run.world.game_time += 60;
            run.tick(DOC, MAP_B);
        }
    };
    // At night she is at home on A: the package for who is on B is not hers.
    let mut run = Run::in_town(town, INSTANCES, 2);
    run.enter(MAP_B);
    evening(&mut run);
    assert!(run.hidden(MAP_B, 1), "she stays at home");
    run.enter(MAP_A);
    assert!(!run.hidden(MAP_A, 1));
    // By day her own package brings her to B, and there she goes on to the spot.
    let mut run = Run::in_town(town, INSTANCES, 9);
    run.enter(MAP_B);
    evening(&mut run);
    assert!(!run.hidden(MAP_B, 1));
    assert!(run.moves().contains(&goal) || run.obj(MAP_B, 1).hex == goal);
    // Once there she stays into the night, as one who is in the cell.
    run.world.game_time = 26 * HOUR;
    evening(&mut run);
    assert!(!run.hidden(MAP_B, 1), "the package is still hers");

    // A script moves her to B at night: it is she who stands there.
    let mut run = Run::in_town(town, INSTANCES, 2);
    run.set_global(
        &presence_global(&key(R_DOC)),
        at::pack(2, SPOT_HEX - 1_000, 0),
    );
    run.enter(MAP_B);
    evening(&mut run);
    assert!(!run.hidden(MAP_B, 1), "moved there");
    assert!(run.moves().contains(&goal) || run.obj(MAP_B, 1).hex == goal);

    // For who is not on B, and then for who is: at night the first leads her
    // there, and the second keeps her.
    let town = OUT.get_or_init(|| {
        town_with_cells(vec![
            if_in_cell(R_SPOT, CELL_B, 0.0),
            if_in_cell(R_SPOT, CELL_B, 1.0),
        ])
    });
    let mut run = Run::in_town(town, INSTANCES, 2);
    run.enter(MAP_B);
    assert!(!run.hidden(MAP_B, 1), "she comes");
    evening(&mut run);
    assert!(!run.hidden(MAP_B, 1), "and stays");
}

#[test]
fn who_is_in_the_party_runs_the_script_on_any_map() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| follow_town_with(PLAYER_REF, call_scripts));
    let called = quest_var(CALLED);
    let mut run = Run::in_town(town, FOLLOWERS, 9);
    // On a map with no copy of him, never yet shown by a presence rule.
    run.world.map_index = 99;
    run.set_global(&called, 1);
    run.world.game_time += 20;
    run.critter_id(FARMER, MAP_A, 2, "critter_p_proc");
    assert_eq!(run.global(&called), 1, "not in the party");
    run.world.party = vec![object(MAP_A, 2)];
    run.world.game_time += 20;
    run.critter_id(FARMER, MAP_A, 2, "critter_p_proc");
    assert_eq!(run.global(&called), -1, "in the party");
    // The copy on the map they come to stays out of it.
    run.enter(MAP_B);
    run.set_global(&called, 1);
    run.world.game_time += 20;
    run.ticks_of(FARMER, MAP_B, 7, 2);
    assert!(run.hidden(MAP_B, 7));
    assert_eq!(run.global(&called), 1);
}

/// The doortown where the doctor links to the farmer, the farmer to the
/// nomad, and the nomad stands on A too, switched off in the data; her
/// death runs `code`.
fn chain_town(code: &str) -> Town {
    changed_town(|s, slice| chain_of(s, slice, code))
}

fn chain_of(s: &mut SimSource, slice: &mut SimSlice, code: &str) {
    {
        s.refs.get_mut(&key(R_DOC)).unwrap().linked_ref = Some(key(R_FARMER));
        s.refs.get_mut(&key(R_FARMER)).unwrap().linked_ref = Some(key(R_NOMAD));
        s.refs.get_mut(&key(R_NOMAD)).unwrap().initially_disabled = true;
        let script = s.scripts.get_mut(&key(DOC_SCRIPT)).unwrap();
        script.body = body(&format!(
            "scn PrDocScript\nref Next\nref Last\nbegin OnLoad\nif GetStage PrQuest >= 100\n\
             endif\nend\nbegin OnDeath\n{code}\nend\n"
        ));
        script.body.vars = [(1, "Next"), (2, "Last")]
            .map(|(index, name)| DeclaredVar {
                index,
                name: name.to_owned(),
                flags: 1,
            })
            .to_vec();
        // Both stay on A: no package, no copy.
        for person in [FARMER, NOMAD] {
            s.actors.get_mut(&key(person)).unwrap().packages.clear();
            let base = Some(key(person));
            slice
                .placement
                .objects
                .retain(|o| !(o.presence && o.base == base));
        }
        let mut nomad = placed(MAP_A, R_NOMAD, NOMAD, 10_120, Some(4));
        nomad.hidden = true;
        slice.placement.objects.push(nomad);
    }
}

const CHAIN_INSTANCES: &[(u32, &str, u32)] =
    &[(DOC, MAP_A, 1), (FARMER, MAP_A, 2), (NOMAD, MAP_A, 4)];

#[test]
fn a_link_of_a_link_held_in_a_variable_is_switched_on() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| {
        chain_town(
            "set Next to GetLinkedRef\nset Last to Next.GetLinkedRef\n\
             if Last.GetDisabled == 1\nLast.Enable\nendif",
        )
    });
    // The nomad is switched on through a variable only: it still has a
    // group of its own, off as the data says.
    let nomad = SimId::of(SimKind::Group, &key(R_NOMAD));
    assert!(!town.module.groups[&nomad].initially_enabled);
    // Nothing switches the farmer, so he needs no program.
    let instances = [CHAIN_INSTANCES[0], CHAIN_INSTANCES[2]];
    let mut run = Run::in_town(town, &instances, 8);
    run.enter(MAP_A);
    assert!(run.hidden(MAP_A, 4));
    run.critter(DOC, MAP_A, "destroy_p_proc");
    assert!(!run.hidden(MAP_A, 4), "shown at once");
    assert_eq!(run.global(&nomad), 1);
    assert!(!run.hidden(MAP_A, 2), "the link between is left alone");
    // It lasts: entered again, he is still there.
    run.enter(MAP_A);
    assert!(!run.hidden(MAP_A, 4));
}

#[test]
fn a_variable_that_goes_down_a_chain_is_each_link_in_turn() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| {
        chain_town(
            "if Next == 0\nset Next to GetLinkedRef\nNext.Disable\nelse\n\
             set Next to Next.GetLinkedRef\nNext.Enable\nendif",
        )
    });
    let mut run = Run::in_town(town, CHAIN_INSTANCES, 8);
    run.enter(MAP_A);
    assert!(!run.hidden(MAP_A, 2) && run.hidden(MAP_A, 4));
    run.critter(DOC, MAP_A, "destroy_p_proc");
    assert!(run.hidden(MAP_A, 2), "the first link");
    assert!(run.hidden(MAP_A, 4));
    run.critter(DOC, MAP_A, "destroy_p_proc");
    assert!(run.hidden(MAP_A, 2));
    assert!(!run.hidden(MAP_A, 4), "the second");
    // The chain ends: a third time nobody is switched.
    run.critter(DOC, MAP_A, "destroy_p_proc");
    assert!(run.hidden(MAP_A, 2) && !run.hidden(MAP_A, 4));
}

const R_POINT: u32 = 0x208;

#[test]
fn a_marker_at_the_end_of_a_chain_switches_its_children() {
    // The farmer links to a marker that starts off; the nomad is its child.
    let town: &'static Town = Box::leak(Box::new(changed_town(|s, slice| {
        chain_of(
            s,
            slice,
            "set Next to GetLinkedRef\nset Last to Next.GetLinkedRef\nLast.Enable",
        );
        s.names.push(SourceName {
            form: key(R_POINT),
            sig: "REFR".to_owned(),
            editor_id: "PrPoint".to_owned(),
        });
        s.names.sort();
        let mut point = s.refs[&key(R_LAB)].clone();
        point.initially_disabled = true;
        s.refs.insert(key(R_POINT), point);
        s.ref_bases.insert(key(R_POINT), key(MARKER));
        s.refs.get_mut(&key(R_FARMER)).unwrap().linked_ref = Some(key(R_POINT));
        let nomad = s.refs.get_mut(&key(R_NOMAD)).unwrap();
        nomad.initially_disabled = false;
        nomad.enable_parent = Some((key(R_POINT), false));
        let group = PlacedGroup {
            root: key(R_POINT),
            opposite: false,
            initially_enabled: false,
        };
        for o in &mut slice.placement.objects {
            if o.reference == Some(key(R_NOMAD)) {
                o.group = Some(group.clone());
            }
        }
        slice
            .placement
            .objects
            .push(placed(MAP_A, R_POINT, MARKER, 10_400, None));
    })));
    // It has a number, and no object goes by it.
    assert!(town.module.refs.contains_key(&key(R_POINT)));
    assert!(!town.module.refs.contains_key(&key(R_LAB)), "never held");
    let mut run = Run::in_town(town, &[CHAIN_INSTANCES[0], CHAIN_INSTANCES[2]], 8);
    run.enter(MAP_A);
    assert!(run.hidden(MAP_A, 4));
    run.critter(DOC, MAP_A, "destroy_p_proc");
    assert_eq!(run.global(&SimId::of(SimKind::Group, &key(R_POINT))), 1);
    run.enter(MAP_A);
    assert!(!run.hidden(MAP_A, 4));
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
    // The guard's copy on C of a reference in no group: its reference is
    // at home on A, so it stays hidden and its force-greet opens no talk;
    // the reference's own instance on A greets.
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
    // Whether the instance greets, with stage 20's move of the A reference
    // to B made first or not.
    let greets = |moved: bool, gate_a: i32, gate_c: i32, (map, id): (&'static str, u32)| {
        let mut run = Run::in_town(town, GREET_INSTANCES, 10);
        run.set_global(&gate_global(R_GATE_A), gate_a);
        run.set_global(&gate_global(R_GATE_C), gate_c);
        if moved {
            run.stage(20);
        }
        run.enter(map);
        run.world.objs_distance = Some(1);
        run.ticks_of(GUARD, map, id, 6);
        !run.dialogue_requests().is_empty()
    };
    // Gate A closed, gate C open: the A reference stays out of the way, the
    // C reference greets on C.
    assert!(!greets(false, 0, 1, GUARD_A), "its gate is closed");
    assert!(greets(false, 0, 1, GUARD_C), "its gate is open");
    assert!(greets(false, 1, 0, GUARD_A));
    assert!(!greets(false, 1, 0, GUARD_C));
    // Their copies on B: no package leads there, so both are at home.
    for gates in [(0, 1), (1, 0), (1, 1)] {
        assert!(!greets(false, gates.0, gates.1, GUARD_COPY_A));
        assert!(!greets(false, gates.0, gates.1, GUARD_COPY_C));
    }
    // The A reference moved to B: its copy there greets by the A gate, not
    // the C one, and its original no longer does.
    assert!(greets(true, 1, 0, GUARD_COPY_A));
    assert!(!greets(true, 1, 1, GUARD_A));
    assert!(!greets(true, 1, 1, GUARD_COPY_C));
    assert!(greets(true, 1, 1, GUARD_C));
}

/// Which of the guard's six instances are hidden, each judged after the
/// player entered its map: the A original and copy, the C original and
/// copy, the third reference's original and copy.
fn guards_hidden(run: &mut Run) -> [bool; 6] {
    [
        GUARD_A,
        GUARD_COPY_A,
        GUARD_C,
        GUARD_COPY_C,
        GUARD_X,
        GUARD_COPY_X,
    ]
    .map(|(map, id)| {
        run.enter(map);
        run.ticks_of(GUARD, map, id, 2);
        run.hidden(map, id)
    })
}

#[test]
fn a_move_of_one_reference_leaves_the_others_of_its_base_where_they_are() {
    let town = greet_town();
    let m = &town.module;
    // Only the moved reference has a presence move, each one with copies
    // its own rows and dead global.
    let moves: Vec<bool> = [R_GUARD_A, R_GUARD_C, R_GUARD_X]
        .iter()
        .map(|r| m.globals.contains_key(&presence_global(&key(*r))))
        .collect();
    assert_eq!(moves, [true, false, false]);
    let run_of = &m.runs[&key(GUARD)];
    assert!(run_of.presence.is_empty() && run_of.idle.is_empty());
    let maps: Vec<(&FormKey, Vec<&str>)> = run_of
        .references
        .iter()
        .map(|r| {
            (
                &r.reference,
                r.presence.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        maps,
        [
            (&key(R_GUARD_A), vec![MAP_A, MAP_B]),
            (&key(R_GUARD_C), vec![MAP_B, MAP_C]),
            (&key(R_GUARD_X), vec![MAP_A, MAP_C]),
        ]
    );
    // Everyone at home, each copy hidden.
    let mut run = Run::in_town(town, GREET_INSTANCES, 10);
    let home = [false, true, false, true, false, true];
    assert_eq!(guards_hidden(&mut run), home);
    // The script moves the A reference while the player is on A: it hides
    // there, the third one beside it stays.
    run.enter(MAP_A);
    run.stage(20);
    assert_eq!(
        run.global(&presence_global(&key(R_GUARD_A))),
        at::pack(2, SPOT_HEX, 0)
    );
    assert!(run.hidden(GUARD_A.0, GUARD_A.1));
    assert!(!run.hidden(GUARD_X.0, GUARD_X.1));
    assert_eq!(
        guards_hidden(&mut run),
        [true, false, false, true, false, true]
    );
    assert_eq!(run.obj(GUARD_COPY_A.0, GUARD_COPY_A.1).hex, SPOT_HEX as i32);
    // Its copy on B is the reference for other programs there.
    let copy = object(GUARD_COPY_A.0, GUARD_COPY_A.1) as i32;
    run.enter(MAP_B);
    assert!(run.world.exports.values().any(|v| *v == copy));
    // Killed there, it alone is dead.
    run.world.map_index = number(MAP_B) as i32;
    run.critter_id(GUARD, MAP_B, GUARD_COPY_A.1, "destroy_p_proc");
    let dead = |r: u32| SimId::new(SimKind::Ref, key(r), actor_sub::DEAD);
    assert_eq!(run.global(&dead(R_GUARD_A)), 1);
    assert_eq!(run.global(&dead(R_GUARD_C)), 0);
    assert_eq!(run.global(&dead(R_GUARD_X)), 0);
}

#[test]
fn an_instance_that_moves_itself_moves_its_own_reference() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN
        .get_or_init(|| guard_town(Some("scn PrGuardScript\nbegin OnHit\nMoveTo PrSpot\nend\n")));
    for (path, bytes) in &town.out.lowered.files {
        if path.ends_with(".int") {
            assert_program_ok(path, bytes);
        }
    }
    let at_of = |run: &Run, r: u32| {
        let id = presence_global(&key(r));
        town.module
            .globals
            .contains_key(&id)
            .then(|| run.global(&id))
    };
    let mut run = Run::in_town(town, GREET_INSTANCES, 10);
    run.enter(MAP_C);
    // The C reference and a copy of the third stand on C: the one hit goes.
    run.critter_id(GUARD, MAP_C, GUARD_C.1, "damage_p_proc");
    assert_eq!(at_of(&run, R_GUARD_C), Some(at::pack(2, SPOT_HEX, 0)));
    assert_eq!(at_of(&run, R_GUARD_A), Some(0));
    assert_eq!(at_of(&run, R_GUARD_X), None, "it has no copy on B");
    assert_eq!(
        guards_hidden(&mut run),
        [false, true, true, false, false, true]
    );
    // The third has no copy on the spot's map: it stays.
    run.enter(MAP_A);
    run.critter_id(GUARD, MAP_A, GUARD_X.1, "damage_p_proc");
    assert!(!run.hidden(GUARD_X.0, GUARD_X.1));
}

#[test]
fn a_script_package_of_one_reference_moves_that_one_only() {
    let town = greet_town();
    let mut run = Run::in_town(town, GREET_INSTANCES, 10);
    run.enter(MAP_A);
    run.stage(30);
    // The C reference is in the lab on B, by its copy; the others are home.
    assert_eq!(
        guards_hidden(&mut run),
        [false, true, true, false, false, true]
    );
    assert_eq!(run.obj(GUARD_COPY_C.0, GUARD_COPY_C.1).hex, LAB_HEX as i32);
    // Its gate closed, no instance of it shows.
    run.set_global(&gate_global(R_GATE_C), 0);
    assert_eq!(
        guards_hidden(&mut run),
        [false, true, true, true, false, true]
    );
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
    // Nor is she at home, however long the player looks for her there, and
    // she is still there when he returns.
    run.enter(MAP_A);
    assert!(run.hidden(MAP_A, 1));
    run.ticks_of(DOC, MAP_A, 1, 3);
    assert!(run.hidden(MAP_A, 1));
    run.enter(MAP_B);
    assert!(!run.hidden(MAP_B, 1));
    run.ticks_of(DOC, MAP_B, 1, 3);
    assert!(!run.hidden(MAP_B, 1));
}

/// A guard package (type 14) without a place, whose target is `whom`; with
/// `near`, one with a place.
fn guard_package(editor_id: &str, whom: u32, near: Option<u32>) -> SourcePackage {
    let mut package = travel(editor_id, near.unwrap_or(whom), None);
    package.package_type = 14;
    if near.is_none() {
        package.location = None;
    }
    package.target = Some(SourceTarget {
        target_type: 0,
        form: Some(key(whom)),
        value: 0,
        count: 256,
    });
    package
}

/// The doortown where the doctor, off duty, guards herself; `near`: by her
/// bed, else with no place named.
fn guarding_town(near: Option<u32>) -> &'static Town {
    static TOWNS: [OnceLock<Town>; 2] = [OnceLock::new(), OnceLock::new()];
    TOWNS[usize::from(near.is_some())].get_or_init(|| {
        changed_town(|s, _| {
            s.packages
                .insert(key(P_BED), guard_package("PrBedPackage", R_DOC, near));
        })
    })
}

/// Who guards himself and names no place stays on the map and the hex he is
/// on when the package begins (contracts 14.84).
#[test]
fn who_guards_himself_stays_where_he_is() {
    let town = guarding_town(None);
    let slot = &town.module.runs[&key(DOC)].slots[1];
    assert_eq!(slot.fallback, None);
    assert!(slot.places.iter().all(|p| p.anchor == Anchor::Current));
    // Her day at the lab on B, away from where she was placed (A).
    let mut run = Run::in_town(town, INSTANCES, 10);
    run.enter(MAP_B);
    run.tick(DOC, MAP_B);
    run.obj_mut(MAP_B, 1).hex = LAB_HEX as i32 + 2;
    run.world.game_time = 20 * HOUR;
    let walked = run.moves().len();
    run.ticks_of(DOC, MAP_B, 1, 5);
    let stands = |run: &Run| {
        !run.hidden(MAP_B, 1)
            && run.hidden(MAP_A, 1)
            && run.obj(MAP_B, 1).hex == LAB_HEX as i32 + 2
            && run.moves().len() == walked
    };
    // The player goes to her home and comes back, first to a map in
    // memory, then to one from a saved game.
    for restoring in [false, true] {
        run.enter(MAP_A);
        run.ticks_of(DOC, MAP_A, 1, 3);
        assert!(run.hidden(MAP_A, 1), "she is not at home");
        run.world.restoring = restoring;
        run.enter(MAP_B);
        run.world.restoring = false;
        run.update(MAP_B);
        run.ticks_of(DOC, MAP_B, 1, 5);
        assert!(stands(&run), "restoring {restoring}");
    }
}

#[test]
fn who_guards_himself_at_a_place_goes_there() {
    let town = guarding_town(Some(R_BED));
    let mut run = Run::in_town(town, INSTANCES, 10);
    run.enter(MAP_B);
    run.tick(DOC, MAP_B);
    assert!(!run.hidden(MAP_B, 1));
    run.world.game_time = 20 * HOUR;
    run.enter(MAP_A);
    run.tick(DOC, MAP_A);
    assert!(!run.hidden(MAP_A, 1), "her bed is on A");
    run.enter(MAP_B);
    assert!(run.hidden(MAP_B, 1));
}

/// Of several people of one base the one who is named guards himself; the
/// package means another person for the others.
#[test]
fn a_namesake_does_not_guard_himself() {
    let town = guard_town_with(None, |s| {
        s.packages.insert(
            key(P_GREET),
            guard_package("PrGreetPackage", R_GUARD_C, None),
        );
    });
    let slot = &town.module.runs[&key(GUARD)].slots[0];
    assert_eq!(slot.fallback, None);
    assert_eq!(slot.guards, Some(256), "the others stay with the one named");
    assert_eq!(slot.target, Some(RunTarget::Ref(key(R_GUARD_C))));
    let [own] = &slot.own[..] else {
        panic!("one of them for himself: {:?}", slot.own);
    };
    assert_eq!(
        (&own.references[..], &own.target),
        (&[key(R_GUARD_C)][..], &None)
    );
    assert!(own.places.iter().all(|p| p.anchor == Anchor::Current));
    assert!(!own.places.is_empty());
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

/// Who follows the player keeps up with him: over the stairs of a map, and
/// at his side on the map he enters. One left behind by a full landing tries
/// again.
#[test]
fn who_follows_the_player_takes_the_stairs_and_the_door_with_him() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| follow_town(PLAYER_REF));
    let mut run = Run::in_town(town, FOLLOWERS, 9);
    let player = |run: &mut Run, hex: i32, elevation: i32| {
        let dude = run.world.objects.entry(support::DUDE).or_default();
        (dude.hex, dude.elevation) = (hex, elevation);
    };
    let at = |run: &Run, map: &str, id: u32| {
        let o = run.obj(map, id);
        (o.hex, o.elevation)
    };
    // The door: beside him, not where the copy was placed.
    player(&mut run, 15_050, 0);
    run.enter(MAP_B);
    run.ticks_of(FARMER, MAP_B, 7, 1);
    assert!(!run.hidden(MAP_B, 7));
    assert_eq!(at(&run, MAP_B, 7), (15_051, 0));
    // Back on a map he was left on, he is beside the player again.
    player(&mut run, 22_080, 0);
    run.enter(MAP_B);
    assert_eq!(at(&run, MAP_B, 7), (22_081, 0));
    // The stairs, with no room at their top at first.
    player(&mut run, 9_060, 1);
    run.world.crowded = true;
    run.ticks_of(FARMER, MAP_B, 7, 1);
    assert_eq!(at(&run, MAP_B, 7), (22_081, 0), "he waits below");
    run.world.crowded = false;
    run.ticks_of(FARMER, MAP_B, 7, 1);
    assert_eq!(at(&run, MAP_B, 7), (9_061, 1));
    // On one floor he walks.
    player(&mut run, 9_080, 1);
    run.world.transcript.clear();
    run.ticks_of(FARMER, MAP_B, 7, 1);
    assert_eq!(at(&run, MAP_B, 7).1, 1);
    assert_eq!(run.moves(), [9_080]);
}

/// [`bound_town`], where the doctor has one package of his own: bound to
/// `to` in the same way, from morning to evening or the whole day.
fn bound_pair(package_type: u8, whom: u32, to: u32) -> Town {
    bound_town(package_type, whom, 0, None, |s| {
        let mut bound = travel("PrBoundPackage", R_YARD, None);
        (bound.package_type, bound.location) = (package_type, None);
        bound.target = Some(SourceTarget {
            target_type: 0,
            form: Some(key(to)),
            value: 0,
            count: 0,
        });
        s.packages.insert(key(0x150), bound);
        s.actors.get_mut(&key(DOC)).unwrap().packages = vec![key(0x150)];
    })
}

fn stand(run: &mut Run, map: &str, id: u32, hex: i32, elevation: i32) {
    let o = run.obj_mut(map, id);
    (o.hex, o.elevation, o.hidden) = (hex, elevation, false);
}

fn stands(run: &Run, map: &str, id: u32) -> (i32, i32) {
    let o = run.obj(map, id);
    (o.hex, o.elevation)
}

/// Contracts 14.211: who follows another person takes the stairs too, once
/// that one stands on another storey; not to a dead or unseen one.
#[test]
fn who_follows_another_person_takes_the_stairs_too() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| follow_town(R_DOC));
    let ready = || {
        let mut run = Run::in_town(town, FOLLOWERS, 9);
        run.enter(MAP_B);
        run.ticks_of(FARMER, MAP_B, 7, 1);
        assert!(!run.hidden(MAP_B, 7) && !run.hidden(MAP_B, 1));
        stand(&mut run, MAP_B, 7, 22_080, 0);
        run.world.transcript.clear();
        run
    };
    // On one storey he walks, however far it is.
    let mut run = ready();
    stand(&mut run, MAP_B, 1, 9_060, 0);
    run.ticks_of(FARMER, MAP_B, 7, 1);
    assert_eq!(stands(&run, MAP_B, 7), (22_080, 0));
    assert_eq!(run.moves(), [9_060]);
    // Upstairs, with no room there at first.
    let mut run = ready();
    stand(&mut run, MAP_B, 1, 9_060, 1);
    run.world.crowded = true;
    run.ticks_of(FARMER, MAP_B, 7, 1);
    assert_eq!(stands(&run, MAP_B, 7), (22_080, 0), "he waits below");
    run.world.crowded = false;
    run.ticks_of(FARMER, MAP_B, 7, 1);
    assert_eq!(stands(&run, MAP_B, 7), (9_061, 1));
    assert!(run.moves().is_empty());
    // To a dead one, and to one who is not shown, he does not go.
    for dead in [true, false] {
        let mut run = ready();
        stand(&mut run, MAP_B, 1, 9_060, 1);
        let doc = run.obj_mut(MAP_B, 1);
        (doc.dead, doc.hidden) = (dead, !dead);
        run.ticks_of(FARMER, MAP_B, 7, 2);
        assert_eq!(stands(&run, MAP_B, 7), (22_080, 0), "dead: {dead}");
        assert!(run.moves().is_empty(), "nor under the other's hex");
    }
}

/// Who follows the player has a place beside him on every map he is a copy
/// on, and each gives its room back: one on many maps keeps a program.
#[test]
fn a_follower_on_many_maps_needs_no_more_room() {
    let held = |many: u32| {
        let town = changed_town(|s, slice| {
            let mut follow = travel("PrYardPackage", R_YARD, None);
            (follow.package_type, follow.location) = (1, None);
            follow.target = Some(SourceTarget {
                target_type: 0,
                form: Some(key(PLAYER_REF)),
                value: 0,
                count: 0,
            });
            s.packages.insert(key(P_YARD), follow);
            let mut objects = slice.placement.objects.clone();
            for n in 0..many {
                let mut there = copy(MAP_B, R_FARMER, FARMER, FARMER_ON_B, 7);
                (there.map, there.map_number) = (format!("tprx{n}"), 10 + n);
                objects.push(there);
            }
            slice.placement = Placement::new(objects);
        });
        assert_eq!(town.out.plan.fallbacks, [], "on {many} more maps");
        program_of(&town, FARMER).size.held
    };
    assert_eq!(held(40), held(2), "on 40 more maps and on 2");
}

/// Nobody is put on an exit: the hero could not leave by a taken one.
#[test]
fn who_takes_the_stairs_stops_on_no_exit() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| follow_town(R_DOC));
    let mut run = Run::in_town(town, FOLLOWERS, 9);
    run.enter(MAP_B);
    run.ticks_of(FARMER, MAP_B, 7, 1);
    stand(&mut run, MAP_B, 7, 22_080, 0);
    stand(&mut run, MAP_B, 1, 9_060, 1);
    // Where the first attempt puts him there is an exit.
    let grid = run.world.objects.entry(9_999).or_default();
    (grid.pid, grid.hex, grid.elevation) = (0x0500_0010, 9_061, 1);
    run.ticks_of(FARMER, MAP_B, 7, 1);
    let (hex, elevation) = stands(&run, MAP_B, 7);
    assert_eq!(elevation, 1);
    assert_ne!(hex, 9_061);
    let far = vault_formats::geometry::HexGrid::lattice_distance(hex, 9_060);
    assert!(far.is_ok_and(|far| far <= 2), "beside her: {hex}");
}

/// A follows B, who follows the player: all three end on one storey,
/// whoever's turn comes first, and stay there.
#[test]
fn a_chain_of_followers_settles_on_the_players_storey() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| bound_pair(1, R_DOC, PLAYER_REF));
    for order in [[(FARMER, 7), (DOC, 1)], [(DOC, 1), (FARMER, 7)]] {
        let mut run = Run::in_town(town, FOLLOWERS, 9);
        run.enter(MAP_B);
        for (who, id) in order {
            run.ticks_of(who, MAP_B, id, 1);
        }
        stand(&mut run, MAP_B, 1, 22_080, 0);
        stand(&mut run, MAP_B, 7, 22_082, 0);
        let dude = run.world.objects.entry(support::DUDE).or_default();
        (dude.hex, dude.elevation) = (9_060, 1);
        let mut seen = Vec::new();
        for _ in 0..4 {
            for (who, id) in order {
                run.ticks_of(who, MAP_B, id, 1);
            }
            seen.push((stands(&run, MAP_B, 1), stands(&run, MAP_B, 7)));
        }
        let end = ((9_061, 1), (9_062, 1));
        assert_eq!(seen[1..], [end; 3], "after two turns at most: {seen:?}");
    }
}

/// Two who guard each other meet on one storey and do not change places
/// from then on.
#[test]
fn a_pair_guarding_each_other_does_not_swap_storeys() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| bound_pair(14, R_DOC, R_FARMER));
    for order in [[(FARMER, 2), (DOC, 1)], [(DOC, 1), (FARMER, 2)]] {
        let mut run = Run::in_town(town, FOLLOWERS, 9);
        run.enter(MAP_A);
        stand(&mut run, MAP_A, 1, 9_060, 1);
        stand(&mut run, MAP_A, 2, 22_080, 0);
        let mut seen = Vec::new();
        for _ in 0..4 {
            for (who, id) in order {
                run.ticks_of(who, MAP_A, id, 1);
            }
            seen.push((stands(&run, MAP_A, 1), stands(&run, MAP_A, 2)));
        }
        let end = match order[0].0 {
            FARMER => ((9_060, 1), (9_061, 1)),
            _ => ((22_081, 0), (22_080, 0)),
        };
        assert_eq!(seen, [end; 4]);
    }
}

/// The town of [`follow_town`], where the farmer guards `whom` within
/// `units`, by day.
fn keeper_town(whom: u32, units: i32) -> Town {
    bound_town(14, whom, units, Some(8), |_| {})
}

/// Who guards the player stays within the package's distance of him, is on
/// his side while he does, and goes through no door with him.
#[test]
fn who_guards_the_player_stays_near_and_on_his_side() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| keeper_town(PLAYER_REF, 700));
    let mut run = Run::in_town(town, FOLLOWERS, 9);
    run.enter(MAP_A);
    let dude = run.world.objects.entry(support::DUDE).or_default();
    (dude.hex, dude.elevation) = (15_050, 0);
    // Ten hexes at 70 units are near enough, eleven are not.
    run.world.objs_distance = Some(10);
    run.ticks_of(FARMER, MAP_A, 2, 2);
    assert!(run.moves().is_empty());
    run.world.objs_distance = Some(11);
    run.ticks_of(FARMER, MAP_A, 2, 1);
    assert_eq!(run.moves(), [15_050]);
    let me = object(MAP_A, 2);
    assert_eq!(run.world.teams.get(&me), Some(&0), "the player's team");
    // By night he does not guard, and has his own team again.
    let day = run.world.game_time;
    run.world.game_time += 11 * 36_000;
    run.ticks_of(FARMER, MAP_A, 2, 2);
    assert_eq!(run.world.teams.get(&me), Some(&99), "his own team");
    run.world.game_time = day + 24 * 36_000;
    run.ticks_of(FARMER, MAP_A, 2, 2);
    assert_eq!(run.world.teams.get(&me), Some(&0));
    // On the maps beyond the doors he is not.
    for (map, id) in [(MAP_B, 7), (MAP_C, 1)] {
        run.enter(map);
        run.ticks_of(FARMER, map, id, 2);
        assert!(run.hidden(map, id), "with the player on {map}");
    }
}

/// Who guards another person has that one's team; a thing is a place.
#[test]
fn who_guards_a_person_is_on_that_ones_side_and_a_thing_is_a_place() {
    static DOC_TOWN: OnceLock<Town> = OnceLock::new();
    static YARD_TOWN: OnceLock<Town> = OnceLock::new();
    let town = DOC_TOWN.get_or_init(|| keeper_town(R_DOC, 0));
    let mut run = Run::in_town(town, FOLLOWERS, 9);
    run.enter(MAP_A);
    run.world.teams.insert(object(MAP_A, 1), 42);
    run.world.objs_distance = Some(3);
    run.ticks_of(FARMER, MAP_A, 2, 2);
    assert_eq!(run.world.teams.get(&object(MAP_A, 2)), Some(&42));
    assert!(!run.moves().is_empty());

    let town = YARD_TOWN.get_or_init(|| keeper_town(R_YARD, 0));
    let mut run = Run::in_town(town, FOLLOWERS, 9);
    run.enter(MAP_C);
    run.ticks_of(FARMER, MAP_C, 1, 2);
    assert!(!run.hidden(MAP_C, 1));
    assert_eq!(run.obj(MAP_C, 1).hex, YARD_HEX as i32);
    assert!(!run.world.teams.contains_key(&object(MAP_C, 1)));
}

/// What the engine writes into a critter's own script when the player
/// attacks it (SPEC-009 section 3.4): reaction 1 into local 0.
fn attacked_by_the_player(run: &mut Run, (map, id): (&'static str, u32)) {
    run.critters
        .get_mut(&(GUARD, map, id))
        .expect("an instance")
        .1[0] = 1;
}

/// The guard's three references and where each one's original stands.
const GUARDS: [(u32, (&str, u32)); 3] = [
    (R_GUARD_A, GUARD_A),
    (R_GUARD_C, GUARD_C),
    (R_GUARD_X, GUARD_X),
];

#[test]
fn one_the_player_kills_dies_as_the_person_he_is() {
    for (whom, at) in GUARDS {
        let mut run = Run::in_town(greet_town(), GREET_INSTANCES, 10);
        run.enter(at.0);
        run.ticks_of(GUARD, at.0, at.1, 2);
        attacked_by_the_player(&mut run, at);
        run.critter_id(GUARD, at.0, at.1, "combat_p_proc");
        run.critter_id(GUARD, at.0, at.1, "destroy_p_proc");
        for (r, _) in GUARDS {
            let dead = SimId::new(SimKind::Ref, key(r), actor_sub::DEAD);
            assert_eq!(run.global(&dead), i32::from(r == whom), "{r:x}");
        }
    }
}

#[test]
fn one_who_survives_a_fight_is_the_same_person_on_the_next_visit() {
    // What the scripts of a map find by name once the player has come back
    // to it: every guard fought and lived, or none was.
    let known = |fought: bool, map: &'static str| {
        let mut run = Run::in_town(greet_town(), GREET_INSTANCES, 10);
        run.stage(20);
        run.enter(map);
        for (_, m, id) in GREET_INSTANCES
            .iter()
            .filter(|(b, m, _)| *b == GUARD && *m == map)
        {
            run.ticks_of(GUARD, m, *id, 2);
            if fought {
                attacked_by_the_player(&mut run, (*m, *id));
                run.critter_id(GUARD, m, *id, "combat_p_proc");
            }
        }
        // He leaves; the names hold nobody until the map is entered again.
        for v in run.world.exports.values_mut() {
            *v = 0;
        }
        run.world.restoring = true;
        run.enter(map);
        let hidden: Vec<bool> = GREET_INSTANCES
            .iter()
            .filter(|(_, m, _)| *m == map)
            .map(|(_, m, id)| run.hidden(m, *id))
            .collect();
        (run.world.exports.clone(), hidden)
    };
    for map in [MAP_A, MAP_B, MAP_C] {
        let before = known(false, map);
        assert!(before.0.values().any(|v| *v != 0), "{map} knows someone");
        assert_eq!(known(true, map), before, "{map}");
    }
}

#[test]
fn the_reaction_the_engine_keeps_with_a_person_is_its_own() {
    for (_, at) in GUARDS {
        let mut run = Run::in_town(greet_town(), GREET_INSTANCES, 10);
        run.enter(at.0);
        run.ticks_of(GUARD, at.0, at.1, 3);
        run.critter_id(GUARD, at.0, at.1, "talk_p_proc");
        let kept = |run: &Run| run.critters[&(GUARD, at.0, at.1)].1[..4].to_vec();
        // Nothing worked out yet: the engine will, at the first trade.
        assert_eq!(kept(&run), [0; 4]);
        // It has (SPEC-006: 50 is neutral, category 2); no procedure of
        // the person touches it.
        run.critters.get_mut(&(GUARD, at.0, at.1)).unwrap().1[..3].copy_from_slice(&[50, 2, 1]);
        run.enter(at.0);
        run.ticks_of(GUARD, at.0, at.1, 3);
        for procedure in ["talk_p_proc", "combat_p_proc", "destroy_p_proc"] {
            run.critter_id(GUARD, at.0, at.1, procedure);
        }
        assert_eq!(kept(&run), [50, 2, 1, 0]);
    }
}

/// The doctor's patrol over two maps: the references of its points, and
/// their hexes: two on A, three on B, one on A.
const R_ROUND: [u32; 6] = [0x250, 0x251, 0x252, 0x253, 0x254, 0x255];
const ROUND: [(&str, u32); 6] = [
    (MAP_A, 10_110),
    (MAP_A, 10_120),
    (MAP_B, 12_110),
    (MAP_B, 12_120),
    (MAP_B, 12_130),
    (MAP_A, 10_130),
];
/// The slot's ordinal is 1: its leg global on leg `n`.
const LEG: [i32; 3] = [257, 258, 259];
const LEGS_DONE: i32 = 511;

/// The doortown where the doctor's day package is that patrol, the scripts
/// of its points as given (by point); `once`: it does not repeat.
fn round_town(scripts: &'static [(usize, &'static str)], once: bool) -> &'static Town {
    round_town_with(scripts, once, |_, _| ())
}

fn round_town_with(
    scripts: &'static [(usize, &'static str)],
    once: bool,
    change: impl FnOnce(&mut SimSource, &mut SimSlice),
) -> &'static Town {
    Box::leak(Box::new(changed_town(|s, slice| {
        call_scripts(s);
        // The doctor's own script counts nothing here.
        s.scripts
            .get_mut(&key(DOC_SCRIPT))
            .expect("hers")
            .body
            .source = "scn PrDocScript\nbegin OnPackageDone PrLabPackage\n\
             set PrQuest.Waited to PrQuest.Waited + 1\nend\n"
            .to_owned();
        for (i, &reference) in R_ROUND.iter().enumerate() {
            let name = format!("PrRound{i}");
            s.names.push(SourceName {
                form: key(reference),
                sig: "REFR".to_owned(),
                editor_id: name.clone(),
            });
            let mut row = s.refs[&key(R_LAB)].clone();
            row.editor_id = Some(name);
            row.linked_ref = R_ROUND.get(i + 1).map(|&r| key(r));
            s.refs.insert(key(reference), row);
            s.ref_bases.insert(key(reference), key(MARKER));
            let (map, hex) = ROUND[i];
            let mut o = placed(map, reference, MARKER, hex, None);
            o.linked_ref = R_ROUND.get(i + 1).map(|&r| key(r));
            slice.placement.objects.push(o);
        }
        s.names.sort();
        for &(i, source) in scripts {
            s.patrol_points.insert(
                key(R_ROUND[i]),
                SourcePatrolPoint {
                    position: None,
                    idle_time: 1.0,
                    topic: None,
                    script: Some(body(source)),
                },
            );
        }
        let mut package = travel("PrLabPackage", R_ROUND[0], Some(8));
        package.package_type = 13;
        package.patrol_repeats = Some(!once);
        s.packages.insert(key(P_LAB), package);
        change(s, slice);
    })))
}

/// Counts in `Seen` and marks in `Called` which point was last.
const QUIET: &[(usize, &str)] = &[
    (
        2,
        "set PrQuest.Seen to PrQuest.Seen + 1\nset PrQuest.Called to 2",
    ),
    (
        4,
        "set PrQuest.Seen to PrQuest.Seen + 1\nset PrQuest.Called to PrQuest.Called * 10 + 4",
    ),
];
/// The second leg does something the player should see.
const LOUD: &[(usize, &str)] = &[
    (0, "set PrQuest.Called to 1"),
    (3, "set PrQuest.Seen to PrQuest.Seen + 1\nPrFarmerRef.Kill"),
];

fn leg_of(run: &Run) -> i32 {
    run.global(&transpile::package_bus::leg_global(&key(R_DOC)))
}

/// The doctor walks on `map`, each step she asks for made at once, until
/// her patrol is at `leg`.
fn walks_to(run: &mut Run, map: &'static str, leg: i32) {
    for _ in 0..60 {
        if leg_of(run) == leg {
            return;
        }
        let before = run.moves().len();
        run.tick(DOC, map);
        run.world.game_time += 20;
        if let Some(&to) = run.moves()[before..].last() {
            run.obj_mut(map, 1).hex = to;
        }
    }
    panic!("still at leg {} on {map}", leg_of(run));
}

/// The three variables of the quest.
fn counted(run: &Run) -> [i32; 3] {
    [CALLED, SEEN, WAITED].map(|v| run.global(&quest_var(v)))
}

#[test]
fn a_scripted_patrol_goes_on_over_its_other_map() {
    let mut run = Run::in_town(round_town(QUIET, true), INSTANCES, 9);
    let presence = presence_global(&key(R_DOC));
    run.enter(MAP_A);
    assert!(!run.hidden(MAP_A, 1), "the patrol begins on A");
    walks_to(&mut run, MAP_A, LEG[1]);
    assert_eq!(run.global(&presence), at::pack(2, ROUND[2].1, 0));
    run.tick(DOC, MAP_A);
    assert!(run.hidden(MAP_A, 1), "on one map at a time");
    assert_eq!(counted(&run), [0, 0, 0]);
    run.enter(MAP_B);
    assert!(!run.hidden(MAP_B, 1));
    assert_eq!(run.obj(MAP_B, 1).hex, ROUND[2].1 as i32);
    walks_to(&mut run, MAP_B, LEG[2]);
    assert_eq!(counted(&run), [24, 2, 0]);
    run.tick(DOC, MAP_B);
    assert!(run.hidden(MAP_B, 1));
    run.enter(MAP_A);
    assert!(!run.hidden(MAP_A, 1));
    walks_to(&mut run, MAP_A, LEGS_DONE);
    assert_eq!(counted(&run)[1], 2, "each script once");
    run.world.game_time += HOUR;
    run.enter(MAP_B);
    run.enter(MAP_A);
    for _ in 0..5 {
        run.tick(DOC, MAP_A);
    }
    assert_eq!(leg_of(&run), LEGS_DONE);
    assert_eq!(counted(&run)[1], 2);
}

#[test]
fn a_leg_nobody_watches_is_over_after_its_time() {
    let mut run = Run::in_town(round_town(QUIET, true), INSTANCES, 9);
    run.enter(MAP_A);
    walks_to(&mut run, MAP_A, LEG[1]);
    // The player waits on A. Twenty hexes at half a second and two waits.
    run.tick(DOC, MAP_A);
    let began = run.world.game_time;
    while leg_of(&run) == LEG[1] {
        assert!(run.hidden(MAP_A, 1));
        run.world.game_time += 5;
        run.tick(DOC, MAP_A);
    }
    let took = run.world.game_time - began;
    assert!((100..200).contains(&took), "{took} ticks");
    assert_eq!(counted(&run), [24, 2, 0], "in their order, once each");
    // She comes back on A, before his eyes, and goes on.
    run.tick(DOC, MAP_A);
    assert!(!run.hidden(MAP_A, 1));
    assert_eq!(leg_of(&run), LEG[2]);
}

#[test]
fn legs_that_passed_while_the_player_was_on_neither_map_count_when_he_comes() {
    for back in [MAP_A, MAP_B] {
        let mut run = Run::in_town(round_town(QUIET, true), INSTANCES, 9);
        run.enter(MAP_A);
        run.tick(DOC, MAP_A);
        run.enter(MAP_C);
        run.world.game_time += HOUR;
        assert_eq!(leg_of(&run), LEG[0], "nothing runs on a third map");
        run.enter(back);
        assert_eq!(leg_of(&run), LEGS_DONE);
        assert_eq!(counted(&run)[1], 2, "{back}");
        assert!(run.hidden(MAP_B, 1), "{back}");
        run.enter(MAP_A);
        assert!(!run.hidden(MAP_A, 1), "{back}: at its end");
    }
}

#[test]
fn a_leg_the_player_should_see_waits_for_him() {
    let mut run = Run::in_town(round_town(LOUD, true), INSTANCES, 9);
    run.enter(MAP_A);
    walks_to(&mut run, MAP_A, LEG[1]);
    for _ in 0..5 {
        run.world.game_time += HOUR / 2;
        run.tick(DOC, MAP_A);
    }
    assert_eq!((leg_of(&run), counted(&run)[1]), (LEG[1], 0));
    assert!(run.hidden(MAP_A, 1));
    run.enter(MAP_C);
    run.enter(MAP_B);
    assert_eq!((leg_of(&run), counted(&run)[1]), (LEG[1], 0));
    walks_to(&mut run, MAP_B, LEG[2]);
    assert_eq!(counted(&run)[1], 1);
}

#[test]
fn a_patrol_goes_on_from_where_a_script_puts_its_person() {
    let mut run = Run::in_town(round_town(LOUD, true), INSTANCES, 9);
    run.enter(MAP_A);
    run.tick(DOC, MAP_A);
    run.stage(10);
    let presence = presence_global(&key(R_DOC));
    assert_eq!(run.global(&presence), at::pack(2, SPOT_HEX, 0));
    run.enter(MAP_B);
    assert!(!run.hidden(MAP_B, 1));
    assert_eq!(run.obj(MAP_B, 1).hex, SPOT_HEX as i32, "where he put her");
    // Beside the second of the three points there: the first is not walked.
    run.obj_mut(MAP_B, 1).hex = ROUND[3].1 as i32 + 1;
    run.world.transcript.clear();
    run.tick(DOC, MAP_B);
    assert_eq!(leg_of(&run), LEG[1]);
    assert_ne!(
        run.global(&presence),
        0,
        "the move lasts as long as the leg"
    );
    walks_to(&mut run, MAP_B, LEG[2]);
    assert!(!run.moves().contains(&(ROUND[2].1 as i32)));
    assert_eq!(counted(&run)[1], 1);
}

#[test]
fn a_move_to_a_map_without_a_leg_holds_the_patrol_while_no_way_leads_back() {
    for closed in [true, false] {
        let town = round_town_with(QUIET, true, |s, slice| {
            if closed {
                slice.exits.clear();
            }
            let mut doc = copy(MAP_C, R_DOC, DOC, YARD_HEX, 9);
            let hers = |o: &&PlacedObject| o.reference == Some(key(R_DOC));
            let objects = &mut slice.placement.objects;
            doc.group = objects.iter().find(hers).expect("her").group.clone();
            objects.push(doc);
            // The quest moves her to the yard on C.
            let stage = &mut s.quests.get_mut(&key(QUEST)).expect("the quest").stages[0];
            stage.entries[0].script = Some(body("PrDocRef.MoveTo PrYard"));
        });
        let instances = [INSTANCES, &[(DOC, MAP_C, 9)]].concat();
        let mut run = Run::in_town(town, &instances, 9);
        run.enter(MAP_A);
        run.tick(DOC, MAP_A);
        run.stage(10);
        run.enter(MAP_C);
        run.tick(DOC, MAP_C);
        assert!(!run.hidden(MAP_C, 9));
        run.world.game_time += 20;
        run.enter(MAP_A);
        run.tick(DOC, MAP_A);
        assert_eq!(run.hidden(MAP_A, 1), closed, "closed: {closed}");
        assert_eq!(leg_of(&run), LEG[0]);
    }
}

#[test]
fn a_patrol_begins_with_its_first_leg_wherever_its_person_is() {
    // The night's package keeps her on B, by itself or after a move there.
    for moved in [false, true] {
        let town = round_town_with(LOUD, true, |s, _| {
            s.packages
                .insert(key(P_BED), travel("PrBedPackage", R_SPOT, None));
        });
        let presence = presence_global(&key(R_DOC));
        let mut run = Run::in_town(town, INSTANCES, 7);
        if moved {
            run.enter(MAP_A);
            run.stage(10);
            assert_ne!(run.global(&presence), 0);
        }
        run.enter(MAP_B);
        // Far from the door.
        run.obj_mut(MAP_B, 1).hex = 30_100;
        run.tick(DOC, MAP_B);
        assert!(!run.hidden(MAP_B, 1));
        run.world.game_time = 9 * HOUR;
        // She walks out to it, however long that takes.
        run.world.transcript.clear();
        for _ in 0..4 {
            run.world.game_time += 40;
            run.tick(DOC, MAP_B);
            run.obj_mut(MAP_B, 1).hex += 1;
        }
        assert_eq!(run.global(&presence), 0, "moved: {moved}");
        assert_eq!(
            run.moves().last(),
            Some(&(DOOR_BA as i32)),
            "moved: {moved}"
        );
        assert_eq!(leg_of(&run), LEG[0]);
        // A script moves her on her way: with that leg, from there.
        run.stage(10);
        run.tick(DOC, MAP_B);
        assert_eq!(run.obj(MAP_B, 1).hex, SPOT_HEX as i32);
        walks_to(&mut run, MAP_B, LEG[2]);
        assert_eq!(counted(&run)[1], 1, "moved: {moved}");
    }
}

#[test]
fn who_dies_or_is_switched_off_on_the_way_goes_no_further() {
    let mut run = Run::in_town(round_town(QUIET, true), INSTANCES, 9);
    run.enter(MAP_A);
    walks_to(&mut run, MAP_A, LEG[1]);
    // Switched off, and an hour later on again: her time begins anew.
    run.set_global(&group_global(), 0);
    run.world.game_time += HOUR;
    run.tick(DOC, MAP_A);
    run.enter(MAP_B);
    assert!(run.hidden(MAP_B, 1));
    assert_eq!((leg_of(&run), counted(&run)[1]), (LEG[1], 0));
    run.set_global(&group_global(), 1);
    run.enter(MAP_A);
    assert_eq!((leg_of(&run), counted(&run)[1]), (LEG[1], 0));
    run.set_global(&dead_global(), 1);
    run.world.game_time += HOUR;
    run.tick(DOC, MAP_A);
    run.enter(MAP_B);
    run.enter(MAP_A);
    assert_eq!((leg_of(&run), counted(&run)[1]), (LEG[1], 0));
    assert!(run.hidden(MAP_A, 1) && run.hidden(MAP_B, 1));
}

#[test]
fn a_leg_goes_on_where_it_was_on_a_map_entered_again() {
    let mut run = Run::in_town(round_town(LOUD, true), INSTANCES, 9);
    run.enter(MAP_A);
    walks_to(&mut run, MAP_A, LEG[1]);
    run.enter(MAP_B);
    for _ in 0..2 {
        run.tick(DOC, MAP_B);
    }
    run.obj_mut(MAP_B, 1).hex = ROUND[3].1 as i32;
    // Both maps are entered from their saved state.
    for (map, hidden) in [(MAP_A, true), (MAP_B, false)] {
        run.world.restoring = true;
        run.enter(map);
        run.world.restoring = false;
        run.tick(DOC, map);
        assert_eq!(run.hidden(map, 1), hidden, "{map}");
        assert_eq!(leg_of(&run), LEG[1]);
    }
    walks_to(&mut run, MAP_B, LEG[2]);
    assert_eq!(counted(&run)[1], 1);
}

#[test]
fn a_patrol_that_repeats_begins_again_on_its_first_map() {
    let mut run = Run::in_town(round_town(QUIET, false), INSTANCES, 9);
    run.enter(MAP_A);
    walks_to(&mut run, MAP_A, LEG[1]);
    run.enter(MAP_B);
    walks_to(&mut run, MAP_B, LEG[2]);
    run.enter(MAP_A);
    walks_to(&mut run, MAP_A, LEG[0]);
    walks_to(&mut run, MAP_A, LEG[1]);
    assert_eq!(counted(&run)[1], 2);
    // The evening's package takes her home, wherever she is.
    run.world.game_time = 20 * HOUR;
    run.tick(DOC, MAP_A);
    run.enter(MAP_B);
    run.tick(DOC, MAP_B);
    run.enter(MAP_A);
    assert!(!run.hidden(MAP_A, 1), "home");
    run.enter(MAP_B);
    assert!(run.hidden(MAP_B, 1));
}

#[test]
fn a_patrol_without_a_script_stays_on_its_own_map() {
    let town = round_town(&[], true);
    let legs = |t: &Town| {
        let runs = t.module.runs.values();
        runs.flat_map(|r| &r.slots)
            .map(|s| s.legs.len())
            .sum::<usize>()
    };
    assert_eq!(legs(town), 0);
    assert_eq!(legs(round_town(QUIET, true)), 3);
    let leg = transpile::package_bus::leg_global(&key(R_DOC));
    assert!(!town.module.globals.contains_key(&leg));
}

#[test]
fn a_namesake_without_copies_keeps_to_his_own_map() {
    // A second doctor on A, whom nobody gave a copy.
    const R_OTHER: u32 = 0x260;
    let town = round_town_with(QUIET, true, |s, slice| {
        s.names.push(SourceName {
            form: key(R_OTHER),
            sig: "ACHR".to_owned(),
            editor_id: "PrOtherRef".to_owned(),
        });
        s.names.sort();
        let mut row = s.refs[&key(R_DOC)].clone();
        row.editor_id = Some("PrOtherRef".to_owned());
        row.enable_parent = None;
        s.refs.insert(key(R_OTHER), row);
        s.ref_bases.insert(key(R_OTHER), key(DOC));
        s.unique_refs.remove(&key(DOC));
        let objects = &mut slice.placement.objects;
        objects.push(placed(MAP_A, R_OTHER, DOC, 10_140, Some(8)));
    });
    let run = town.module.runs.values().find(|r| r.base == key(DOC));
    let slot = &run.expect("her packages").slots[0];
    assert_eq!(
        (slot.legs.len(), &slot.leg_walkers[..]),
        (3, &[key(R_DOC)][..])
    );
    let instances = [INSTANCES, &[(DOC, MAP_A, 8)]].concat();
    let mut run = Run::in_town(town, &instances, 9);
    run.enter(MAP_A);
    for _ in 0..40 {
        let before = run.moves().len();
        run.ticks_of(DOC, MAP_A, 8, 1);
        run.world.game_time += 20;
        if let Some(&to) = run.moves()[before..].last() {
            assert!(ROUND.iter().any(|&(m, h)| m == MAP_A && h as i32 == to));
            run.obj_mut(MAP_A, 8).hex = to;
        }
    }
    assert!(!run.hidden(MAP_A, 8));
    assert!([0, LEG[0]].contains(&leg_of(&run)), "hers is hers");
}

// ---- death by script (`transpile::deaths`) ------------------------------

/// The quest variables the deaths count in.
const TOLD: [&str; 12] = [
    "Deaths",
    "Own",
    "ByPlayer",
    "ByFarmer",
    "Asked",
    "Hits",
    "HitsByHim",
    "Order",
    "After",
    "Act",
    "Late",
    "Early",
];

fn told(name: &str) -> SimId {
    let at = TOLD.iter().position(|n| *n == name).expect("a variable");
    quest_var(at as u32 + 1)
}

/// The doortown where the doctor counts how she dies and is hit, the
/// farmer kills her when `Act` is 1, and quest stages kill by script.
fn death_town() -> &'static Town {
    static TOWN: OnceLock<Town> = OnceLock::new();
    TOWN.get_or_init(|| changed_town(death_scripts))
}

fn death_scripts(s: &mut SimSource, _: &mut SimSlice) {
    call_scripts(s);
    let declared = |names: &[&str]| -> Vec<DeclaredVar> {
        names
            .iter()
            .enumerate()
            .map(|(i, name)| DeclaredVar {
                index: i as u32 + 1,
                name: (*name).to_owned(),
                flags: 1,
            })
            .collect()
    };
    let shorts: String = TOLD.iter().map(|n| format!("short {n}\n")).collect();
    let mut script = |form: u32, source: String, names: &[&str]| {
        let script = s.scripts.get_mut(&key(form)).expect("a script");
        script.body = SourceBody {
            vars: declared(names),
            ..body(&source)
        };
    };
    script(QUEST_SCRIPT, format!("scn PrQuestScript\n{shorts}"), &TOLD);
    script(
        DOC_SCRIPT,
        "scn PrDocScript\nshort Mine\n\
         begin OnDeath\nset PrQuest.Deaths to PrQuest.Deaths + 1\n\
         set PrQuest.Order to PrQuest.After\nend\n\
         begin OnDeath\nset Mine to Mine + 1\nset PrQuest.Own to PrQuest.Own + Mine\nend\n\
         begin OnDeath player\nset PrQuest.ByPlayer to PrQuest.ByPlayer + 1\nend\n\
         begin OnDeath PrFarmerRef\nset PrQuest.ByFarmer to PrQuest.ByFarmer + 1\nend\n\
         begin OnDeath\nif IsKiller player == 1\nset PrQuest.Asked to 1\n\
         elseif IsKiller PrFarmerRef == 1\nset PrQuest.Asked to 2\nendif\nend\n\
         begin OnDeath\nif PrQuest.After == 0\nset PrQuest.Early to 1\n\
         elseif PrQuest.After == 1\nset PrQuest.Late to 1\nendif\nend\n\
         begin OnHit\nset PrQuest.Hits to PrQuest.Hits + 1\nend\n\
         begin OnHit PrFarmerRef\nset PrQuest.HitsByHim to PrQuest.HitsByHim + 1\n\
         Kill PrFarmerRef\nend\n\
         begin GameMode\nif PrQuest.Act == 2\nset PrQuest.Act to 0\nKill player\n\
         set PrQuest.After to 5 + GetDead\nKill PrFarmerRef\nDisable\nendif\n\
         if PrQuest.Act == 3\nset PrQuest.Act to 0\nDamageActorValue Health 90\n\
         set PrQuest.After to 7\nendif\nend\n\
         begin OnStartCombat\nset PrQuest.After to PrQuest.After + 10\nend\n"
            .to_owned(),
        &["Mine"],
    );
    script(
        FARMER_SCRIPT,
        "scn PrFarmerScript\nref Who\nbegin GameMode\nif PrQuest.Act == 1\nset PrQuest.Act to 0\n\
         PrDocRef.Kill PrFarmerRef\nelseif PrQuest.Act == 4\nset PrQuest.Act to 0\n\
         set Who to PrDocRef\nWho.Kill player\nendif\nend\n"
            .to_owned(),
        &["Who"],
    );
    let quest = s.quests.get_mut(&key(QUEST)).expect("the quest");
    for (index, script) in [
        (30, "PrDocRef.Kill player\nset PrQuest.After to 1"),
        (40, "PrDocRef.Kill\nPrFarmerRef.Kill"),
        (50, "PrDocRef.DamageActorValue Health 20"),
        (60, "PrDocRef.SetPlayerTeammate 1"),
        (70, "PrDocRef.Kill\nPrDocRef.MoveTo PrSpot"),
    ] {
        quest.stages.push(SourceStage {
            index,
            entries: vec![SourceLogEntry {
                flags: 0,
                conditions: Vec::new(),
                text: None,
                script: Some(body(script)),
                next_quest: None,
            }],
        });
    }
}

impl Run {
    fn told(&self, name: &str) -> i32 {
        self.global(&told(name))
    }

    /// The timers that are due, each for the program of its object.
    fn timers(&mut self) {
        for (who, delay, param) in std::mem::take(&mut self.world.timers) {
            assert_eq!(delay, 0);
            let at = self.critters.iter().find(|(_, c)| c.2 == who).map(|c| *c.0);
            let Some((base, map, id)) = at else { continue };
            self.world.fixed = param;
            self.critter_id(base, map, id, "timed_event_p_proc");
        }
    }

    /// A map entered again from its saved state: every program is new, with
    /// the locals the map kept; queued events of the map are gone.
    fn load_again(&mut self, map: &'static str) {
        self.world.timers.clear();
        self.world.map_index = number(map) as i32;
        for ((base, m, _), (instance, locals, me)) in &mut self.critters {
            if *m == map {
                let plan = program(self.town, "critter", Some(key(*base).to_string()));
                let plan = plan.expect("a program");
                std::mem::swap(&mut self.world.locals, locals);
                self.world.self_obj = *me;
                *instance = Instance::load(&plan.stem, bytes(self.town, plan), &mut self.world);
                std::mem::swap(&mut self.world.locals, locals);
            }
        }
        self.enter(map);
    }
}

/// At night the doctor is at home on A.
fn night(map: &'static str) -> Run {
    let mut run = Run::in_town(death_town(), INSTANCES, 2);
    run.enter(map);
    for (base, id) in [(DOC, 1), (FARMER, 2)] {
        if map == MAP_A {
            run.ticks_of(base, map, id, 1);
        }
    }
    run
}

#[test]
fn a_kill_by_script_is_a_death_with_its_killer() {
    let mut run = night(MAP_A);
    run.world.party = vec![object(MAP_A, 1)];
    run.stage(30);
    // At once: her body, her flag, the killer's next line; no hit.
    assert_eq!(run.world.killed, vec![(object(MAP_A, 1), 48)]);
    assert_eq!(run.global(&dead_global()), 1);
    assert_eq!((run.told("After"), run.told("Deaths")), (1, 0));
    assert!(run.world.party.is_empty() && run.world.damaged.is_empty());
    // Her own program then runs the death, once, whatever comes after.
    run.timers();
    // As in the source, after the killer's block: `OnDeath` finds what the
    // killer's next line set.
    assert_eq!(run.told("Order"), 1);
    let seen =
        |run: &Run| ["Deaths", "Own", "ByPlayer", "ByFarmer", "Asked", "Hits"].map(|n| run.told(n));
    assert_eq!(seen(&run), [1, 1, 1, 0, 1, 0]);
    run.stage(30);
    run.tick(DOC, MAP_A);
    run.critter(DOC, MAP_A, "destroy_p_proc");
    run.load_again(MAP_A);
    run.ticks_of(DOC, MAP_A, 1, 3);
    run.enter(MAP_B);
    run.ticks_of(DOC, MAP_B, 1, 3);
    assert!(run.hidden(MAP_B, 1), "one body");
    assert_eq!(seen(&run), [1, 1, 1, 0, 1, 0]);
    assert_eq!(run.world.killed.len(), 1);
}

#[test]
fn the_player_leaves_between_the_kill_and_the_death() {
    // The timer is lost: her map finds the death not run, with its killer.
    let mut run = night(MAP_A);
    run.stage(30);
    run.enter(MAP_B);
    run.ticks_of(DOC, MAP_B, 1, 3);
    assert!(run.hidden(MAP_B, 1));
    assert_eq!(run.told("Deaths"), 0, "her body lies on A");
    run.load_again(MAP_A);
    run.ticks_of(DOC, MAP_A, 1, 3);
    assert_eq!(["Deaths", "Own", "ByPlayer"].map(|n| run.told(n)), [1; 3]);
    run.load_again(MAP_A);
    run.ticks_of(DOC, MAP_A, 1, 3);
    assert_eq!(run.told("Deaths"), 1);
}

#[test]
fn two_killed_in_one_step_and_a_person_kills_another() {
    let mut run = night(MAP_C);
    // He is on C; she is at home on A.
    run.tick(FARMER, MAP_C);
    run.stage(40);
    let farmer = SimId::new(SimKind::Ref, key(R_FARMER), actor_sub::DEAD);
    assert_eq!((run.global(&dead_global()), run.global(&farmer)), (1, 1));
    assert_eq!(run.world.killed, vec![(object(MAP_C, 1), 48)]);
    // What needs nothing of hers has run already, the rest waits for her.
    assert_eq!((run.told("Deaths"), run.told("Own")), (1, 0));
    // Told to die again, she does not die twice.
    run.stage(40);
    assert_eq!((run.told("Deaths"), run.told("Own")), (1, 0));
    // Her copy on B, where she is not at night, does not die for her.
    run.enter(MAP_B);
    run.ticks_of(DOC, MAP_B, 1, 2);
    assert!(run.hidden(MAP_B, 1) && !run.obj(MAP_B, 1).dead);
    assert_eq!(run.told("Own"), 0);
    run.enter(MAP_A);
    assert!(!run.hidden(MAP_A, 1), "found where she would be");
    run.tick(DOC, MAP_A);
    assert_eq!(run.world.killed.last(), Some(&(object(MAP_A, 1), 48)));
    assert_eq!((run.told("Deaths"), run.told("Own")), (1, 1));
    run.load_again(MAP_A);
    run.ticks_of(DOC, MAP_A, 1, 2);
    assert_eq!((run.told("Deaths"), run.told("Own")), (1, 1));

    // By day he is on C and she on B: his script kills her from there.
    let mut run = Run::in_town(death_town(), INSTANCES, 9);
    run.enter(MAP_C);
    run.set_global(&told("Act"), 1);
    run.world.game_time += 20;
    run.ticks_of(FARMER, MAP_C, 1, 1);
    let who = |run: &Run| ["ByPlayer", "ByFarmer", "Asked"].map(|n| run.told(n));
    assert_eq!(who(&run), [0, 1, 2], "blocks for that killer only");
    run.enter(MAP_B);
    run.ticks_of(DOC, MAP_B, 1, 2);
    assert_eq!(who(&run), [0, 1, 2]);
    assert!(run.obj(MAP_B, 1).dead && !run.hidden(MAP_B, 1));
}

#[test]
fn the_rest_of_the_block_runs_when_a_person_kills_herself() {
    let mut run = night(MAP_A);
    run.set_global(&told("Act"), 2);
    run.world.game_time += 20;
    run.tick(DOC, MAP_A);
    // Dead for the script at once, and hidden by its last line.
    assert_eq!(run.told("After"), 6);
    assert_eq!(run.global(&dead_global()), 1);
    assert!(run.world.killed.is_empty() && run.hidden(MAP_A, 1));
    run.world.party = vec![object(MAP_A, 1)];
    run.timers();
    assert_eq!(run.world.killed, vec![(object(MAP_A, 1), 48)]);
    assert!(run.world.party.is_empty(), "the dead travel with no one");
    let seen = |run: &Run| ["Deaths", "Own", "ByPlayer", "ByFarmer", "Order"].map(|n| run.told(n));
    assert_eq!(
        seen(&run),
        [1, 1, 1, 0, 6],
        "the first killer, after the block"
    );
    run.critter(DOC, MAP_A, "destroy_p_proc");
    run.load_again(MAP_A);
    run.ticks_of(DOC, MAP_A, 1, 2);
    assert_eq!(seen(&run), [1, 1, 1, 0, 6]);
}

#[test]
fn a_block_for_one_attacker_runs_for_him_only() {
    let mut run = night(MAP_A);
    let hits = |run: &Run| ["Hits", "HitsByHim"].map(|n| run.told(n));
    for (source, want) in [(DUDE, [1, 0]), (0, [2, 0])] {
        run.world.source_obj = source;
        run.critter(DOC, MAP_A, "damage_p_proc");
        assert_eq!(hits(&run), want);
    }
    assert!(run.world.killed.is_empty(), "his hit alone kills her");
    // In a fight nothing ticks: she dies at the end of the hit, by him, and
    // the engine's own request afterwards finds her program stopped.
    run.world.source_obj = object(MAP_A, 2);
    run.critter(DOC, MAP_A, "damage_p_proc");
    assert_eq!(hits(&run), [3, 1]);
    assert_eq!(run.world.killed, vec![(object(MAP_A, 1), 48)]);
    run.critter(DOC, MAP_A, "destroy_p_proc");
    let who = |run: &Run| ["Deaths", "ByPlayer", "ByFarmer", "Asked"].map(|n| run.told(n));
    assert_eq!(who(&run), [1, 0, 1, 2]);

    // Killed in the fight itself: by the engine's word of who did it.
    for (source, want) in [(DUDE, [1, 1, 0, 1]), (object(MAP_A, 2), [1, 0, 1, 2])] {
        let mut run = night(MAP_A);
        run.obj_mut(MAP_A, 1).dead = true;
        run.world.source_obj = source;
        run.critter(DOC, MAP_A, "destroy_p_proc");
        run.world.source_obj = 0;
        run.ticks_of(DOC, MAP_A, 1, 2);
        run.stage(30);
        run.timers();
        assert_eq!(who(&run), want);
    }
}

#[test]
fn one_placed_dead_has_no_death_to_run() {
    let town = death_town();
    let mut run = Run::in_town(town, &[], 2);
    run.obj_mut(MAP_A, 1).dead = true;
    let plan = program(town, "critter", Some(key(DOC).to_string())).expect("a program");
    run.world.map_index = number(MAP_A) as i32;
    run.world.locals = vec![0; plan.local_vars as usize];
    run.world.self_obj = object(MAP_A, 1);
    let mut instance = Instance::load(&plan.stem, bytes(town, plan), &mut run.world);
    instance.call(&mut run.world, "start");
    let locals = std::mem::take(&mut run.world.locals);
    run.critters
        .insert((DOC, MAP_A, 1), (instance, locals, object(MAP_A, 1)));
    run.enter(MAP_A);
    run.ticks_of(DOC, MAP_A, 1, 3);
    assert_eq!((run.told("Deaths"), run.global(&dead_global())), (0, 0));
    // Nor does a script kill him again.
    run.stage(30);
    run.timers();
    assert_eq!((run.told("Deaths"), run.global(&dead_global())), (0, 0));
    assert!(run.world.killed.is_empty());
}

#[test]
fn health_taken_by_script_is_no_hit_and_can_kill() {
    let mut run = night(MAP_A);
    run.stage(50);
    run.stage(50);
    run.timers();
    assert_eq!(run.obj(MAP_A, 1).hurt, 40);
    assert_eq!(run.told("Deaths"), 0);
    run.stage(50);
    run.timers();
    assert_eq!((run.told("Deaths"), run.told("Hits")), (1, 0));
    assert_eq!(run.global(&dead_global()), 1);
    assert_eq!(run.world.killed, vec![(object(MAP_A, 1), 48)]);
    assert!(run.world.damaged.is_empty());

    // On oneself: the rest of the block runs first.
    let mut run = night(MAP_A);
    run.set_global(&told("Act"), 3);
    run.world.game_time += 20;
    run.tick(DOC, MAP_A);
    assert_eq!((run.told("After"), run.told("Deaths")), (7, 0));
    run.timers();
    assert_eq!((run.told("Deaths"), run.told("Order")), (1, 7));
    assert_eq!(run.world.killed, vec![(object(MAP_A, 1), 48)]);
}

#[test]
fn a_person_known_only_at_run_time_dies_the_same_death() {
    // He stands on C at night; his object on A acts here as if shown there.
    let mut run = night(MAP_A);
    run.set_global(&told("Act"), 4);
    let farmer = run.critters.get_mut(&(FARMER, MAP_A, 2)).unwrap();
    // `L_FLAGS` (3, after the engine's 4): shown by the presence rule.
    farmer.1[7] |= 64;
    run.world.game_time += 20;
    run.ticks_of(FARMER, MAP_A, 2, 1);
    assert_eq!(run.world.killed, vec![(object(MAP_A, 1), 48)]);
    let who = |run: &Run| ["Deaths", "Own", "ByPlayer", "ByFarmer"].map(|n| run.told(n));
    // The timer alone knows the killer.
    run.timers();
    assert_eq!(who(&run), [1, 1, 1, 0]);
    assert_eq!(run.global(&dead_global()), 1);
}

#[test]
fn a_death_whose_timer_was_lost_runs_when_the_player_comes_back() {
    let mut run = night(MAP_A);
    for _ in 0..3 {
        run.stage(50);
    }
    assert_eq!(run.world.killed.len(), 1);
    run.load_again(MAP_A);
    run.ticks_of(DOC, MAP_A, 1, 2);
    assert_eq!((run.told("Deaths"), run.global(&dead_global())), (1, 1));
}

#[test]
fn a_marked_person_does_not_begin_a_fight() {
    let mut run = night(MAP_A);
    run.set_global(&told("Act"), 2);
    run.world.game_time += 20;
    run.tick(DOC, MAP_A);
    run.world.fixed = 4;
    run.critter(DOC, MAP_A, "combat_p_proc");
    assert_eq!(run.world.killed, vec![(object(MAP_A, 1), 48)]);
    assert_eq!((run.told("Deaths"), run.told("After")), (1, 6));
}

#[test]
fn a_companion_dies_where_the_party_is() {
    let mut run = night(MAP_A);
    run.world.party = vec![object(MAP_A, 1)];
    // A map with no copy of hers: her own entry there marks her as not
    // being where her day has her, and she dies there all the same.
    run.enter(MAP_C);
    run.critter_id(DOC, MAP_A, 1, "map_enter_p_proc");
    run.stage(30);
    assert_eq!(run.world.killed, vec![(object(MAP_A, 1), 48)]);
    run.timers();
    assert_eq!(["Deaths", "Own"].map(|n| run.told(n)), [1, 1]);
}

#[test]
fn a_body_moved_to_another_map_has_died_first() {
    let mut run = night(MAP_A);
    run.stage(70);
    assert_eq!(run.world.killed, vec![(object(MAP_A, 1), 48)]);
    run.timers();
    run.ticks_of(DOC, MAP_A, 1, 2);
    assert_eq!(["Deaths", "Own"].map(|n| run.told(n)), [1, 1]);
    run.enter(MAP_B);
    run.ticks_of(DOC, MAP_B, 1, 2);
    assert_eq!(["Deaths", "Own"].map(|n| run.told(n)), [1, 1]);
    assert!(run.hidden(MAP_B, 1), "no second one of her");

    // The player leaves before the timer: her body still runs it, though
    // her place is on another map by then.
    let mut run = night(MAP_A);
    run.stage(70);
    run.enter(MAP_B);
    run.ticks_of(DOC, MAP_B, 1, 2);
    assert_eq!(run.told("Deaths"), 0);
    run.load_again(MAP_A);
    run.ticks_of(DOC, MAP_A, 1, 2);
    assert_eq!(["Deaths", "Own"].map(|n| run.told(n)), [1, 1]);
}

#[test]
fn a_death_finds_what_the_killer_sets_after_the_kill() {
    // One killer's next line lets the victim's block go on (`== 1`), the
    // other's keeps it from a failure (`== 0`): both need the block to run
    // after the killer's.
    let mut run = night(MAP_A);
    run.stage(30);
    assert_eq!(["After", "Late", "Early"].map(|n| run.told(n)), [1, 0, 0]);
    run.timers();
    assert_eq!(["Late", "Early"].map(|n| run.told(n)), [1, 0]);

    // The same when the block runs by her own turn, with no timer.
    let mut run = night(MAP_A);
    run.stage(30);
    run.world.timers.clear();
    run.world.game_time += 20;
    run.tick(DOC, MAP_A);
    assert_eq!(["Late", "Early"].map(|n| run.told(n)), [1, 0]);

    // And when she kills herself.
    let mut run = night(MAP_A);
    run.set_global(&told("Act"), 2);
    run.world.game_time += 20;
    run.tick(DOC, MAP_A);
    run.timers();
    assert_eq!((run.told("Deaths"), run.told("Early")), (1, 0));
}

#[test]
fn a_kill_where_only_her_hidden_copy_is_leaves_that_copy_alone() {
    let mut run = night(MAP_B);
    run.ticks_of(DOC, MAP_B, 1, 1);
    assert!(run.hidden(MAP_B, 1), "at night she is at home on A");
    run.stage(30);
    run.timers();
    assert!(run.world.killed.is_empty());
    assert_eq!(run.global(&dead_global()), 1);
    run.enter(MAP_A);
    assert!(!run.hidden(MAP_A, 1));
    run.ticks_of(DOC, MAP_A, 1, 2);
    assert_eq!(run.world.killed, vec![(object(MAP_A, 1), 48)]);
    assert_eq!(["Deaths", "Own", "ByPlayer"].map(|n| run.told(n)), [1; 3]);
}

/// The town where one script alone can kill the doctor, through a variable.
fn quiet_town() -> &'static Town {
    static TOWN: OnceLock<Town> = OnceLock::new();
    TOWN.get_or_init(|| {
        changed_town(|s, slice| {
            death_scripts(s, slice);
            let doc = s.scripts.get_mut(&key(DOC_SCRIPT)).expect("a script");
            doc.body = body(
                "scn PrDocScript\nbegin OnDeath player\n\
                 set PrQuest.Deaths to PrQuest.Deaths + 1\nend\n",
            );
            let farmer = s.scripts.get_mut(&key(FARMER_SCRIPT)).expect("a script");
            farmer.body = SourceBody {
                vars: farmer.body.vars.clone(),
                ..body(
                    "scn PrFarmerScript\nref Who\nbegin GameMode\nif PrQuest.Act == 4\n\
                     set PrQuest.Act to 0\nset Who to PrDocRef\nWho.Kill player\nendif\nend\n",
                )
            };
            let quest = s.quests.get_mut(&key(QUEST)).expect("the quest");
            quest.stages.retain(|s| s.index < 30);
        })
    })
}

#[test]
fn a_victim_only_a_variable_names_has_a_death_too() {
    let mut run = Run::in_town(quiet_town(), INSTANCES, 2);
    run.enter(MAP_A);
    run.ticks_of(DOC, MAP_A, 1, 1);
    run.ticks_of(FARMER, MAP_A, 2, 1);
    run.set_global(&told("Act"), 4);
    let farmer = run.critters.get_mut(&(FARMER, MAP_A, 2)).unwrap();
    farmer.1[7] |= 64;
    run.obj_mut(MAP_A, 2).hidden = false;
    run.world.game_time += 20;
    run.ticks_of(FARMER, MAP_A, 2, 1);
    assert_eq!(run.world.killed, vec![(object(MAP_A, 1), 48)]);
    run.timers();
    assert_eq!(run.told("Deaths"), 1);
}

// ---- what a dead person's script still does (`transpile::afterlife`) ----

/// The death town where the doctor's and the farmer's `GameMode` blocks
/// wait for both to be dead, as the three guards of one quest do.
fn after_town() -> &'static Town {
    static TOWN: OnceLock<Town> = OnceLock::new();
    TOWN.get_or_init(|| {
        changed_town(|s, slice| {
            death_scripts(s, slice);
            let block = |name: &str, other: &str, last: &str| {
                format!(
                    "scn {name}\nshort Mine\nbegin GameMode\n\
                     if GetDead == 0 && PrQuest.Act == 9\nset PrQuest.Early to 1\nendif\n\
                     if GetDead == 1\nset Mine to Mine + GetSecondsPassed\n\
                     if {other}.GetDead == 1\nset PrQuest.Order to 3\nendif\n\
                     if Mine >= 3\nset PrQuest.Late to PrQuest.Late + 1\nendif\n\
                     EvaluatePackage\nendif\n\
                     if GetUnconscious == 1\nreturn\nendif\n\
                     set PrQuest.{last} to 1\nend\n"
                )
            };
            for (form, text) in [
                (DOC_SCRIPT, block("PrDocScript", "PrFarmerRef", "ByPlayer")),
                (
                    FARMER_SCRIPT,
                    block("PrFarmerScript", "PrDocRef", "ByFarmer"),
                ),
            ] {
                let script = s.scripts.get_mut(&key(form)).expect("a script");
                script.body = SourceBody {
                    vars: vec![DeclaredVar {
                        index: 1,
                        name: "Mine".into(),
                        flags: 0,
                    }],
                    ..body(&text)
                };
            }
        })
    })
}

#[test]
fn a_dead_persons_script_goes_on_in_one_place() {
    let dispatch = |run: &mut Run, seconds: usize| {
        for _ in 0..seconds {
            run.world.game_time += 10;
            run.world.self_obj = 0;
            run.quest.call(&mut run.world, "start");
        }
    };
    // Killed in a fight, the engine asks for the death and takes the script
    // off: no more ticks of his.
    let fought = |run: &mut Run, base: u32, id: u32| {
        run.obj_mut(MAP_A, id).dead = true;
        run.critter(base, MAP_A, "destroy_p_proc");
        run.obj_mut(MAP_A, id).dead = true;
    };
    // By script he keeps it, and every tick finds him dead.
    let killed = |run: &mut Run, _: u32, _: u32| run.stage(30);
    for doctor_first in [true, false] {
        for by_script in [true, false] {
            let mut run = Run::in_town(after_town(), INSTANCES, 2);
            run.enter(MAP_A);
            dispatch(&mut run, 3);
            assert_eq!(run.told("Order") + run.told("Late"), 0, "all alive");
            let doctor = |run: &mut Run| {
                if by_script {
                    killed(run, DOC, 1);
                    run.timers();
                } else {
                    fought(run, DOC, 1);
                }
            };
            if doctor_first {
                doctor(&mut run);
            } else {
                fought(&mut run, FARMER, 2);
            }
            run.set_global(&told("Act"), 9);
            dispatch(&mut run, 2);
            assert_eq!((run.told("Order"), run.told("Late")), (0, 0), "one of two");
            if doctor_first {
                fought(&mut run, FARMER, 2);
            } else {
                doctor(&mut run);
            }
            dispatch(&mut run, 1);
            assert_eq!(run.told("Order"), 3, "both, in either order");
            assert_eq!(run.told("Early"), 0, "nothing of the living");
            // His own program stands still.
            if by_script {
                run.set_global(&told("Order"), 0);
                run.ticks_of(DOC, MAP_A, 1, 3);
                assert_eq!(run.told("Order"), 0);
            }
            // The first one's third second is up; no more on a map where
            // neither is placed.
            let late = run.told("Late");
            assert_eq!(late, 1);
            run.world.map_index = 99;
            run.set_global(&told("Order"), 0);
            dispatch(&mut run, 4);
            assert_eq!((run.told("Late"), run.told("Order")), (late, 0));
            // What followed a `return` nobody can judge is left out.
            assert_eq!(run.told("ByPlayer") + run.told("ByFarmer"), 0);
        }
    }
}

/// A marker on A, an errand there a script sends the doctor on, one that
/// is to stay where she is, and a counter of the errand's ends.
const R_SHOP: u32 = 0x2e0;
const SHOP_HEX: u32 = 16_450;
const P_ERRAND: u32 = 0x1e0;
const P_STAY: u32 = 0x1e1;
const ENDS: u32 = 0x1e2;
const BEGINS: u32 = 0x1e3;
/// Of a critter program ([`locals`], after the engine's four).
const L_PKG: usize = 9;
const L_SCRIPTPKG: usize = 15;

/// The doctor's slots: the lab by day, her bed, the errand, the stay.
fn errand_town(ends: Option<&'static str>) -> Town {
    errand_town_of(6, ends)
}

/// The same with an errand of another package type.
fn errand_town_of(package_type: u8, ends: Option<&'static str>) -> Town {
    errand_town_with(package_type, ends, 0)
}

/// The same with an errand of `hours`.
fn errand_town_with(package_type: u8, ends: Option<&'static str>, hours: i32) -> Town {
    changed_town(|s, slice| {
        for (id, sig, name) in [
            (R_SHOP, "REFR", "PrShop"),
            (P_ERRAND, "PACK", "PrErrand"),
            (P_STAY, "PACK", "PrStay"),
            (ENDS, "GLOB", "PrEnds"),
            (BEGINS, "GLOB", "PrBegins"),
        ] {
            s.names.push(SourceName {
                form: key(id),
                sig: sig.to_owned(),
                editor_id: name.to_owned(),
            });
        }
        s.names.sort();
        for (id, name) in [(ENDS, "PrEnds"), (BEGINS, "PrBegins")] {
            s.globals.insert(
                key(id),
                SourceGlobal {
                    editor_id: Some(name.to_owned()),
                    kind: 's',
                    value: 0.0,
                },
            );
        }
        let spot = s.refs[&key(R_BED)].clone();
        s.refs.insert(
            key(R_SHOP),
            SourceRef {
                editor_id: Some("PrShop".to_owned()),
                ..spot
            },
        );
        s.ref_bases.insert(key(R_SHOP), key(MARKER));
        let mut errand = travel("PrErrand", R_SHOP, None);
        errand.package_type = package_type;
        errand.schedule = (hours > 0).then_some((-1, -1, 0, -1, hours));
        if package_type == 1 {
            errand.location = None;
            errand.target = Some(SourceTarget {
                target_type: 0,
                form: Some(key(R_FARMER)),
                value: 0,
                count: 128,
            });
        }
        if let Some(ends) = ends {
            errand.events = vec![
                (
                    PackageEvent::Begin,
                    Some(body("set PrBegins to PrBegins + 1\n")),
                ),
                (PackageEvent::End, Some(body(ends))),
            ];
        }
        s.packages.insert(key(P_ERRAND), errand);
        let mut stay = travel("PrStay", R_SHOP, None);
        stay.location = Some(SourceLocation {
            location_type: 2,
            form: None,
            value: 0,
            radius: 0,
        });
        s.packages.insert(key(P_STAY), stay);
        let quest = s.quests.get_mut(&key(QUEST)).expect("the quest");
        for (index, script) in [
            (20, "PrDocRef.AddScriptPackage PrErrand"),
            (21, "PrDocRef.RemoveScriptPackage"),
            (22, "PrDocRef.AddScriptPackage PrStay"),
            (23, "PrDocRef.AddScriptPackage PrBedPackage"),
        ] {
            quest.stages.push(SourceStage {
                index,
                entries: vec![SourceLogEntry {
                    flags: 0,
                    conditions: Vec::new(),
                    text: None,
                    script: Some(body(script)),
                    next_quest: None,
                }],
            });
        }
        slice
            .placement
            .objects
            .push(placed(MAP_A, R_SHOP, MARKER, SHOP_HEX, None));
    })
}

/// The errand counts its ends.
fn counting_town() -> &'static Town {
    static TOWN: OnceLock<Town> = OnceLock::new();
    TOWN.get_or_init(|| errand_town(Some("set PrEnds to PrEnds + 1\n")))
}

/// The errand runs no script at all.
fn plain_errand_town() -> &'static Town {
    static TOWN: OnceLock<Town> = OnceLock::new();
    TOWN.get_or_init(|| errand_town(None))
}

impl Run {
    /// The doctor at night at home on A, on her way to bed.
    fn on_errands(town: &'static Town) -> Self {
        let mut run = Run::in_town(town, INSTANCES, 20);
        run.enter(MAP_A);
        run.doc_ticks(2);
        assert_eq!(run.slot(), 2);
        run
    }

    /// Ticks of the doctor on A, ten game ticks apart.
    fn doc_ticks(&mut self, n: usize) {
        for _ in 0..n {
            self.world.game_time += 10;
            self.ticks_of(DOC, MAP_A, 1, 1);
        }
    }

    fn doc_local(&self, local: usize) -> i32 {
        self.critters[&(DOC, MAP_A, 1)].1[local]
    }

    /// The slot the doctor on A has selected.
    fn slot(&self) -> i32 {
        self.doc_local(L_PKG)
    }

    /// The slot a script holds her to, by the bus.
    fn held(&self) -> i32 {
        use transpile::package_bus::{bits, bus_global};
        (self.global(&bus_global(&key(R_DOC))) & bits::SCRIPT_MASK) / bits::SCRIPT_UNIT
    }

    fn counted(&self, id: u32) -> i32 {
        self.global(&SimId::of(SimKind::Global, &key(id)))
    }

    fn doc_at(&mut self, hex: u32) {
        self.obj_mut(MAP_A, 1).hex = hex as i32;
    }
}

/// A journey a script gives is over when she arrives: she is let go and
/// goes back to her own list (contracts 14.81).
#[test]
fn a_journey_a_script_gave_is_let_go_at_its_end() {
    for town in [counting_town(), plain_errand_town()] {
        let mut run = Run::on_errands(town);
        // The other errand has no script that could count.
        let counts = std::ptr::eq(town, counting_town());
        let events = |run: &Run| {
            if counts {
                (run.counted(BEGINS), run.counted(ENDS))
            } else {
                (0, 0)
            }
        };
        let once = i32::from(counts);
        run.stage(20);
        run.doc_ticks(2);
        assert_eq!((run.slot(), run.held()), (3, 3));
        assert_eq!(run.moves().last(), Some(&(SHOP_HEX as i32)));
        // On her way, however long it takes, and over a short absence of
        // the player with a saved map, it holds.
        for n in 0..40 {
            run.doc_at(BED_HEX + n % 2);
            run.doc_ticks(1);
        }
        assert_eq!((run.slot(), run.held()), (3, 3));
        let away = |run: &mut Run, ticks: i32| {
            run.enter(MAP_B);
            run.world.game_time += ticks;
            run.world.restoring = true;
            run.enter(MAP_A);
            run.world.restoring = false;
            run.doc_ticks(2);
        };
        away(&mut run, 10);
        assert_eq!((run.slot(), run.held()), (3, 3));
        assert_eq!(events(&run), (once, 0));
        // There.
        run.doc_at(SHOP_HEX);
        run.doc_ticks(2);
        assert_eq!((run.slot(), run.held()), (2, 0));
        assert_eq!(run.doc_local(L_SCRIPTPKG), 0);
        assert_eq!(run.moves().last(), Some(&(BED_HEX as i32)));
        run.doc_ticks(100);
        assert_eq!((run.slot(), run.held()), (2, 0));
        assert_eq!(events(&run), (once, once));
        // A long absence: she is there when the player comes back.
        run.doc_at(BED_HEX);
        run.stage(20);
        run.doc_ticks(2);
        assert_eq!((run.slot(), run.held()), (3, 3));
        away(&mut run, 5_000);
        assert_eq!(run.obj(MAP_A, 1).hex, SHOP_HEX as i32);
        run.doc_ticks(1);
        assert_eq!((run.slot(), run.held()), (2, 0));
        assert_eq!(events(&run), (2 * once, 2 * once));
    }
}

/// The doctor at night at home on A, whose own script sends her on an errand
/// to the lab's map once the quest says so.
fn town_of_her_own_accord() -> &'static Town {
    static TOWN: OnceLock<Town> = OnceLock::new();
    TOWN.get_or_init(|| {
        changed_town(|s, _| {
            for (id, sig, name) in [(P_ERRAND, "PACK", "PrErrand"), (ENDS, "GLOB", "PrGo")] {
                s.names.push(SourceName {
                    form: key(id),
                    sig: sig.to_owned(),
                    editor_id: name.to_owned(),
                });
            }
            s.names.sort();
            s.globals.insert(
                key(ENDS),
                SourceGlobal {
                    editor_id: Some("PrGo".to_owned()),
                    kind: 's',
                    value: 0.0,
                },
            );
            s.packages
                .insert(key(P_ERRAND), travel("PrErrand", R_LAB, None));
            s.scripts.get_mut(&key(DOC_SCRIPT)).expect("hers").body = body(
                "scn PrDocScript\nbegin OnLoad\nif GetStage PrQuest >= 100\nendif\nend\n\
                 begin GameMode\nif PrGo == 1\nset PrGo to 0\n\
                 AddScriptPackage PrErrand\nendif\nend\n",
            );
            let quest = s.quests.get_mut(&key(QUEST)).expect("the quest");
            quest.stages.push(SourceStage {
                index: 20,
                entries: vec![SourceLogEntry {
                    flags: 0,
                    conditions: Vec::new(),
                    text: None,
                    script: Some(body("set PrGo to 1")),
                    next_quest: None,
                }],
            });
        })
    })
}

/// The seconds a `GameMode` block counts are those the player is there
/// (contracts 14.215): an absence, however long, is not among them.
#[test]
fn a_timer_of_seconds_stands_still_while_the_player_is_away() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| {
        changed_town(|s, _| {
            s.names.push(SourceName {
                form: key(ENDS),
                sig: "GLOB".to_owned(),
                editor_id: "PrWaited".to_owned(),
            });
            s.names.sort();
            s.globals.insert(
                key(ENDS),
                SourceGlobal {
                    editor_id: Some("PrWaited".to_owned()),
                    kind: 's',
                    value: 0.0,
                },
            );
            s.scripts.get_mut(&key(DOC_SCRIPT)).expect("hers").body = body(
                "scn PrDocScript\nbegin OnLoad\nif GetStage PrQuest >= 100\nendif\nend\n\
                 begin GameMode\nset PrWaited to PrWaited + GetSecondsPassed\nend\n",
            );
        })
    });
    // At night she is on A, shown.
    let mut run = Run::in_town(town, INSTANCES, 20);
    run.enter(MAP_A);
    run.doc_ticks(5);
    let before = run.counted(ENDS);
    assert!(
        (3..=5).contains(&before),
        "{before} of the 5 s she was seen"
    );
    // Three minutes away.
    run.enter(MAP_B);
    run.world.game_time += 1_800;
    run.world.restoring = true;
    run.enter(MAP_A);
    run.world.restoring = false;
    run.doc_ticks(4);
    let more = run.counted(ENDS) - before;
    assert!((3..=4).contains(&more), "{more} of the 4 s since the entry");
}

/// A package a person gives himself on one map moves his copy on the
/// package's map, as one another program gives him does (contracts 14.210).
#[test]
fn a_package_she_gives_herself_reaches_her_copy() {
    // Without it she is not in the lab at night.
    let mut run = Run::in_town(town_of_her_own_accord(), INSTANCES, 20);
    run.enter(MAP_A);
    run.doc_ticks(2);
    run.enter(MAP_B);
    run.ticks_of(DOC, MAP_B, 1, 2);
    assert!(run.hidden(MAP_B, 1));

    let mut run = Run::in_town(town_of_her_own_accord(), INSTANCES, 20);
    run.enter(MAP_A);
    run.doc_ticks(2);
    run.stage(20);
    run.doc_ticks(2);
    assert_ne!(run.held(), 0, "her copies can read it");
    run.enter(MAP_B);
    for _ in 0..20 {
        run.world.game_time += 100;
        run.ticks_of(DOC, MAP_B, 1, 1);
    }
    assert!(!run.hidden(MAP_B, 1));
}

/// The errand with a duration of two hours.
fn long_errand_town(ends: &'static str) -> Town {
    errand_town_with(6, Some(ends), 2)
}

/// A journey with a duration ends at its goal, but she stays there for its
/// hours, or until a script takes it away (contracts 14.220).
#[test]
fn who_is_sent_somewhere_for_two_hours_stays_two_hours() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| long_errand_town("set PrEnds to PrEnds + 1\n"));
    let there = || {
        let mut run = Run::on_errands(town);
        run.stage(20);
        run.doc_ticks(2);
        run.doc_at(SHOP_HEX);
        run.doc_ticks(3);
        assert_eq!((run.slot(), run.held(), run.counted(ENDS)), (3, 3, 1));
        run
    };
    let mut run = there();
    // Nearly two hours, and over the player's absence.
    run.world.game_time += HOUR;
    run.doc_ticks(3);
    assert_eq!((run.slot(), run.held()), (3, 3));
    run.enter(MAP_B);
    run.world.game_time += HOUR - 1_000;
    run.world.restoring = true;
    run.enter(MAP_A);
    run.world.restoring = false;
    run.doc_ticks(3);
    assert_eq!((run.slot(), run.held(), run.counted(ENDS)), (3, 3, 1));
    // Then she goes back to her own day.
    run.world.game_time += 1_000;
    run.doc_ticks(2);
    assert_eq!((run.slot(), run.held(), run.counted(ENDS)), (2, 0, 1));

    // The script that sent her takes it away.
    let mut run = there();
    run.stage(21);
    run.doc_ticks(2);
    assert_eq!((run.slot(), run.held()), (2, 0));
    // And may send her again.
    run.doc_at(BED_HEX);
    run.stage(20);
    run.doc_ticks(2);
    run.doc_at(SHOP_HEX);
    run.doc_ticks(2);
    assert_eq!((run.slot(), run.held(), run.counted(ENDS)), (3, 3, 2));
}

/// Whom a script sends to the next map comes in by the door while the way
/// from it takes, and stands at the place after that (contracts 14.221).
#[test]
fn whom_a_script_sends_next_door_is_met_at_the_door() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| {
        changed_town(|s, slice| {
            s.door_pairs.insert(key(0x301), key(0x302));
            // A second door to A, nearer to the spot: not the one she takes.
            let doors = slice.exits.get_mut(MAP_B).expect("the doors of B");
            doors.push(door(MAP_B, 5, SPOT_HEX + 3, MAP_A));
            slice.walkable.insert(
                MAP_B.to_owned(),
                vec![transpile::ir::WalkMask {
                    elevation: 0,
                    hexes: (10_000..16_000).collect(),
                }],
            );
            s.names.push(SourceName {
                form: key(P_ERRAND),
                sig: "PACK".to_owned(),
                editor_id: "PrErrand".to_owned(),
            });
            s.names.sort();
            s.packages
                .insert(key(P_ERRAND), travel("PrErrand", R_SPOT, None));
            let quest = s.quests.get_mut(&key(QUEST)).expect("the quest");
            quest.stages.push(SourceStage {
                index: 20,
                entries: vec![SourceLogEntry {
                    flags: 0,
                    conditions: Vec::new(),
                    script: Some(body("PrDocRef.AddScriptPackage PrErrand")),
                    text: None,
                    next_quest: None,
                }],
            });
        })
    });
    // Her rows: she leaves A by its door and comes into B by the other side.
    let doc = &town.module.runs[&key(DOC)];
    let slot = doc
        .slots
        .iter()
        .find(|s| s.script_only)
        .expect("the errand");
    let [a, b] = slot.presence.as_slice() else {
        panic!("{:?}", slot.presence)
    };
    assert!(a.sent && a.ways_in.is_empty() && !b.sent);
    let [way] = b.ways_in.as_slice() else {
        panic!("{:?}", b.ways_in)
    };
    assert_eq!((way.from.as_str(), way.at.hex), (MAP_A, DOOR_BA));
    let way = way.ticks as i32;
    assert!(way > 0 && way % 5 == 0, "{way}");
    // Her own packages have none.
    assert!(
        doc.slots
            .iter()
            .filter(|s| !s.script_only)
            .flat_map(|s| &s.presence)
            .all(|r| !r.sent && r.ways_in.is_empty())
    );

    let sent = || {
        let mut run = Run::in_town(town, &[(DOC, MAP_A, 1), (DOC, MAP_B, 1)], 20);
        run.enter(MAP_A);
        run.tick(DOC, MAP_A);
        assert!(!run.hidden(MAP_A, 1));
        run.obj_mut(MAP_A, 1).hex = DOOR_AB as i32;
        run.stage(20);
        run.tick(DOC, MAP_A);
        run.tick(DOC, MAP_A);
        assert!(run.hidden(MAP_A, 1), "through the door");
        run
    };
    // At her heels.
    let mut run = sent();
    run.world.game_time += way - 1;
    run.enter(MAP_B);
    assert!(!run.hidden(MAP_B, 1));
    assert_eq!(run.obj(MAP_B, 1).hex, DOOR_BA as i32, "at the door from A");
    run.world.transcript.clear();
    run.tick(DOC, MAP_B);
    assert_eq!(run.moves(), vec![SPOT_HEX as i32]);
    // Later.
    let mut run = sent();
    run.world.game_time += way + 100;
    run.enter(MAP_B);
    assert_eq!(run.obj(MAP_B, 1).hex, SPOT_HEX as i32, "at her place");
}

/// One whose `End` event starts her anew does not stay.
#[test]
fn whose_journey_ends_with_a_reset_does_not_stay() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| long_errand_town("ResetAI\nset PrEnds to PrEnds + 1\n"));
    let mut run = Run::on_errands(town);
    run.stage(20);
    run.doc_ticks(2);
    run.doc_at(SHOP_HEX);
    run.doc_ticks(3);
    assert_eq!((run.slot(), run.held(), run.counted(ENDS)), (2, 0, 1));
}

/// The package its `End` event gives next is not let go with it.
#[test]
fn what_the_end_of_a_package_gives_next_is_kept() {
    static TOWN: OnceLock<Town> = OnceLock::new();
    let town = TOWN.get_or_init(|| errand_town(Some("PrDocRef.AddScriptPackage PrStay\n")));
    let mut run = Run::on_errands(town);
    run.stage(20);
    run.doc_ticks(1);
    run.doc_at(SHOP_HEX);
    run.doc_ticks(2);
    assert_eq!((run.slot(), run.held()), (4, 4));
}

/// A journey to where she is means "stay": it has no end.
#[test]
fn a_journey_to_where_she_is_holds_until_it_is_taken_away() {
    let mut run = Run::on_errands(counting_town());
    run.doc_at(BED_HEX + 7);
    run.stage(22);
    run.doc_ticks(1);
    let walked = run.moves().len();
    run.doc_ticks(200);
    assert_eq!((run.slot(), run.held()), (4, 4));
    assert_eq!(run.moves().len(), walked, "she stays");
    run.stage(21);
    run.doc_ticks(1);
    assert_eq!((run.slot(), run.held()), (2, 0));
}

/// A script that gives the same package all the time holds her there, with
/// no change and no event in every tick, and lets go when it stops.
#[test]
fn the_same_package_given_all_the_time_holds_without_end() {
    // Every tick, and every five seconds.
    for period in [1, 5] {
        let mut run = Run::on_errands(counting_town());
        run.stage(20);
        run.doc_ticks(1);
        run.doc_at(SHOP_HEX);
        let mut changes = 0;
        let mut last = run.slot();
        for n in 0..300 {
            if n % period == 0 {
                run.stage(20);
            }
            run.doc_ticks(1);
            changes += i32::from(run.slot() != last);
            last = run.slot();
        }
        assert_eq!((run.slot(), run.held()), (3, 3), "period {period}");
        assert!(changes <= 2, "period {period}: {changes} changes");
        let events = (run.counted(BEGINS), run.counted(ENDS));
        assert_eq!(events, (1, 1), "period {period}");
        // Nobody gives it any more.
        run.doc_ticks(12);
        assert_eq!((run.slot(), run.held()), (2, 0), "period {period}");
        run.doc_ticks(50);
        assert_eq!((run.slot(), run.held()), (2, 0));
    }
}

#[test]
fn a_package_held_again_goes_at_once_when_it_is_taken_away() {
    let mut run = Run::on_errands(counting_town());
    run.stage(20);
    run.doc_ticks(1);
    run.doc_at(SHOP_HEX);
    for _ in 0..5 {
        run.stage(20);
        run.doc_ticks(1);
    }
    assert_eq!((run.slot(), run.held()), (3, 3));
    run.stage(21);
    run.doc_ticks(1);
    assert_eq!((run.slot(), run.held()), (2, 0));
}

/// Given again later, or after another one, it is a new errand.
#[test]
fn a_package_given_again_later_runs_again() {
    let mut run = Run::on_errands(counting_town());
    for n in 1..=2 {
        run.stage(20);
        run.doc_ticks(1);
        run.doc_at(SHOP_HEX);
        run.doc_ticks(2);
        assert_eq!((run.slot(), run.held()), (2, 0));
        assert_eq!((run.counted(BEGINS), run.counted(ENDS)), (n, n));
        run.doc_at(BED_HEX);
        run.doc_ticks(20);
    }
    // Right after the end of another one.
    run.stage(22);
    run.doc_ticks(1);
    run.stage(20);
    run.doc_ticks(1);
    run.doc_at(SHOP_HEX);
    run.doc_ticks(2);
    assert_eq!((run.counted(BEGINS), run.counted(ENDS)), (3, 3));
}

/// A package of her own list that a script also gives has its end only
/// while the script holds it.
#[test]
fn a_package_of_her_own_ends_only_when_a_script_gave_it() {
    let mut run = Run::on_errands(counting_town());
    let done = |run: &Run| run.doc_local(7) & 256 != 0;
    run.doc_at(BED_HEX);
    run.doc_ticks(3);
    assert!(!done(&run), "her own bed has no end");
    run.stage(23);
    run.doc_ticks(2);
    assert_eq!((run.slot(), run.held()), (2, 0));
    assert!(done(&run));
}

/// What has no end holds until a script takes it away: following someone,
/// guarding a place, staying around one.
#[test]
fn a_package_without_an_end_is_not_let_go() {
    static TOWNS: [OnceLock<Town>; 3] = [const { OnceLock::new() }; 3];
    for (town, package_type) in TOWNS.iter().zip([1, 14, 12]) {
        let town = town.get_or_init(|| errand_town_of(package_type, None));
        let mut run = Run::on_errands(town);
        run.stage(20);
        run.doc_ticks(1);
        run.doc_at(SHOP_HEX);
        run.doc_ticks(200);
        assert_eq!((run.slot(), run.held()), (3, 3), "type {package_type}");
        run.stage(21);
        run.doc_ticks(1);
        assert_eq!((run.slot(), run.held()), (2, 0), "type {package_type}");
    }
}

// ---- a trigger looks again when somebody appears (contracts 14.119) ----

const CHIME: u32 = 0x140;
const CHIME_SCRIPT: u32 = 0x141;
const R_CHIME: u32 = 0x240;
const CAME: u32 = 0x142;
const WENT: u32 = 0x143;

/// The doortown with a trigger volume on B, around `hex`, that counts the
/// comings and goings of the person `who` names.
fn chime_town(hex: u32, who: &str) -> Town {
    let (mut s, mut slice) = town_source(true);
    for (id, sig, name) in [
        (CHIME, "ACTI", "PrChime"),
        (CHIME_SCRIPT, "SCPT", "PrChimeScript"),
        (R_CHIME, "REFR", "PrChimeRef"),
        (CAME, "GLOB", "PrCame"),
        (WENT, "GLOB", "PrWent"),
    ] {
        s.names.push(SourceName {
            form: key(id),
            sig: sig.to_owned(),
            editor_id: name.to_owned(),
        });
    }
    s.names.sort();
    for (id, name) in [(CAME, "PrCame"), (WENT, "PrWent")] {
        s.globals.insert(
            key(id),
            SourceGlobal {
                editor_id: Some(name.to_owned()),
                kind: 's',
                value: 0.0,
            },
        );
    }
    let mut chime_ref = s.refs[&key(R_LAB)].clone();
    chime_ref.editor_id = Some("PrChimeRef".to_owned());
    chime_ref.base = Some(key(CHIME));
    s.refs.insert(key(R_CHIME), chime_ref);
    s.ref_bases.insert(key(R_CHIME), key(CHIME));
    s.bases.insert(
        key(CHIME),
        SourceBase {
            sig: "ACTI".to_owned(),
            editor_id: Some("PrChime".to_owned()),
            script: Some(key(CHIME_SCRIPT)),
        },
    );
    s.base_scripts.insert(key(CHIME), key(CHIME_SCRIPT));
    s.scripts.insert(
        key(CHIME_SCRIPT),
        SourceScript {
            editor_id: Some("PrChimeScript".to_owned()),
            script_type: 0,
            body: body(&format!(
                "scn PrChimeScript\n\
                 begin OnTriggerEnter {who}\n\
                 set PrCame to PrCame + 1\n\
                 end\n\
                 begin OnTriggerLeave {who}\n\
                 set PrWent to PrWent + 1\n\
                 end\n"
            )),
        },
    );
    let mut objects = slice.placement.objects.clone();
    let mut chime = placed(MAP_B, R_CHIME, CHIME, hex, None);
    chime.kind = PlacedKind::Scenery;
    chime.trigger = Some(2);
    objects.push(chime);
    slice.placement = Placement::new(objects);
    slice.placement.sort();
    let module = transpile::build_module(&s, &slice, &SimConfig::default()).expect("builds");
    let mut facts = LowerFacts::of_slice(&slice);
    facts
        .base_scripts
        .insert(key(CHIME), SimId::of(SimKind::Script, &key(CHIME_SCRIPT)));
    let out = transpile::lower_layer(
        &module,
        &facts,
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .expect("lowers");
    for (path, bytes) in out
        .lowered
        .files
        .iter()
        .filter(|(p, _)| p.ends_with(".int"))
    {
        assert_program_ok(path, bytes);
    }
    Town { module, facts, out }
}

/// The chime town running, with the volume's own instance.
struct Chimes {
    run: Run,
    chime: Instance,
    locals: Vec<i32>,
}

impl Chimes {
    fn at(town: &'static Town, hour: i32) -> Self {
        let mut run = Run::in_town(town, INSTANCES, hour);
        let plan = program(town, "trigger", Some(key(R_CHIME).to_string())).expect("the volume");
        run.world.map_index = number(MAP_B) as i32;
        run.world.locals = vec![0; plan.local_vars as usize];
        let chime = Instance::load(&plan.stem, bytes(town, plan), &mut run.world);
        let locals = std::mem::take(&mut run.world.locals);
        Self { run, chime, locals }
    }

    fn chime(&mut self, procedure: &str) {
        std::mem::swap(&mut self.run.world.locals, &mut self.locals);
        self.run.world.self_obj = 0;
        self.run.world.source_obj = 0;
        self.chime.call(&mut self.run.world, procedure);
        std::mem::swap(&mut self.run.world.locals, &mut self.locals);
    }

    /// The player enters B; the volume looks before anybody there has
    /// judged whether he is shown.
    fn enter(&mut self) {
        self.run.world.map_index = number(MAP_B) as i32;
        self.chime("map_enter_p_proc");
        self.run.enter(MAP_B);
    }

    /// The map updates asked for, the volume first in each. How many.
    fn asked(&mut self) -> u32 {
        let mut n = 0;
        while std::mem::take(&mut self.run.world.map_update_requests) > 0 {
            n += 1;
            assert!(n < 5, "updates without an end");
            self.chime("map_update_p_proc");
            self.run.update(MAP_B);
        }
        n
    }

    /// Ticks of the doctor's copy, with the updates asked for. How many.
    fn ticks(&mut self, n: usize) -> u32 {
        (0..n)
            .map(|_| {
                self.run.world.game_time += 10;
                self.run.ticks_of(DOC, MAP_B, 1, 1);
                self.asked()
            })
            .sum()
    }

    fn count(&self) -> (i32, i32) {
        let of = |id| self.run.global(&SimId::of(SimKind::Global, &key(id)));
        (of(CAME), of(WENT))
    }
}

fn lab_chimes(hour: i32) -> Chimes {
    static TOWN: OnceLock<Town> = OnceLock::new();
    Chimes::at(TOWN.get_or_init(|| chime_town(LAB_HEX, "PrDocRef")), hour)
}

fn spot_chimes(hour: i32) -> Chimes {
    static TOWN: OnceLock<Town> = OnceLock::new();
    Chimes::at(TOWN.get_or_init(|| chime_town(SPOT_HEX, "PrDocRef")), hour)
}

#[test]
fn a_copy_shown_at_map_entry_is_seen_by_the_trigger_at_once_and_once() {
    let mut b = lab_chimes(10);
    b.enter();
    assert_eq!(b.count(), (0, 0), "the volume looked before she was shown");
    assert!(!b.run.hidden(MAP_B, 1));
    b.asked();
    assert_eq!(b.count(), (1, 0), "she is here");
    // Shown by every evaluation from now on: nothing more is asked for.
    assert_eq!(b.ticks(80), 0);
    b.chime("map_update_p_proc");
    assert_eq!(b.count(), (1, 0), "one entry");
}

#[test]
fn a_copy_that_stays_hidden_asks_for_nothing_and_does_not_count() {
    let mut b = lab_chimes(20);
    b.enter();
    assert!(b.run.hidden(MAP_B, 1), "by night she is at home");
    assert_eq!(b.asked(), 0);
    assert_eq!(b.ticks(80), 0);
    b.chime("map_update_p_proc");
    assert_eq!(b.count(), (0, 0));
}

/// By day she is on B; on A her group is on and shows her own instance,
/// and her packages hide it again, at every update: one that ends as it
/// began asks for no other.
#[test]
fn an_update_that_shows_and_hides_again_asks_for_no_other() {
    let mut b = lab_chimes(10);
    b.run.enter(MAP_A);
    b.run.tick(DOC, MAP_A);
    assert_eq!(b.run.global(&group_global()), 1);
    assert!(b.run.hidden(MAP_A, 1));
    b.run.world.map_update_requests = 0;
    b.run.update(MAP_A);
    assert!(b.run.hidden(MAP_A, 1));
    assert_eq!(b.run.world.map_update_requests, 0);
}

#[test]
fn a_copy_shown_outside_the_trigger_does_not_count() {
    let mut b = spot_chimes(10);
    b.enter();
    b.asked();
    b.ticks(40);
    assert!(!b.run.hidden(MAP_B, 1));
    assert_eq!(b.count(), (0, 0));
}

#[test]
fn somebody_moved_into_a_trigger_is_seen_at_once_and_once() {
    let mut b = spot_chimes(10);
    b.enter();
    b.asked();
    b.run.stage(10);
    assert_eq!(b.run.obj(MAP_B, 1).hex, SPOT_HEX as i32);
    assert!(b.asked() > 0, "the move asks");
    assert_eq!(b.count(), (1, 0));
    assert_eq!(b.ticks(5), 0);
    assert_eq!(b.count(), (1, 0));
}

/// On a map loaded from its saved state the engine takes no visibility
/// until the load has ended.
#[test]
fn an_entry_is_one_entry_over_saving_and_loading() {
    // She was seen here; the map comes back as it was left.
    let mut b = lab_chimes(10);
    b.enter();
    b.asked();
    assert_eq!(b.count(), (1, 0));
    b.run.world.restoring = true;
    b.enter();
    b.run.world.restoring = false;
    b.asked();
    b.ticks(40);
    assert_eq!(b.count(), (1, 0), "seen before the save: no second entry");
    // Saved while she was hidden, loaded when she is due.
    let mut b = lab_chimes(20);
    b.enter();
    b.asked();
    assert_eq!(b.count(), (0, 0));
    b.run.world.game_time = (24 + 10) * HOUR;
    b.run.world.restoring = true;
    b.enter();
    b.asked();
    assert!(b.run.hidden(MAP_B, 1), "nothing shows during the load");
    assert_eq!(b.count(), (0, 0));
    b.run.world.restoring = false;
    b.ticks(40);
    assert!(!b.run.hidden(MAP_B, 1));
    assert_eq!(b.count(), (1, 0), "shown after the load: one entry");
}

#[test]
fn only_somebody_a_trigger_waits_for_asks() {
    // Two towns that differ only in whom the volume names: the farmer's
    // program is the same in both, those of the two it names are not.
    let doc = chime_town(LAB_HEX, "PrDocRef");
    let nomad = chime_town(LAB_HEX, "PrNomadRef");
    let of = |town: &Town, base: u32| {
        let plan = town
            .out
            .plan
            .programs
            .iter()
            .find(|p| p.kind == "critter" && p.owner == key(base).to_string())
            .expect("a program");
        town.out.lowered.files[&format!("scripts/{}.int", plan.stem)].clone()
    };
    for (base, asks) in [(DOC, true), (FARMER, false), (NOMAD, true)] {
        assert_eq!(of(&doc, base) != of(&nomad, base), asks, "{base:x}");
    }
}

// ---- people dead from the start (`transpile::bodies`, contracts 14.88) ----

/// Another of the doctor's base, dead from the start, on B.
const R_FALLEN: u32 = 0x2f0;

/// What the doctor's `OnActivate` says beside counting: nothing, or that
/// she may be searched.
fn body_scripts(s: &mut SimSource, slice: &mut SimSlice, activate: &str) {
    death_scripts(s, slice);
    let script = s.scripts.get_mut(&key(DOC_SCRIPT)).expect("a script");
    let vars = script.body.vars.clone();
    let source = format!(
        "scn PrDocScript\nshort Mine\n\
         begin OnActivate\nset PrQuest.Asked to PrQuest.Asked + 1\n{activate}\nend\n\
         begin OnLoad\nset PrQuest.Early to PrQuest.Early + 1\nend\n\
         begin GameMode\nset PrQuest.Act to 10 + GetDead\nSetActorValue Health 75\nend\n\
         begin OnDeath\nset PrQuest.Deaths to PrQuest.Deaths + 1\nend\n\
         begin OnHit\nset PrQuest.Hits to PrQuest.Hits + 1\nend\n\
         begin OnStartCombat\nset PrQuest.After to 99\nend\n"
    );
    script.body = SourceBody {
        vars,
        ..body(&source)
    };
}

/// The doortown where the doctor lies dead on A from the start.
fn body_town(activate: &'static str) -> Town {
    changed_town(|s, slice| {
        body_scripts(s, slice, activate);
        lay_the_doctor_down(slice);
    })
}

fn lay_the_doctor_down(slice: &mut SimSlice) {
    let doctor = key(R_DOC);
    let mut objects = slice.placement.objects.clone();
    objects.retain(|o| o.reference.as_ref() != Some(&doctor) || !o.presence);
    for o in objects.iter_mut() {
        o.body = o.reference.as_ref() == Some(&doctor);
    }
    slice.placement = Placement::new(objects);
}

const BODY_INSTANCES: &[(u32, &str, u32)] =
    &[(DOC, MAP_A, 1), (FARMER, MAP_A, 2), (NOMAD, MAP_B, 2)];

fn beside_the_body(town: &'static Town) -> Run {
    let mut run = Run::in_town(town, BODY_INSTANCES, 9);
    run.obj_mut(MAP_A, 1).dead = true;
    run
}

fn silent_body() -> &'static Town {
    static TOWN: OnceLock<Town> = OnceLock::new();
    TOWN.get_or_init(|| body_town(""))
}

#[test]
fn a_body_is_dead_to_every_script_from_the_first_moment() {
    let town = silent_body();
    assert_eq!(town.module.bodies.people.len(), 1);
    assert!(town.module.bodies.bases.contains(&key(DOC)));
    // Before any map of the game was entered.
    let run = beside_the_body(town);
    assert_eq!(run.global(&dead_global()), 1);
    // The counter-check: the same person alive.
    assert_eq!(
        Run::in_town(death_town(), INSTANCES, 9).global(&dead_global()),
        0
    );
}

#[test]
fn a_kill_of_a_body_is_nothing() {
    let mut run = beside_the_body(silent_body());
    run.enter(MAP_A);
    run.stage(30);
    run.timers();
    run.critter(DOC, MAP_A, "destroy_p_proc");
    assert!(run.world.killed.is_empty(), "{:?}", run.world.killed);
    assert_eq!((run.told("Deaths"), run.told("Hits")), (0, 0));
    // The killer's next line runs as ever.
    assert_eq!(run.told("After"), 1);
}

#[test]
fn a_body_keeps_its_script_and_goes_nowhere() {
    let town = silent_body();
    let mut run = beside_the_body(town);
    run.enter(MAP_A);
    let moves = run.moves().len();
    for _ in 0..5 {
        run.world.game_time += 20;
        run.ticks_of(DOC, MAP_A, 1, 1);
    }
    // `OnLoad` once, `GameMode` with a true `GetDead`.
    assert_eq!((run.told("Early"), run.told("Act")), (1, 11));
    assert_eq!(run.moves().len(), moves);
    assert!(!run.hidden(MAP_A, 1));
    // No health given back: the engine would take it for alive.
    assert!(run.world.damaged.is_empty());
    assert_eq!(run.obj(MAP_A, 1).hurt, 0);
    let plan = program(town, "critter", Some(key(DOC).to_string())).expect("a program");
    let mut world = World::new(town.module.globals.len(), 32);
    world.locals = vec![0; plan.local_vars as usize];
    let instance = Instance::load(&plan.stem, bytes(town, plan), &mut world);
    for none in [
        "talk_p_proc",
        "combat_p_proc",
        "destroy_p_proc",
        "damage_p_proc",
    ] {
        assert!(!instance.has(none), "{none}");
    }
    assert!(instance.has("pickup_p_proc"));
}

/// The player searches the doctor's body: how often her `OnActivate` ran,
/// and whether the loot window stays shut.
fn search(town: &'static Town) -> (i32, bool) {
    let mut run = beside_the_body(town);
    run.enter(MAP_A);
    run.world.transcript.clear();
    run.world.source_obj = DUDE;
    run.critter(DOC, MAP_A, "pickup_p_proc");
    let shut = run.world.transcript.contains(&support::Event::Overrides);
    (run.told("Asked"), shut)
}

#[test]
fn searching_a_body_runs_on_activate_first() {
    static OPEN: OnceLock<Town> = OnceLock::new();
    // `OnActivate` without `Activate`: the block is all that happens.
    assert_eq!(search(silent_body()), (1, true));
    // With it, the search follows.
    assert_eq!(
        search(OPEN.get_or_init(|| body_town("Activate"))),
        (1, false)
    );
}

const BOX: u32 = 0x2f1;

/// A body whose `OnActivate` opens a menu of two buttons.
fn menu_body(activate: &str) -> Town {
    changed_town(|s, slice| {
        body_scripts(s, slice, activate);
        lay_the_doctor_down(slice);
        s.names.push(SourceName {
            form: key(BOX),
            sig: "MESG".to_owned(),
            editor_id: "PrBox".to_owned(),
        });
        s.names.sort();
        let button = |text: &str| (text.to_owned(), Vec::new());
        s.messages.insert(
            key(BOX),
            SourceMessage {
                editor_id: Some("PrBox".to_owned()),
                title: None,
                text: Some("A broken robot.".to_owned()),
                flags: 1,
                buttons: vec![button("Leave it"), button("Mend it")],
            },
        );
    })
}

/// The engine halts the program at the menu and looks for the override
/// there, not after the answer.
#[test]
fn a_menu_of_a_body_holds_the_search_back_before_it_opens() {
    static ALONE: OnceLock<Town> = OnceLock::new();
    static EITHER: OnceLock<Town> = OnceLock::new();
    static AFTER: OnceLock<Town> = OnceLock::new();
    let search = |town: &'static Town, act: Option<i32>| {
        let mut run = beside_the_body(town);
        run.enter(MAP_A);
        if let Some(value) = act {
            run.set_global(&told("Act"), value);
        }
        run.world.transcript.clear();
        run.world.overridden_at_reader.clear();
        run.world.reader_results = [2].into();
        run.world.source_obj = DUDE;
        run.critter(DOC, MAP_A, "pickup_p_proc");
        (
            run.world.overridden_at_reader.clone(),
            run.world.transcript.contains(&support::Event::Overrides),
        )
    };
    let alone = ALONE.get_or_init(|| menu_body("ShowMessage PrBox"));
    assert_eq!(search(alone, None), (vec![true], true));
    // The menu on one path, the search on the other.
    let either = EITHER
        .get_or_init(|| menu_body("if PrQuest.Act == 0\nShowMessage PrBox\nelse\nActivate\nendif"));
    assert_eq!(search(either, Some(0)), (vec![true], true));
    assert_eq!(search(either, Some(1)), (vec![], false));
    // `Activate` came first: the search is wanted.
    let after = AFTER.get_or_init(|| menu_body("Activate\nShowMessage PrBox"));
    assert_eq!(search(after, None), (vec![false], false));
}

/// Two `OnActivate` blocks open the same menu, one after the other. The
/// source's `ShowMessage` does not wait, so the player answers one.
#[test]
fn a_menu_two_blocks_of_one_event_open_is_shown_once() {
    static TWICE: OnceLock<Town> = OnceLock::new();
    let town = TWICE.get_or_init(|| {
        menu_body(
            "ShowMessage PrBox\nend\nbegin OnActivate\nShowMessage PrBox\nset PrQuest.Act to 7",
        )
    });
    let mut run = beside_the_body(town);
    run.enter(MAP_A);
    for _ in 0..2 {
        // Every activation shows it again, and the second block runs on.
        run.set_global(&told("Act"), 0);
        run.world.readers_opened.clear();
        run.world.reader_results = [2].into();
        run.world.source_obj = DUDE;
        run.critter(DOC, MAP_A, "pickup_p_proc");
        assert_eq!(run.world.readers_opened.len(), 1);
        assert_eq!(run.told("Act"), 7);
        // The button is the answer, not that of a second menu.
        assert_eq!(run.global(&SimId::button()), 1);
    }
}

/// One base, one of its people dead from the start: the living one keeps
/// the whole program, the body's instance of it does nothing.
#[test]
fn one_body_among_the_living_of_a_base() {
    static MIXED: OnceLock<Town> = OnceLock::new();
    let town = MIXED.get_or_init(|| {
        changed_town(|s, slice| {
            body_scripts(s, slice, "Activate");
            let fallen = key(R_FALLEN);
            let twin = s.refs[&key(R_DOC)].clone();
            s.refs.insert(fallen.clone(), twin);
            s.ref_bases.insert(fallen, key(DOC));
            let mut objects = slice.placement.objects.clone();
            let mut body = placed(MAP_B, R_FALLEN, DOC, 12_180, Some(9));
            body.body = true;
            objects.push(body);
            slice.placement = Placement::new(objects);
        })
    });
    let bodies = &town.module.bodies;
    assert!(bodies.people.contains(&key(R_FALLEN)) && bodies.bases.is_empty());
    let instances = [INSTANCES, &[(DOC, MAP_B, 9)]].concat();
    let mut run = Run::in_town(town, &instances, 2);
    run.obj_mut(MAP_B, 9).dead = true;
    let dead = |r: u32| SimId::new(SimKind::Ref, key(r), actor_sub::DEAD);
    assert_eq!(run.global(&dead(R_DOC)), 0);
    // The living one: her `GameMode` finds her alive, and she can die.
    run.enter(MAP_A);
    run.world.game_time += 20;
    run.ticks_of(DOC, MAP_A, 1, 1);
    assert_eq!(run.told("Act"), 10);
    run.stage(30);
    assert_eq!(run.world.killed, vec![(object(MAP_A, 1), 48)]);
    // The body: neither a step nor a block, but it can be searched.
    let mut run = Run::in_town(town, &instances, 9);
    run.obj_mut(MAP_B, 9).dead = true;
    run.enter(MAP_B);
    let before = (run.moves().len(), run.told("Act"));
    run.world.game_time += 20;
    run.ticks_of(DOC, MAP_B, 9, 3);
    assert_eq!((run.moves().len(), run.told("Act")), before);
    run.world.transcript.clear();
    run.world.source_obj = DUDE;
    run.critter_id(DOC, MAP_B, 9, "pickup_p_proc");
    assert_eq!(run.told("Asked"), 1);
    assert!(!run.world.transcript.contains(&support::Event::Overrides));
}

/// The posts of the merchant's round, one on each map: where they are, and
/// when the share of each is over. 100 seconds at each, and the way at 77
/// units a second; a second is 300 ticks of the game's clock.
const POSTS: [(u32, &str, [f64; 2]); 3] = [
    (R_BED, MAP_A, [0.0, 0.0]),
    (R_LAB, MAP_B, [7_700.0, 0.0]),
    (R_YARD, MAP_C, [7_700.0, 7_700.0]),
];
const POST_OVER: [i32; 3] = [60_000, 120_000, 192_426];

/// The doctor goes round the posts, the farmer follows her; both have an
/// object on every map.
fn merchant_town(change: impl FnOnce(&mut SimSource, &mut SimSlice)) -> &'static Town {
    Box::leak(Box::new(changed_town(|s, slice| {
        for (i, (post, _, at)) in POSTS.into_iter().enumerate() {
            let next = Some(key(POSTS[(i + 1) % 3].0));
            s.refs.get_mut(&key(post)).expect("the post").linked_ref = next.clone();
            for o in &mut slice.placement.objects {
                if o.reference == Some(key(post)) {
                    o.linked_ref = next.clone();
                }
            }
            s.patrol_points.insert(
                key(post),
                SourcePatrolPoint {
                    idle_time: 100.0,
                    topic: None,
                    script: None,
                    position: Some(SourcePosition { world: None, at }),
                },
            );
        }
        let mut round = travel("PrLabPackage", R_BED, None);
        round.package_type = 13;
        round.patrol_repeats = Some(true);
        s.packages.insert(key(P_LAB), round);
        s.packages.insert(
            key(P_YARD),
            SourcePackage {
                package_type: 1,
                location: None,
                target: Some(SourceTarget {
                    target_type: 0,
                    form: Some(key(R_DOC)),
                    value: 0,
                    count: 0,
                }),
                ..travel("PrYardPackage", R_YARD, None)
            },
        );
        let objects = &mut slice.placement.objects;
        let mut on_c = copy(MAP_C, R_DOC, DOC, YARD_HEX, 9);
        let hers = |o: &&PlacedObject| o.reference == Some(key(R_DOC));
        on_c.group = objects.iter().find(hers).expect("her").group.clone();
        objects.push(on_c);
        objects.push(copy(MAP_B, R_FARMER, FARMER, FARMER_ON_B, 7));
        change(s, slice);
    })))
}

const MERCHANTS: &[(u32, &str, u32)] = &[
    (DOC, MAP_A, 1),
    (DOC, MAP_B, 1),
    (DOC, MAP_C, 9),
    (FARMER, MAP_A, 2),
    (FARMER, MAP_B, 7),
    (FARMER, MAP_C, 1),
];

/// Who is shown on each map at game time `at`, the doctor and the farmer.
fn at_the_posts(run: &mut Run, at: i32) -> [[bool; 2]; 3] {
    [(MAP_A, 1, 2), (MAP_B, 1, 7), (MAP_C, 9, 1)].map(|(map, doc, farmer)| {
        run.world.game_time = at;
        run.enter(map);
        for base in [FARMER, DOC, FARMER] {
            run.tick(base, map);
        }
        [!run.hidden(map, doc), !run.hidden(map, farmer)]
    })
}

#[test]
fn a_merchant_and_who_follows_her_are_at_one_post_by_the_clock() {
    let town = merchant_town(|_, _| ());
    let run = town.module.runs.values().find(|r| r.base == key(DOC));
    let round = run
        .expect("hers")
        .slots
        .iter()
        .find_map(|s| s.round.as_ref());
    let until: Vec<i32> = round
        .expect("a round")
        .until
        .iter()
        .map(|t| *t as i32)
        .collect();
    assert_eq!(until, POST_OVER);
    let whole = POST_OVER[2];
    let mut run = Run::in_town(town, MERCHANTS, 0);
    for (at, post) in [
        (10, 0),
        (POST_OVER[0] - 1, 0),
        (POST_OVER[0], 1),
        (POST_OVER[1], 2),
        (whole - 1, 2),
        (whole, 0),
        // Many rounds later, at once.
        (50 * whole + POST_OVER[0] + 5, 1),
    ] {
        let mut wanted = [[false; 2]; 3];
        wanted[post] = [true; 2];
        assert_eq!(at_the_posts(&mut run, at), wanted, "at {at}");
        // The clock alone says it: the same for who comes only now.
        let mut fresh = Run::in_town(town, MERCHANTS, 0);
        assert_eq!(at_the_posts(&mut fresh, at), wanted, "at first at {at}");
    }
}

#[test]
fn a_merchant_does_not_leave_before_the_players_eyes() {
    let mut run = Run::in_town(merchant_town(|_, _| ()), MERCHANTS, 0);
    run.world.game_time = POST_OVER[0] + 10;
    run.enter(MAP_B);
    for _ in 0..6 {
        run.world.game_time += 40_000;
        run.tick(FARMER, MAP_B);
        let before = run.moves().len();
        run.tick(DOC, MAP_B);
        assert_eq!(run.moves().len(), before, "she stands");
        assert!(!run.hidden(MAP_B, 1) && !run.hidden(MAP_B, 7), "both stay");
    }
    // Gone when the player comes back, by the clock at C.
    let at = 2 * POST_OVER[2] + POST_OVER[1] + 1;
    assert_eq!(at_the_posts(&mut run, at)[1], [false; 2]);
    // Dead she goes nowhere.
    let presence = presence_global(&key(R_DOC));
    let before = run.global(&presence);
    run.set_global(&dead_global(), 1);
    run.world.game_time = 3 * POST_OVER[2] + 1;
    run.enter(MAP_A);
    assert_eq!(run.global(&presence), before);
}

/// The player buys at one post and sells there; the merchant met at the next
/// one has what is left, and the money.
#[test]
fn a_merchant_has_one_stock_for_all_the_posts() {
    const CAPS: i32 = 41;
    const AMMO: i32 = 29;
    let town = merchant_town(|s, slice| {
        // Somebody who can be talked to.
        let script = s.scripts.get_mut(&key(DOC_SCRIPT)).expect("hers");
        script
            .body
            .source
            .push_str("begin OnActivate\nActivate\nend\n");
        for o in &mut slice.placement.objects {
            if o.reference == Some(key(R_DOC)) {
                o.goods = vec![AMMO as u32, CAPS as u32];
            }
        }
    });
    let state = transpile::package_bus::stock_global(&key(R_DOC), 0);
    let mut run = Run::in_town(town, MERCHANTS, 0);
    run.world.makes_from = Some(9_000_000);
    let at_first = vec![AMMO, AMMO, AMMO, CAPS];
    for (map, id) in [(MAP_A, 1), (MAP_B, 1), (MAP_C, 9)] {
        run.obj_mut(map, id).inventory = at_first.clone();
    }
    // Nobody has traded: every copy is as it was made.
    assert_eq!(at_the_posts(&mut run, 10)[0], [true; 2]);
    assert_eq!(run.obj(MAP_A, 1).inventory, at_first);
    assert_eq!(run.global(&state), 0);
    // Two packs bought, for four caps.
    run.enter(MAP_A);
    run.critter(DOC, MAP_A, "talk_p_proc");
    run.obj_mut(MAP_A, 1).inventory = vec![AMMO, CAPS, CAPS, CAPS, CAPS, CAPS];
    run.tick(DOC, MAP_A);
    assert_eq!(run.global(&state), transpile::package_bus::stock::COUNTED);
    // On B at her time: two packs fewer, four caps more.
    // All three maps were left before, and load as they were saved.
    run.world.game_time = POST_OVER[0] + 1;
    run.world.restoring = true;
    run.enter(MAP_B);
    run.world.restoring = false;
    run.tick(DOC, MAP_B);
    assert_eq!(run.obj(MAP_B, 1).inventory, [AMMO, CAPS]);
    assert_eq!(run.world.given, [(object(MAP_B, 1), CAPS, 4)]);
    // Where she is not, nothing is touched.
    run.enter(MAP_C);
    run.tick(DOC, MAP_C);
    assert_eq!(run.obj(MAP_C, 9).inventory, at_first);
    // Back at a post where she stood before, and has sold elsewhere since:
    // that copy, too, has what the count says.
    for (n, held) in [(1, 4), (2, 2)] {
        run.set_global(&transpile::package_bus::stock_global(&key(R_DOC), n), held);
    }
    run.world.given.clear();
    run.world.restoring = true;
    run.enter(MAP_B);
    run.world.restoring = false;
    let given = [(object(MAP_B, 1), AMMO, 3), (object(MAP_B, 1), CAPS, 1)];
    // Also for a talk before her first tick; she gets it once.
    run.critter(DOC, MAP_B, "talk_p_proc");
    assert_eq!(run.world.given, given);
    // The test world's inventories do not take what is added: say it.
    run.obj_mut(MAP_B, 1).inventory = vec![AMMO, AMMO, AMMO, AMMO, CAPS, CAPS];
    run.tick(DOC, MAP_B);
    assert_eq!(run.world.given, given);
}

#[test]
fn a_beat_with_short_waits_hours_or_a_script_is_no_merchants_round() {
    type Change = fn(&mut SimSource, &mut SimSlice);
    let changes: [(&str, Change); 5] = [
        ("a short wait", |s, _| {
            s.patrol_points.get_mut(&key(R_LAB)).unwrap().idle_time = 59.0;
        }),
        ("hours", |s, _| {
            s.packages.get_mut(&key(P_LAB)).unwrap().schedule = Some((-1, -1, 0, 8, 10));
        }),
        ("a script", |s, _| {
            let point = s.patrol_points.get_mut(&key(R_LAB)).unwrap();
            point.script = Some(body("set PrQuest.Seen to 1"));
        }),
        ("an open chain", |s, slice| {
            s.refs.get_mut(&key(R_YARD)).unwrap().linked_ref = None;
            for o in &mut slice.placement.objects {
                if o.reference == Some(key(R_YARD)) {
                    o.linked_ref = None;
                }
            }
        }),
        ("a map without her", |_, slice| {
            let objects = &mut slice.placement.objects;
            objects.retain(|o| o.map != MAP_C || o.reference != Some(key(R_DOC)));
        }),
    ];
    for (what, change) in changes {
        let town = merchant_town(change);
        let mut slots = town.module.runs.values().flat_map(|r| &r.slots);
        assert!(slots.all(|s| s.round.is_none()), "{what}");
    }
}
