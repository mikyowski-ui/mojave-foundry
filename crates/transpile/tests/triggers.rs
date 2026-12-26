//! Trigger volumes (spec 5.7): an invented room with three trigger
//! volumes, built from in-memory records and lowered; the volume's program
//! is checked by the engine's loader and stack model and run in its VM
//! with the test host.
//!
//! - **The doorway** counts the player's entries and exits
//!   (`OnTriggerEnter player`, `OnTriggerLeave player`) and, on the first
//!   entry at stage 10, sets the quest's stage 20; it disables itself
//!   after the stage is set.
//! - **The sealed** volume starts disabled and nothing enables it: no
//!   program, no spatial script.
//! - **The latch** starts disabled and the quest's stage 20 enables it: a
//!   program that does nothing while its group's state says disabled.
//! - **The bell** rings for a guest (`OnTriggerEnter TrGuestRef`), an
//!   actor placed once: the mover is told by its PID, so that a presence
//!   copy of the guest on another map rings it too.
//! - **The bell without a filter** (`OnTriggerEnter` and a test of the
//!   action reference) counts the guest and the player, each once, also
//!   when the guest was put into it without a step (contracts 14.60).
//! - **The twins**, two volumes of one base, tell themselves apart with
//!   `GetSelf == <reference>`: a volume is no object, so the test is
//!   settled by the program's own reference.
//! - **The code box** has no trigger block, only `GameMode`: it runs while
//!   its map is loaded (at map entry and each map update) and enabled (the
//!   quest's stage 30 disables it).
//! - **The fuse** counts 1.5 seconds with `GetSecondsPassed` while the
//!   player stands in it (`OnTrigger player`), then goes off.
//!
//! Everything is invented; no game data.

mod support;

use std::sync::OnceLock;

use emit::map::ScriptSite;
use support::{DUDE, Instance, Obj, World};
use transpile::ir::{
    BaseFiles, FormKey, Module, PlacedKind, PlacedObject, Placement, SimConfig, SimId, SimKind,
    SimSlice, quest_sub,
};
use transpile::lowered::{LowerFacts, LowerOutput, ProgramPlan};
use transpile::source::{
    SimSource, SourceActor, SourceBase, SourceBody, SourceGlobal, SourceLocation, SourceLogEntry,
    SourceName, SourcePackage, SourceQuest, SourceRef, SourceScript, SourceStage, SourceTarget,
};

const PLUGIN: &str = "triggerroom.esm";
const MAP: &str = "trroom";

const QUEST: u32 = 0x100;
const ENTERED: u32 = 0x101;
const LEFT: u32 = 0x102;
const DOORWAY: u32 = 0x110;
const DOORWAY_SCRIPT: u32 = 0x111;
const SEALED: u32 = 0x112;
const LATCH: u32 = 0x113;
const LATCH_SCRIPT: u32 = 0x114;
const R_DOORWAY: u32 = 0x200;
const R_SEALED: u32 = 0x201;
const R_LATCH: u32 = 0x202;
const BELL: u32 = 0x115;
const BELL_SCRIPT: u32 = 0x116;
const GUEST: u32 = 0x120;
const R_BELL: u32 = 0x203;
const R_GUEST: u32 = 0x204;
const TWIN: u32 = 0x117;
const TWIN_SCRIPT: u32 = 0x118;
const R_TWIN_A: u32 = 0x205;
const R_TWIN_B: u32 = 0x206;
const TWIN_A_HEX: u32 = 15_100;
const TWIN_B_HEX: u32 = 35_100;
const CODEBOX: u32 = 0x119;
const CODEBOX_SCRIPT: u32 = 0x11a;
const R_CODEBOX: u32 = 0x207;
const CODEBOX_HEX: u32 = 5_100;
const FUSE: u32 = 0x11b;
const FUSE_SCRIPT: u32 = 0x11c;
const R_FUSE: u32 = 0x208;
const FUSE_HEX: u32 = 12_100;
const GUEST_PID: u32 = 0x0100_0120;
const BELL_HEX: u32 = 25_100;
/// The guest stands in the bell's volume.
const GUEST_HEX: u32 = 25_101;
/// The player's reference.
const PLAYER_REF: u32 = 0x14;

const DOORWAY_HEX: u32 = 20_100;
const DOORWAY_RADIUS: u32 = 2;
const SEALED_HEX: u32 = 10_100;
const LATCH_HEX: u32 = 30_100;

fn key(id: u32) -> FormKey {
    FormKey::new(PLUGIN, id)
}

fn body(source: &str) -> SourceBody {
    SourceBody {
        source: source.to_owned(),
        vars: Vec::new(),
        references: Vec::new(),
    }
}

fn trigger(reference: u32, base: u32, hex: u32) -> PlacedObject {
    PlacedObject {
        map: MAP.to_owned(),
        map_number: 1,
        elevation: 0,
        hex,
        kind: PlacedKind::Scenery,
        reference: Some(key(reference)),
        base: Some(key(base)),
        marker: true,
        trigger: Some(DOORWAY_RADIUS),
        ..PlacedObject::default()
    }
}

fn room() -> (SimSource, SimSlice) {
    let mut s = SimSource {
        game: "falloutnv".to_owned(),
        plugins: vec![PLUGIN.to_owned()],
        ..SimSource::default()
    };
    let named: &[(u32, &str, &str)] = &[
        (QUEST, "QUST", "TrQuest"),
        (ENTERED, "GLOB", "TrEntered"),
        (LEFT, "GLOB", "TrLeft"),
        (DOORWAY, "ACTI", "TrDoorway"),
        (DOORWAY_SCRIPT, "SCPT", "TrDoorwayScript"),
        (SEALED, "ACTI", "TrSealed"),
        (LATCH, "ACTI", "TrLatch"),
        (LATCH_SCRIPT, "SCPT", "TrLatchScript"),
        (R_DOORWAY, "REFR", "TrDoorwayRef"),
        (R_SEALED, "REFR", "TrSealedRef"),
        (R_LATCH, "REFR", "TrLatchRef"),
        (BELL, "ACTI", "TrBell"),
        (BELL_SCRIPT, "SCPT", "TrBellScript"),
        (GUEST, "NPC_", "TrGuest"),
        (R_BELL, "REFR", "TrBellRef"),
        (R_GUEST, "ACHR", "TrGuestRef"),
        (TWIN, "ACTI", "TrTwin"),
        (TWIN_SCRIPT, "SCPT", "TrTwinScript"),
        (R_TWIN_A, "REFR", "TrTwinARef"),
        (R_TWIN_B, "REFR", "TrTwinBRef"),
        (CODEBOX, "ACTI", "TrCodeBox"),
        (CODEBOX_SCRIPT, "SCPT", "TrCodeBoxScript"),
        (R_CODEBOX, "REFR", "TrCodeBoxRef"),
        (FUSE, "ACTI", "TrFuse"),
        (FUSE_SCRIPT, "SCPT", "TrFuseScript"),
        (R_FUSE, "REFR", "TrFuseRef"),
    ];
    for &(id, sig, name) in named {
        s.names.push(SourceName {
            form: key(id),
            sig: sig.to_owned(),
            editor_id: name.to_owned(),
        });
    }
    s.names.sort();
    for (global, name) in [(ENTERED, "TrEntered"), (LEFT, "TrLeft")] {
        s.globals.insert(
            key(global),
            SourceGlobal {
                editor_id: Some(name.to_owned()),
                kind: 's',
                value: 0.0,
            },
        );
    }
    for (reference, base, disabled) in [
        (R_DOORWAY, DOORWAY, false),
        (R_SEALED, SEALED, true),
        (R_LATCH, LATCH, true),
        (R_BELL, BELL, false),
        (R_GUEST, GUEST, false),
        (R_TWIN_A, TWIN, false),
        (R_TWIN_B, TWIN, false),
        (R_CODEBOX, CODEBOX, false),
        (R_FUSE, FUSE, false),
    ] {
        s.refs.insert(
            key(reference),
            SourceRef {
                sig: "REFR".to_owned(),
                editor_id: named
                    .iter()
                    .find(|(id, _, _)| *id == reference)
                    .map(|(_, _, n)| (*n).to_owned()),
                base: Some(key(base)),
                linked_ref: None,
                enable_parent: None,
                initially_disabled: disabled,
                persistent: true,
                lock: None,
                cell: None,
                grid_cell: None,
            },
        );
        s.ref_bases.insert(key(reference), key(base));
    }
    for (base, name, script) in [
        (DOORWAY, "TrDoorway", Some(DOORWAY_SCRIPT)),
        (SEALED, "TrSealed", Some(LATCH_SCRIPT)),
        (LATCH, "TrLatch", Some(LATCH_SCRIPT)),
        (BELL, "TrBell", Some(BELL_SCRIPT)),
        (TWIN, "TrTwin", Some(TWIN_SCRIPT)),
        (CODEBOX, "TrCodeBox", Some(CODEBOX_SCRIPT)),
        (FUSE, "TrFuse", Some(FUSE_SCRIPT)),
    ] {
        s.bases.insert(
            key(base),
            SourceBase {
                sig: "ACTI".to_owned(),
                editor_id: Some(name.to_owned()),
                script: script.map(key),
            },
        );
        if let Some(script) = script {
            s.base_scripts.insert(key(base), key(script));
        }
    }
    s.scripts.insert(
        key(DOORWAY_SCRIPT),
        SourceScript {
            editor_id: Some("TrDoorwayScript".to_owned()),
            script_type: 0,
            body: body(
                "scn TrDoorwayScript\n\
                 begin OnTriggerEnter player\n\
                 set TrEntered to TrEntered + 1\n\
                 if GetStage TrQuest == 10\n\
                 SetStage TrQuest 20\n\
                 Disable\n\
                 endif\n\
                 end\n\
                 begin OnTriggerLeave player\n\
                 set TrLeft to TrLeft + 1\n\
                 end\n",
            ),
        },
    );
    s.scripts.insert(
        key(LATCH_SCRIPT),
        SourceScript {
            editor_id: Some("TrLatchScript".to_owned()),
            script_type: 0,
            body: body(
                "scn TrLatchScript\n\
                 begin OnTriggerEnter player\n\
                 set TrLeft to 100\n\
                 end\n",
            ),
        },
    );
    s.scripts.insert(
        key(BELL_SCRIPT),
        SourceScript {
            editor_id: Some("TrBellScript".to_owned()),
            script_type: 0,
            body: body(
                "scn TrBellScript\n\
                 begin OnTriggerEnter TrGuestRef\n\
                 set TrEntered to 50\n\
                 end\n",
            ),
        },
    );
    s.scripts.insert(
        key(TWIN_SCRIPT),
        SourceScript {
            editor_id: Some("TrTwinScript".to_owned()),
            script_type: 0,
            body: body(
                "scn TrTwinScript\n\
                 begin OnTriggerEnter player\n\
                 if GetSelf == TrTwinARef\n\
                 set TrLeft to 1\n\
                 elseif GetIsReference TrTwinBRef\n\
                 set TrLeft to 2\n\
                 endif\n\
                 if GetSelf != TrGuestRef\n\
                 set TrEntered to TrEntered + 1\n\
                 endif\n\
                 end\n",
            ),
        },
    );
    s.scripts.insert(
        key(CODEBOX_SCRIPT),
        SourceScript {
            editor_id: Some("TrCodeBoxScript".to_owned()),
            script_type: 0,
            body: body(
                "scn TrCodeBoxScript\n\
                 begin GameMode\n\
                 if GetStage TrQuest == 10\n\
                 set TrLeft to TrLeft + 1\n\
                 endif\n\
                 end\n",
            ),
        },
    );
    s.scripts.insert(
        key(FUSE_SCRIPT),
        SourceScript {
            editor_id: Some("TrFuseScript".to_owned()),
            script_type: 0,
            body: body(
                "scn TrFuseScript\n\
                 float Timer\n\
                 begin OnTrigger player\n\
                 if Timer < 1.5\n\
                 set Timer to Timer + GetSecondsPassed\n\
                 else\n\
                 set TrLeft to 7\n\
                 set TrEntered to (Timer + 5.5) % 4\n\
                 endif\n\
                 end\n",
            ),
        },
    );
    s.bases.insert(
        key(GUEST),
        SourceBase {
            sig: "NPC_".to_owned(),
            editor_id: Some("TrGuest".to_owned()),
            script: None,
        },
    );
    s.actors.insert(
        key(GUEST),
        SourceActor {
            editor_id: Some("TrGuest".to_owned()),
            sig: "NPC_".to_owned(),
            script: None,
            packages: Vec::new(),
            factions: Vec::new(),
            voice: None,
            race: None,
            class: None,
            female: false,
            actor_flags: 0,
            ai: None,
        },
    );
    s.unique_refs.insert(key(GUEST), key(R_GUEST));
    let stage = |index: i16, script: Option<&str>| SourceStage {
        index,
        entries: vec![SourceLogEntry {
            flags: 0,
            conditions: Vec::new(),
            text: None,
            script: script.map(body),
            next_quest: None,
        }],
    };
    s.quests.insert(
        key(QUEST),
        SourceQuest {
            editor_id: Some("TrQuest".to_owned()),
            name: Some("Thresholds".to_owned()),
            script: None,
            flags: 1,
            priority: 50,
            delay: None,
            stages: vec![
                stage(10, None),
                stage(20, Some("TrLatchRef.Enable")),
                stage(30, Some("TrCodeBoxRef.Disable")),
            ],
            objectives: Vec::new(),
            conditions: Vec::new(),
        },
    );
    let mut placement = Placement::new(vec![
        trigger(R_DOORWAY, DOORWAY, DOORWAY_HEX),
        trigger(R_SEALED, SEALED, SEALED_HEX),
        trigger(R_LATCH, LATCH, LATCH_HEX),
        trigger(R_BELL, BELL, BELL_HEX),
        trigger(R_TWIN_A, TWIN, TWIN_A_HEX),
        trigger(R_TWIN_B, TWIN, TWIN_B_HEX),
        trigger(R_CODEBOX, CODEBOX, CODEBOX_HEX),
        trigger(R_FUSE, FUSE, FUSE_HEX),
        PlacedObject {
            map: MAP.to_owned(),
            map_number: 1,
            elevation: 0,
            hex: GUEST_HEX,
            kind: PlacedKind::Critter,
            object_id: Some(9),
            pid: Some(GUEST_PID),
            reference: Some(key(R_GUEST)),
            base: Some(key(GUEST)),
            ..PlacedObject::default()
        },
    ]);
    placement.sort();
    let slice = SimSlice {
        name: "triggerroom".to_owned(),
        placement,
        ..SimSlice::default()
    };
    (s, slice)
}

struct Room {
    module: Module,
    out: LowerOutput,
}

fn room_lowered() -> &'static Room {
    static ROOM: OnceLock<Room> = OnceLock::new();
    ROOM.get_or_init(|| {
        let (source, slice) = room();
        lower_room(&source, &slice)
    })
}

fn lower_room(source: &SimSource, slice: &SimSlice) -> Room {
    lower_room_with(source, slice, |_| {})
}

fn lower_room_with(source: &SimSource, slice: &SimSlice, more: impl Fn(&mut LowerFacts)) -> Room {
    let module = transpile::build_module(source, slice, &SimConfig::default()).expect("builds");
    let mut facts = LowerFacts::of_slice(slice);
    more(&mut facts);
    // As the `sim` stage gives them: the volumes' scripts, and their
    // source's initially disabled flag.
    for object in &mut facts.placement.objects {
        if object.trigger.is_some() {
            let reference = object.reference.clone().expect("a reference");
            object.hidden = source.refs[&reference].initially_disabled;
        }
        let base = object.base.clone().expect("a base");
        if let Some(script) = source.base_scripts.get(&base) {
            facts
                .base_scripts
                .insert(base, SimId::of(SimKind::Script, script));
        }
    }
    let out = transpile::lower_layer(
        &module,
        &facts,
        &BaseFiles::default(),
        &SimConfig::default(),
    )
    .expect("lowers");
    Room { module, out }
}

/// A box covers its own hexes, not the whole radius: a thin box beside a
/// road leaves the road free.
#[test]
fn a_box_is_entered_on_its_own_hexes_only() {
    use transpile::ir::TriggerBox;
    let (source, mut slice) = room();
    let [u, v] = TriggerBox::lattice(DOORWAY_HEX as i32);
    // A thin strip along the row through the centre.
    let sides = TriggerBox {
        sides: [[0, 1000, -1000 * v, 1000], [1000, 0, -1000 * u, 2000]],
    };
    for object in &mut slice.placement.objects {
        if object.reference == Some(key(R_DOORWAY)) {
            object.trigger_box = Some(sides);
        }
    }
    let room = lower_room(&source, &slice);
    let plan = room
        .out
        .plan
        .programs
        .iter()
        .find(|p| p.kind == "trigger" && p.owner == key(R_DOORWAY).to_string())
        .expect("the doorway's program");
    let bytes = &room.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
    let entered = global(&room, &SimId::of(SimKind::Global, &key(ENTERED)));
    let (mut inside, mut free) = (0, 0);
    for row in -3..=3 {
        for column in -3..=3 {
            let hex = DOORWAY_HEX as i32 + 200 * row + column;
            let mut world = World::new(room.module.globals.len() + 8, plan.local_vars as usize + 4);
            for g in room.module.globals_in_allocation_order() {
                world.globals[global(&room, &g.id)] = g.initial;
            }
            let mut doorway = Instance::load(&plan.stem, bytes, &mut world);
            step(&mut doorway, &mut world, hex);
            let near = vault_formats::HexGrid::lattice_distance(DOORWAY_HEX as i32, hex).unwrap()
                <= DOORWAY_RADIUS as i32;
            let expected = near && sides.covers(hex);
            assert_eq!(world.globals[entered] == 1, expected, "hex {hex}");
            inside += i32::from(expected);
            free += i32::from(near && !expected);
        }
    }
    assert!(inside >= 5 && free >= 5, "{inside} inside, {free} free");
}

/// People stand in the doorway on two storeys: one program with one state
/// for both, and a watchman on the further one that has it look.
#[test]
fn a_volume_over_two_storeys_is_one_volume() {
    let (source, mut slice) = room();
    for object in &mut slice.placement.objects {
        if object.reference == Some(key(R_DOORWAY)) {
            object.trigger_storeys = vec![1];
        }
    }
    let room = lower_room(&source, &slice);
    let owner = key(R_DOORWAY).to_string();
    let programs = &room.out.plan.programs;
    let program = |kind: &str| {
        let mut of = programs
            .iter()
            .filter(|p| p.kind == kind && p.owner == owner);
        let plan = of.next().expect("a program");
        assert!(of.next().is_none(), "one {kind}");
        plan
    };
    let (own, guard) = (program("trigger"), program("storey"));
    let mut sites: Vec<(u8, u32)> = room
        .out
        .plan
        .maps
        .iter()
        .flat_map(|m| &m.attachments)
        .filter_map(|a| match a.site {
            ScriptSite::Spatial { hex, elevation, .. } if hex == DOORWAY_HEX as i32 => {
                Some((elevation, a.script_index))
            }
            _ => None,
        })
        .collect();
    sites.sort_unstable();
    assert_eq!(sites, [(0, own.row), (1, guard.row)]);

    // Each script has its own locals.
    let load = |plan: &ProgramPlan| {
        let bytes = &room.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
        let mut world = World::new(room.module.globals.len() + 8, plan.local_vars as usize + 4);
        for g in room.module.globals_in_allocation_order() {
            world.globals[global(&room, &g.id)] = g.initial;
        }
        let instance = Instance::load(&plan.stem, bytes, &mut world);
        (instance, world)
    };
    let (mut doorway, mut world) = load(own);
    let (mut watchman, mut above) = load(guard);
    let entered = global(&room, &SimId::of(SimKind::Global, &key(ENTERED)));
    let left = global(&room, &SimId::of(SimKind::Global, &key(LEFT)));
    let inside = DOORWAY_HEX as i32 - 2;
    let edge = DOORWAY_HEX as i32 - 3;
    let mut told = 0;
    // The player's way: elevation, hex, whether the watchman tells, and how
    // often the volume was entered and left after it.
    for (elevation, hex, tells, counts) in [
        (1, edge, 0, (0, 0)),
        (1, inside, 1, (1, 0)),
        (1, inside + 1, 0, (1, 0)),
        // Down the stairs inside it, and up again: still in it.
        (0, inside, 0, (1, 0)),
        (1, inside, 0, (1, 0)),
        (1, edge, 1, (1, 1)),
        (2, inside, 0, (1, 1)),
        (0, inside, 0, (2, 1)),
        (0, edge, 0, (2, 2)),
    ] {
        let there = || Obj {
            hex,
            elevation,
            ..Obj::default()
        };
        // The engine runs a spatial script for steps on its elevation.
        for (site, script, w) in [
            (0, &mut doorway, &mut world),
            (1, &mut watchman, &mut above),
        ] {
            w.objects.insert(DUDE, there());
            w.source_obj = DUDE;
            if site == elevation {
                script.call(w, "spatial_p_proc");
            }
        }
        let asked = above.map_update_requests - told;
        told += asked;
        assert_eq!(asked, tells, "elevation {elevation} hex {hex}");
        if asked > 0 {
            doorway.call(&mut world, "map_update_p_proc");
            watchman.call(&mut above, "map_update_p_proc");
        }
        assert_eq!(
            (world.globals[entered], world.globals[left]),
            counts,
            "elevation {elevation} hex {hex}"
        );
    }
    assert_eq!((above.globals[entered], above.globals[left]), (0, 0));
}

fn global(room: &Room, id: &SimId) -> usize {
    room.module
        .globals_in_allocation_order()
        .iter()
        .position(|g| g.id == *id)
        .unwrap_or_else(|| panic!("no global {id}"))
}

fn trigger_program(room: &'static Room, reference: u32) -> Option<&'static ProgramPlan> {
    room.out
        .plan
        .programs
        .iter()
        .find(|p| p.kind == "trigger" && p.owner == key(reference).to_string())
}

fn spatial_sites(room: &Room) -> Vec<(i32, i32, u32)> {
    room.out
        .plan
        .maps
        .iter()
        .flat_map(|m| &m.attachments)
        .filter_map(|a| match a.site {
            ScriptSite::Spatial { hex, radius, .. } => Some((hex, radius, a.script_index)),
            ScriptSite::Object { .. } => None,
        })
        .collect()
}

#[test]
fn every_volume_that_can_fire_gets_a_spatial_script_one_hex_wider() {
    let room = room_lowered();
    let doorway = trigger_program(room, R_DOORWAY).expect("the doorway's program");
    let latch = trigger_program(room, R_LATCH).expect("the latch's program");
    assert!(
        trigger_program(room, R_SEALED).is_none(),
        "a volume that starts disabled with nothing to enable it gets no program"
    );
    assert!(doorway.stem.starts_with("mz"), "{}", doorway.stem);
    assert!(
        doorway.procedures.iter().any(|p| p == "spatial_p_proc"),
        "{:?}",
        doorway.procedures
    );
    let mut sites = spatial_sites(room);
    sites.sort();
    let radius = DOORWAY_RADIUS as i32 + 1;
    assert_eq!(
        sites,
        vec![
            (
                CODEBOX_HEX as i32,
                radius,
                trigger_program(room, R_CODEBOX).unwrap().row
            ),
            (
                FUSE_HEX as i32,
                radius,
                trigger_program(room, R_FUSE).unwrap().row
            ),
            (
                TWIN_A_HEX as i32,
                radius,
                trigger_program(room, R_TWIN_A).unwrap().row
            ),
            (DOORWAY_HEX as i32, radius, doorway.row),
            (
                BELL_HEX as i32,
                radius,
                trigger_program(room, R_BELL).unwrap().row
            ),
            (LATCH_HEX as i32, radius, latch.row),
            (
                TWIN_B_HEX as i32,
                radius,
                trigger_program(room, R_TWIN_B).unwrap().row
            ),
        ]
    );
}

/// Runs the volume's `spatial_p_proc` with the player on `hex`.
fn step(instance: &mut Instance, world: &mut World, hex: i32) {
    world.objects.insert(
        DUDE,
        Obj {
            hex,
            ..Obj::default()
        },
    );
    world.source_obj = DUDE;
    instance.call(world, "spatial_p_proc");
}

#[test]
fn the_player_entering_and_leaving_runs_the_blocks_once_each() {
    let room = room_lowered();
    let plan = trigger_program(room, R_DOORWAY).expect("the doorway's program");
    let bytes = &room.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
    let mut world = World::new(room.module.globals.len() + 8, plan.local_vars as usize + 4);
    for g in room.module.globals_in_allocation_order() {
        world.globals[global(room, &g.id)] = g.initial;
    }
    let entered = global(room, &SimId::of(SimKind::Global, &key(ENTERED)));
    let left = global(room, &SimId::of(SimKind::Global, &key(LEFT)));
    let stage = global(room, &SimId::quest_state(&key(QUEST), quest_sub::STAGE));
    world.globals[stage] = 0;
    let mut doorway = Instance::load(&plan.stem, bytes, &mut world);
    // Two hexes west of the centre on its row: inside the radius of 2.
    let inside = DOORWAY_HEX as i32 - 2;
    let edge = DOORWAY_HEX as i32 - 3;
    step(&mut doorway, &mut world, edge);
    assert_eq!((world.globals[entered], world.globals[left]), (0, 0));
    step(&mut doorway, &mut world, inside);
    assert_eq!(world.globals[entered], 1, "entered once");
    step(&mut doorway, &mut world, inside + 1);
    assert_eq!(world.globals[entered], 1, "a step inside is no new entry");
    step(&mut doorway, &mut world, edge);
    assert_eq!(world.globals[left], 1, "left once");
    step(&mut doorway, &mut world, edge);
    assert_eq!(world.globals[left], 1, "a step on the ring is no new exit");
    // Another mover changes nothing.
    world.objects.insert(
        77,
        Obj {
            hex: inside,
            ..Obj::default()
        },
    );
    world.source_obj = 77;
    doorway.call(&mut world, "spatial_p_proc");
    assert_eq!(world.globals[entered], 1, "only the player is watched");
    // At stage 10 the entry sets stage 20 and disables the volume.
    world.globals[stage] = 10;
    step(&mut doorway, &mut world, inside);
    assert_eq!(world.globals[entered], 2);
    assert_eq!(world.globals[stage], 20, "the entry set the stage");
    step(&mut doorway, &mut world, edge);
    step(&mut doorway, &mut world, inside);
    assert_eq!(
        (world.globals[entered], world.globals[left]),
        (2, 1),
        "a disabled volume does nothing"
    );
}

/// A map load sets the player down at the entrance, runs the entry and an
/// update, and only then moves him to where he arrives. A volume an arrival
/// passes in the source counts him then, once, and has him leave again
/// (contracts 14.109). One that hurts him never does that.
#[test]
fn an_arrival_counts_where_the_player_comes_to_stand() {
    const ARRIVAL: u32 = DOORWAY_HEX + 20;
    const ENTRANCE: u32 = DOORWAY_HEX + 40;
    let run = |passed: bool, hurts: bool, stands: u32| {
        let (mut source, mut slice) = room();
        if hurts {
            let script = source.scripts.get_mut(&key(DOORWAY_SCRIPT)).unwrap();
            script.body = body(
                "scn TrDoorwayScript\nbegin OnTriggerEnter player\n\
                 set TrEntered to TrEntered + 1\nplayer.Kill\nend\n",
            );
        }
        let mut objects = slice.placement.objects.clone();
        for object in &mut objects {
            if object.reference == Some(key(R_DOORWAY)) {
                object.trigger_passed = if passed { vec![ARRIVAL] } else { Vec::new() };
            }
        }
        slice.placement = Placement::new(objects);
        slice.placement.sort();
        let room = lower_room(&source, &slice);
        let plan = room
            .out
            .plan
            .programs
            .iter()
            .find(|p| p.kind == "trigger" && p.owner == key(R_DOORWAY).to_string())
            .expect("the doorway's program");
        let bytes = &room.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
        let mut world = World::new(room.module.globals.len() + 8, plan.local_vars as usize + 4);
        for g in room.module.globals_in_allocation_order() {
            world.globals[global(&room, &g.id)] = g.initial;
        }
        let entered = global(&room, &SimId::of(SimKind::Global, &key(ENTERED)));
        let left = global(&room, &SimId::of(SimKind::Global, &key(LEFT)));
        let mut doorway = Instance::load(&plan.stem, bytes, &mut world);
        let player = |world: &mut World, hex: u32| {
            world.objects.insert(
                DUDE,
                Obj {
                    hex: hex as i32,
                    ..Obj::default()
                },
            );
        };
        let mut seen = Vec::new();
        // The load, with the player on the entrance.
        for (event, stands) in [
            ("map_enter_p_proc", ENTRANCE),
            ("map_update_p_proc", ENTRANCE),
            ("map_update_p_proc", stands),
            ("map_update_p_proc", stands),
            ("map_update_p_proc", stands),
        ] {
            player(&mut world, stands);
            doorway.call(&mut world, event);
            seen.push((world.globals[entered], world.globals[left]));
        }
        seen
    };
    // His way in the source led through it: once in, once out.
    assert_eq!(
        run(true, false, ARRIVAL),
        [(0, 0), (0, 0), (1, 0), (1, 1), (1, 1)]
    );
    // By another door, or into a volume nobody passes: nothing.
    assert_eq!(run(true, false, ARRIVAL + 1), [(0, 0); 5]);
    assert_eq!(run(false, false, ARRIVAL), [(0, 0); 5]);
    // He comes to stand in it: he stays inside.
    assert_eq!(
        run(true, false, DOORWAY_HEX),
        [(0, 0), (0, 0), (1, 0), (1, 0), (1, 0)]
    );
    // It would kill him: only who really stands in it.
    assert_eq!(run(true, true, ARRIVAL), [(0, 0); 5]);
    assert_eq!(run(true, true, DOORWAY_HEX)[4], (1, 0));
}

#[test]
fn a_disabled_volume_waits_for_its_group() {
    let room = room_lowered();
    let plan = trigger_program(room, R_LATCH).expect("the latch's program");
    let bytes = &room.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
    let mut world = World::new(room.module.globals.len() + 8, plan.local_vars as usize + 4);
    for g in room.module.globals_in_allocation_order() {
        world.globals[global(room, &g.id)] = g.initial;
    }
    let left = global(room, &SimId::of(SimKind::Global, &key(LEFT)));
    let group = global(room, &SimId::of(SimKind::Group, &key(R_LATCH)));
    assert_eq!(world.globals[group], 0, "the latch starts disabled");
    let mut latch = Instance::load(&plan.stem, bytes, &mut world);
    step(&mut latch, &mut world, LATCH_HEX as i32 + 3);
    step(&mut latch, &mut world, LATCH_HEX as i32);
    assert_eq!(world.globals[left], 0, "disabled: nothing runs");
    world.globals[group] = 1;
    step(&mut latch, &mut world, LATCH_HEX as i32 + 3);
    step(&mut latch, &mut world, LATCH_HEX as i32);
    assert_eq!(world.globals[left], 100, "enabled: the entry runs");
}

#[test]
fn a_named_actor_is_told_by_its_pid_on_any_map() {
    let room = room_lowered();
    let plan = trigger_program(room, R_BELL).expect("the bell's program");
    let bytes = &room.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
    let mut world = World::new(room.module.globals.len() + 8, plan.local_vars as usize + 4);
    let entered = global(room, &SimId::of(SimKind::Global, &key(ENTERED)));
    let mut bell = Instance::load(&plan.stem, bytes, &mut world);
    // Another critter, then a presence copy of the guest (its own object,
    // the guest's PID), step in.
    for (id, pid) in [(77, 0x0100_0999), (300, GUEST_PID as i32)] {
        world.objects.insert(
            id,
            Obj {
                pid,
                hex: BELL_HEX as i32,
                ..Obj::default()
            },
        );
        world.source_obj = id;
        bell.call(&mut world, "spatial_p_proc");
        let want = if id == 300 { 50 } else { 0 };
        assert_eq!(world.globals[entered], want, "mover {id}");
    }
}

#[test]
fn movers_standing_inside_are_found_at_map_entry_and_update() {
    let room = room_lowered();
    let entered = global(room, &SimId::of(SimKind::Global, &key(ENTERED)));
    // The doorway: the player placed inside with no step (a teleport).
    let plan = trigger_program(room, R_DOORWAY).expect("the doorway's program");
    assert!(
        ["map_enter_p_proc", "map_update_p_proc"]
            .iter()
            .all(|n| plan.procedures.iter().any(|p| p == n)),
        "{:?}",
        plan.procedures
    );
    let bytes = &room.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
    let mut world = World::new(room.module.globals.len() + 8, plan.local_vars as usize + 4);
    for g in room.module.globals_in_allocation_order() {
        world.globals[global(room, &g.id)] = g.initial;
    }
    let mut doorway = Instance::load(&plan.stem, bytes, &mut world);
    // On the volume's hex but another elevation: outside.
    world.objects.insert(
        DUDE,
        Obj {
            hex: DOORWAY_HEX as i32,
            elevation: 1,
            ..Obj::default()
        },
    );
    world.source_obj = 0;
    doorway.call(&mut world, "map_enter_p_proc");
    assert_eq!(world.globals[entered], 0, "another elevation is outside");
    world.objects.insert(
        DUDE,
        Obj {
            hex: DOORWAY_HEX as i32,
            ..Obj::default()
        },
    );
    doorway.call(&mut world, "map_enter_p_proc");
    assert_eq!(world.globals[entered], 1, "found inside at map entry");
    doorway.call(&mut world, "map_update_p_proc");
    assert_eq!(world.globals[entered], 1, "still inside: no new entry");
    // The bell: the guest's instance shown on its placed hex.
    let plan = trigger_program(room, R_BELL).expect("the bell's program");
    let bytes = &room.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
    let mut world = World::new(room.module.globals.len() + 8, plan.local_vars as usize + 4);
    // The map script's exported slots (none holds the guest here).
    for k in 1..=4 {
        world.exports.insert(format!("r{k}").into_bytes(), 0);
    }
    let mut bell = Instance::load(&plan.stem, bytes, &mut world);
    bell.call(&mut world, "map_update_p_proc");
    assert_eq!(world.globals[entered], 0, "no guest on the map");
    world.objects.insert(
        300,
        Obj {
            pid: GUEST_PID as i32,
            hex: GUEST_HEX as i32,
            ..Obj::default()
        },
    );
    bell.call(&mut world, "map_update_p_proc");
    assert_eq!(world.globals[entered], 50, "the guest found on its hex");
}

#[test]
fn a_volume_tells_itself_from_its_twin_by_its_own_reference() {
    let room = room_lowered();
    let entered = global(room, &SimId::of(SimKind::Global, &key(ENTERED)));
    let left = global(room, &SimId::of(SimKind::Global, &key(LEFT)));
    for (reference, hex, want) in [(R_TWIN_A, TWIN_A_HEX, 1), (R_TWIN_B, TWIN_B_HEX, 2)] {
        let plan = trigger_program(room, reference).expect("the twin's program");
        let bytes = &room.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
        let mut world = World::new(room.module.globals.len() + 8, plan.local_vars as usize + 4);
        let mut twin = Instance::load(&plan.stem, bytes, &mut world);
        step(&mut twin, &mut world, hex as i32 + 3);
        step(&mut twin, &mut world, hex as i32);
        assert_eq!(world.globals[left], want, "the branch of its own reference");
        assert_eq!(world.globals[entered], 1, "it is not the guest");
    }
}

#[test]
fn a_code_box_runs_its_game_mode_while_its_map_is_loaded() {
    let room = room_lowered();
    let plan = trigger_program(room, R_CODEBOX).expect("the code box's program");
    let bytes = &room.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
    let mut world = World::new(room.module.globals.len() + 8, plan.local_vars as usize + 4);
    for g in room.module.globals_in_allocation_order() {
        world.globals[global(room, &g.id)] = g.initial;
    }
    let left = global(room, &SimId::of(SimKind::Global, &key(LEFT)));
    let stage = global(room, &SimId::quest_state(&key(QUEST), quest_sub::STAGE));
    let mut code_box = Instance::load(&plan.stem, bytes, &mut world);
    world.objects.insert(
        DUDE,
        Obj {
            hex: 1,
            ..Obj::default()
        },
    );
    world.globals[stage] = 0;
    code_box.call(&mut world, "map_enter_p_proc");
    assert_eq!(world.globals[left], 0, "its condition fails at stage 0");
    world.globals[stage] = 10;
    code_box.call(&mut world, "map_enter_p_proc");
    code_box.call(&mut world, "map_update_p_proc");
    assert_eq!(
        world.globals[left], 2,
        "run at map entry and at the update, wherever the player stands"
    );
    // Disabled (its group of one, which stage 30 switches): it does nothing.
    let group = global(room, &SimId::of(SimKind::Group, &key(R_CODEBOX)));
    assert_eq!(world.globals[group], 1, "enabled at the start");
    world.globals[group] = 0;
    code_box.call(&mut world, "map_update_p_proc");
    assert_eq!(world.globals[left], 2, "a disabled code box does not run");
}

/// `GetSecondsPassed` in an `OnTrigger` block is the game time since the
/// volume's last pass; the time before the player came in does not count.
/// Then a remainder of a float, which is one of whole numbers.
#[test]
fn a_timer_in_a_volume_runs_while_the_player_stands_in_it() {
    let room = room_lowered();
    let plan = trigger_program(room, R_FUSE).expect("the fuse's program");
    let bytes = &room.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
    let mut world = World::new(room.module.globals.len() + 8, plan.local_vars as usize + 4);
    let left = global(room, &SimId::of(SimKind::Global, &key(LEFT)));
    let entered = global(room, &SimId::of(SimKind::Global, &key(ENTERED)));
    let mut fuse = Instance::load(&plan.stem, bytes, &mut world);
    world.game_time = 5_000;
    step(&mut fuse, &mut world, FUSE_HEX as i32 + 9);
    world.game_time = 9_000;
    step(&mut fuse, &mut world, FUSE_HEX as i32);
    world.game_time += 10;
    step(&mut fuse, &mut world, FUSE_HEX as i32 + 1);
    step(&mut fuse, &mut world, FUSE_HEX as i32);
    assert_eq!(world.globals[left], 0, "one second is not enough");
    // Standing still: the map update finds the player inside.
    world.game_time += 10;
    fuse.call(&mut world, "map_update_p_proc");
    assert_eq!(world.globals[left], 0, "two seconds counted");
    fuse.call(&mut world, "map_update_p_proc");
    assert_eq!(world.globals[left], 7, "it goes off");
    assert_eq!(world.globals[entered], 3, "7.5 % 4 of whole numbers");
}

const TO_THE_BELL: u32 = 0x121;
const BELL_MARKER: u32 = 0x122;
const R_BELL_MARKER: u32 = 0x209;

/// The room where the guest stands beside the bell's box in the source, on a
/// hex it covers here. With `summoned` he has a package whose goal, in the
/// box, is on that same hex.
fn bell_box_room(summoned: bool) -> (Room, transpile::ir::TriggerBox) {
    bell_box_room_of(summoned, |_| {})
}

/// The same with a change to the source.
fn bell_box_room_of(
    summoned: bool,
    change: impl FnOnce(&mut SimSource),
) -> (Room, transpile::ir::TriggerBox) {
    use transpile::ir::TriggerBox;
    let (mut source, mut slice) = room();
    change(&mut source);
    let [_, v] = TriggerBox::lattice(BELL_HEX as i32);
    let sides = TriggerBox {
        sides: [[0, 1000, -1000 * v, 1000], [0, 1000, -1000 * v, 1000]],
    };
    let mut objects = slice.placement.objects.clone();
    for object in &mut objects {
        if object.reference == Some(key(R_BELL)) {
            object.trigger_box = Some(sides);
            object.trigger_outside = vec![key(R_GUEST)];
        }
    }
    if summoned {
        source.packages.insert(
            key(TO_THE_BELL),
            SourcePackage {
                editor_id: Some("TrToTheBell".to_owned()),
                package_type: 6,
                flags: 0,
                behaviour_flags: 0,
                type_flags: 0,
                schedule: None,
                location: Some(SourceLocation {
                    location_type: 0,
                    form: Some(key(R_BELL_MARKER)),
                    value: 0,
                    radius: 16,
                }),
                target: None,
                conditions: Vec::new(),
                events: Vec::new(),
                topic: None,
                patrol_repeats: None,
            },
        );
        let guest = source.actors.get_mut(&key(GUEST)).unwrap();
        guest.packages = vec![key(TO_THE_BELL)];
        source
            .ref_bases
            .insert(key(R_BELL_MARKER), key(BELL_MARKER));
        objects.push(PlacedObject {
            map: MAP.to_owned(),
            map_number: 1,
            hex: GUEST_HEX,
            kind: PlacedKind::Scenery,
            reference: Some(key(R_BELL_MARKER)),
            base: Some(key(BELL_MARKER)),
            marker: true,
            ..PlacedObject::default()
        });
    }
    slice.placement = Placement::new(objects);
    slice.placement.sort();
    (lower_room(&source, &slice), sides)
}

/// Someone placed beside a box, on a hex the box covers, is not in it: he
/// enters on its next hex, or, when his package's goal in the box is on the
/// very hex he stands on, with that package.
#[test]
fn who_stands_beside_a_box_enters_it_when_he_goes_there() {
    for summoned in [false, true] {
        let (room, sides) = bell_box_room(summoned);
        let plan = room
            .out
            .plan
            .programs
            .iter()
            .find(|p| p.kind == "trigger" && p.owner == key(R_BELL).to_string())
            .expect("the bell's program");
        let bytes = &room.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
        let entered = global(&room, &SimId::of(SimKind::Global, &key(ENTERED)));
        let start = |globals: &dyn Fn(&mut World)| {
            let mut world = World::new(room.module.globals.len() + 8, plan.local_vars as usize + 4);
            for k in 1..=5 {
                world.exports.insert(format!("r{k}").into_bytes(), 0);
            }
            world.objects.insert(
                300,
                Obj {
                    pid: GUEST_PID as i32,
                    hex: GUEST_HEX as i32,
                    ..Obj::default()
                },
            );
            globals(&mut world);
            world
        };
        let mut world = start(&|_| {});
        let mut bell = Instance::load(&plan.stem, bytes, &mut world);
        for event in ["map_enter_p_proc", "map_update_p_proc"] {
            bell.call(&mut world, event);
            assert_eq!(world.globals[entered], 0, "he stands beside it");
        }
        // A step to another of its hexes.
        let next = GUEST_HEX as i32 + 1;
        assert!(sides.covers(next));
        world.objects.get_mut(&300).unwrap().hex = next;
        world.source_obj = 300;
        bell.call(&mut world, "spatial_p_proc");
        assert_eq!(world.globals[entered], 50, "he stepped in");
        let bus = transpile::package_bus::bus_global(&key(R_GUEST));
        let bus = room.module.globals.contains_key(&bus).then_some(bus);
        assert_eq!(bus.is_some(), summoned, "read only where it matters");
        let Some(bus) = bus else {
            continue;
        };
        // His package runs, and its goal is under his feet.
        let at = global(&room, &bus);
        let mut world = start(&|_| {});
        let mut bell = Instance::load(&plan.stem, bytes, &mut world);
        bell.call(&mut world, "map_enter_p_proc");
        assert_eq!(world.globals[entered], 0);
        world.globals[at] = transpile::package_bus::bits::CURRENT_UNIT;
        bell.call(&mut world, "map_update_p_proc");
        assert_eq!(world.globals[entered], 50, "his package took him in");
    }
}

/// The bell with one block for everybody, which asks who came: the guest
/// (through a variable) counts in `TrEntered`, the player in `TrLeft`.
fn open_bell(source: &mut SimSource) {
    let script = source.scripts.get_mut(&key(BELL_SCRIPT)).unwrap();
    script.body = body(
        "scn TrBellScript\n\
         ref Who\n\
         begin OnTriggerEnter\n\
         set Who to GetActionRef\n\
         if Who == TrGuestRef\n\
         set TrEntered to TrEntered + 1\n\
         elseif IsActionRef player\n\
         set TrLeft to TrLeft + 1\n\
         endif\n\
         end\n",
    );
}

const VISITOR: u32 = 300;

/// The bell's program in a world where the visitor of `pid` stands on `hex`
/// of `elevation` and the player is far away.
fn open_bell_world(room: &Room, pid: i32, hex: i32, elevation: i32) -> (Instance, World) {
    let plan = room
        .out
        .plan
        .programs
        .iter()
        .find(|p| p.kind == "trigger" && p.owner == key(R_BELL).to_string())
        .expect("the bell's program");
    let bytes = &room.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
    let mut world = World::new(room.module.globals.len() + 8, plan.local_vars as usize + 4);
    for k in 1..=5 {
        world
            .exports
            .insert(format!("r{k}").into_bytes(), VISITOR as i32);
    }
    for (id, pid, hex, elevation) in [(VISITOR, pid, hex, elevation), (DUDE, 0, 100, 0)] {
        world.objects.insert(
            id,
            Obj {
                pid,
                hex,
                elevation,
                ..Obj::default()
            },
        );
    }
    world.source_obj = 0;
    let bell = Instance::load(&plan.stem, bytes, &mut world);
    (bell, world)
}

/// A block without a filter that asks for a person by name sees him when he
/// is put into the volume without a step, and one mover inside hides no
/// other's entry.
#[test]
fn a_block_without_a_filter_finds_whom_it_names() {
    let (mut source, slice) = room();
    open_bell(&mut source);
    let room = lower_room(&source, &slice);
    let entered = global(&room, &SimId::of(SimKind::Global, &key(ENTERED)));
    let left = global(&room, &SimId::of(SimKind::Global, &key(LEFT)));
    let count = |world: &World| (world.globals[entered], world.globals[left]);
    let centre = BELL_HEX as i32;

    // Another storey, then moved in: found by the next look, once.
    let (mut bell, mut world) = open_bell_world(&room, GUEST_PID as i32, centre, 1);
    bell.call(&mut world, "map_enter_p_proc");
    assert_eq!(count(&world), (0, 0), "he is upstairs");
    world.objects.get_mut(&VISITOR).unwrap().elevation = 0;
    bell.call(&mut world, "map_update_p_proc");
    assert_eq!(count(&world), (1, 0), "he was put into it");
    bell.call(&mut world, "map_update_p_proc");
    assert_eq!(count(&world), (1, 0), "once");
    // The player after him, and a step of each inside.
    step(&mut bell, &mut world, centre);
    assert_eq!(count(&world), (1, 1), "he does not hide the player");
    step(&mut bell, &mut world, centre + 1);
    world.source_obj = VISITOR;
    bell.call(&mut world, "spatial_p_proc");
    assert_eq!(count(&world), (1, 1), "nobody entered anew");

    // The player first, put in as well.
    let (mut bell, mut world) = open_bell_world(&room, GUEST_PID as i32, centre + 9, 0);
    world.objects.get_mut(&DUDE).unwrap().hex = centre;
    bell.call(&mut world, "map_enter_p_proc");
    assert_eq!(count(&world), (0, 1), "the player was looked for");
    world.objects.get_mut(&VISITOR).unwrap().hex = centre;
    world.source_obj = VISITOR;
    bell.call(&mut world, "spatial_p_proc");
    assert_eq!(count(&world), (1, 1), "the player does not hide him");

    // Somebody the block does not name.
    let (mut bell, mut world) = open_bell_world(&room, 0x0100_0999, centre, 0);
    for k in 1..=5 {
        world.exports.insert(format!("r{k}").into_bytes(), 0);
    }
    world.source_obj = VISITOR;
    bell.call(&mut world, "spatial_p_proc");
    bell.call(&mut world, "map_update_p_proc");
    assert_eq!(count(&world), (0, 0), "a stranger is nobody it names");
    step(&mut bell, &mut world, centre);
    assert_eq!(count(&world), (0, 1), "nor does he hide the player");
}

/// Who is hidden is in no trigger (contracts 14.83): hidden inside he has
/// left, shown inside he enters, each once; a hidden copy never enters, and
/// does not hide a companion's own object. With and without a filter.
#[test]
fn a_hidden_person_is_in_no_trigger() {
    let (mut source, slice) = room();
    let open = body(
        "scn TrBellScript\n\
         begin OnTriggerEnter\n\
         if IsActionRef TrGuestRef\n\
         set TrEntered to TrEntered + 1\n\
         endif\n\
         end\n\
         begin OnTriggerLeave\n\
         if IsActionRef TrGuestRef\n\
         set TrLeft to TrLeft + 1\n\
         endif\n\
         end\n",
    );
    let mut rooms = Vec::new();
    for text in [guest_bell(), open] {
        source.scripts.get_mut(&key(BELL_SCRIPT)).unwrap().body = text;
        rooms.push(lower_room(&source, &slice));
    }
    let centre = BELL_HEX as i32;
    for room in &rooms {
        let entered = global(room, &SimId::of(SimKind::Global, &key(ENTERED)));
        let left = global(room, &SimId::of(SimKind::Global, &key(LEFT)));
        let count = |world: &World| (world.globals[entered], world.globals[left]);
        let (mut bell, mut world) = open_bell_world(room, GUEST_PID as i32, centre, 0);
        let hide = |world: &mut World, hidden: bool| {
            world.objects.get_mut(&VISITOR).unwrap().hidden = hidden;
        };
        // The copy of someone who is elsewhere: neither a look nor being
        // put there by his own program makes him enter.
        hide(&mut world, true);
        bell.call(&mut world, "map_enter_p_proc");
        bell.call(&mut world, "map_update_p_proc");
        world.source_obj = VISITOR;
        bell.call(&mut world, "spatial_p_proc");
        assert_eq!(count(&world), (0, 0), "he is elsewhere");
        // He comes, by a journey: shown where his copy stands.
        hide(&mut world, false);
        bell.call(&mut world, "map_update_p_proc");
        bell.call(&mut world, "map_update_p_proc");
        assert_eq!(count(&world), (1, 0), "shown inside: once");
        // Hidden inside, and shown again.
        hide(&mut world, true);
        bell.call(&mut world, "map_update_p_proc");
        bell.call(&mut world, "map_update_p_proc");
        assert_eq!(count(&world), (1, 1), "hidden inside: he has left");
        hide(&mut world, false);
        bell.call(&mut world, "map_enter_p_proc");
        assert_eq!(count(&world), (2, 1), "and comes anew");
        // Hidden outside he left nothing.
        world.objects.get_mut(&VISITOR).unwrap().hex = centre + 9;
        world.source_obj = VISITOR;
        bell.call(&mut world, "spatial_p_proc");
        assert_eq!(count(&world), (2, 2), "he walked out");
        hide(&mut world, true);
        bell.call(&mut world, "map_update_p_proc");
        assert_eq!(count(&world), (2, 2));
        // Another object of his, shown, beside the hidden one on his
        // placed hex.
        world.objects.get_mut(&VISITOR).unwrap().hex = GUEST_HEX as i32;
        world.objects.insert(
            VISITOR + 1,
            Obj {
                pid: GUEST_PID as i32,
                hex: centre,
                ..Obj::default()
            },
        );
        for k in 1..=5 {
            let slot = format!("r{k}").into_bytes();
            world.exports.insert(slot, VISITOR as i32 + 1);
        }
        bell.call(&mut world, "map_update_p_proc");
        assert_eq!(count(&world), (3, 2), "the one who is here counts");
    }
}

/// The bell counting the guest in and out, by name.
fn guest_bell() -> SourceBody {
    body(
        "scn TrBellScript\n\
         begin OnTriggerEnter TrGuestRef\n\
         set TrEntered to TrEntered + 1\n\
         end\n\
         begin OnTriggerLeave TrGuestRef\n\
         set TrLeft to TrLeft + 1\n\
         end\n",
    )
}

/// Who follows the player and is in his party has an object of his own,
/// beside the hidden copy this map keeps of him: his is the one that counts
/// (contracts 14.83).
#[test]
fn a_companion_is_in_a_trigger_beside_his_hidden_copy() {
    let (mut source, mut slice) = room();
    source.scripts.get_mut(&key(BELL_SCRIPT)).unwrap().body = guest_bell();
    source.packages.insert(
        key(TO_THE_BELL),
        SourcePackage {
            editor_id: Some("TrWithThePlayer".to_owned()),
            package_type: 1,
            flags: 0,
            behaviour_flags: 0,
            type_flags: 0,
            schedule: None,
            location: None,
            target: Some(SourceTarget {
                target_type: 0,
                form: Some(key(PLAYER_REF)),
                value: 0,
                count: 0,
            }),
            conditions: Vec::new(),
            events: Vec::new(),
            topic: None,
            patrol_repeats: None,
        },
    );
    let guest = source.actors.get_mut(&key(GUEST)).unwrap();
    guest.packages = vec![key(TO_THE_BELL)];
    // At home on another map; here is a copy, in the bell's volume.
    let mut objects = slice.placement.objects.clone();
    let here = objects
        .iter_mut()
        .find(|o| o.reference == Some(key(R_GUEST)))
        .unwrap();
    let home = PlacedObject {
        map: "trhome".to_owned(),
        map_number: 2,
        ..here.clone()
    };
    here.presence = true;
    here.hidden = true;
    objects.push(home);
    slice.placement = Placement::new(objects);
    slice.placement.sort();
    let room = lower_room(&source, &slice);
    let entered = global(&room, &SimId::of(SimKind::Global, &key(ENTERED)));
    let left = global(&room, &SimId::of(SimKind::Global, &key(LEFT)));
    let count = |world: &World| (world.globals[entered], world.globals[left]);
    let centre = BELL_HEX as i32;
    let (mut bell, mut world) = open_bell_world(&room, GUEST_PID as i32, GUEST_HEX as i32, 0);
    world.objects.get_mut(&VISITOR).unwrap().hidden = true;
    let own = VISITOR + 1;
    world.objects.insert(
        own,
        Obj {
            pid: GUEST_PID as i32,
            hex: centre,
            ..Obj::default()
        },
    );
    bell.call(&mut world, "map_enter_p_proc");
    assert_eq!(count(&world), (0, 0), "his copy only");
    world.party = vec![own];
    bell.call(&mut world, "map_update_p_proc");
    bell.call(&mut world, "map_update_p_proc");
    assert_eq!(count(&world), (1, 0), "he came along: once");
    // What his copy does is no step of his.
    world.source_obj = VISITOR;
    bell.call(&mut world, "spatial_p_proc");
    assert_eq!(count(&world), (1, 0), "his copy does not take him out");
    world.objects.get_mut(&own).unwrap().hex = centre + 9;
    world.source_obj = own;
    bell.call(&mut world, "spatial_p_proc");
    assert_eq!(count(&world), (1, 1), "he walked out");
    bell.call(&mut world, "map_update_p_proc");
    assert_eq!(count(&world), (1, 1));
}

/// His group goes on while his object on this map still is a hidden copy
/// (Liberty Prime's, who is on his way): that is no entry. He enters when he
/// is shown, and not before.
#[test]
fn a_group_switched_on_puts_no_hidden_copy_into_a_trigger() {
    let (mut source, slice) = room();
    source.scripts.get_mut(&key(BELL_SCRIPT)).unwrap().body = guest_bell();
    source
        .refs
        .get_mut(&key(R_GUEST))
        .unwrap()
        .initially_disabled = true;
    let quest = source.quests.get_mut(&key(QUEST)).unwrap();
    quest.stages[1].entries[0].script = Some(body("TrGuestRef.Enable"));
    let room = lower_room(&source, &slice);
    let entered = global(&room, &SimId::of(SimKind::Global, &key(ENTERED)));
    let left = global(&room, &SimId::of(SimKind::Global, &key(LEFT)));
    let group = global(&room, &SimId::of(SimKind::Group, &key(R_GUEST)));
    let count = |world: &World| (world.globals[entered], world.globals[left]);
    let (mut bell, mut world) = open_bell_world(&room, GUEST_PID as i32, GUEST_HEX as i32, 0);
    world.objects.get_mut(&VISITOR).unwrap().hidden = true;
    bell.call(&mut world, "map_enter_p_proc");
    assert_eq!(count(&world), (0, 0), "his group is off");
    world.globals[group] = 1;
    bell.call(&mut world, "map_update_p_proc");
    world.source_obj = VISITOR;
    bell.call(&mut world, "spatial_p_proc");
    assert_eq!(count(&world), (0, 0), "his group is on, he is not here");
    world.objects.get_mut(&VISITOR).unwrap().hidden = false;
    bell.call(&mut world, "map_update_p_proc");
    assert_eq!(count(&world), (1, 0), "he has come");
    // The group goes off before his object shows it.
    world.globals[group] = 0;
    bell.call(&mut world, "map_update_p_proc");
    assert_eq!(count(&world), (1, 1), "switched off inside: he has left");
}

/// Whom a block without a filter names is still not in a box he was placed
/// beside (contracts 14.54), until he goes there.
#[test]
fn who_stands_beside_a_box_without_a_filter_enters_it_when_he_goes_there() {
    for summoned in [false, true] {
        let (room, sides) = bell_box_room_of(summoned, open_bell);
        let entered = global(&room, &SimId::of(SimKind::Global, &key(ENTERED)));
        let start = GUEST_HEX as i32;
        let (mut bell, mut world) = open_bell_world(&room, GUEST_PID as i32, start, 0);
        for event in ["map_enter_p_proc", "map_update_p_proc"] {
            bell.call(&mut world, event);
            assert_eq!(world.globals[entered], 0, "he stands beside it");
        }
        // Moved to another of its hexes, without a step.
        assert!(sides.covers(start + 1));
        world.objects.get_mut(&VISITOR).unwrap().hex = start + 1;
        bell.call(&mut world, "map_update_p_proc");
        assert_eq!(world.globals[entered], 1, "he was moved in");
        let bus = transpile::package_bus::bus_global(&key(R_GUEST));
        let bus = room.module.globals.contains_key(&bus).then_some(bus);
        assert_eq!(bus.is_some(), summoned, "read only where it matters");
        let Some(bus) = bus else { continue };
        let at = global(&room, &bus);
        let (mut bell, mut world) = open_bell_world(&room, GUEST_PID as i32, start, 0);
        bell.call(&mut world, "map_enter_p_proc");
        assert_eq!(world.globals[entered], 0);
        world.globals[at] = transpile::package_bus::bits::CURRENT_UNIT;
        bell.call(&mut world, "map_update_p_proc");
        assert_eq!(world.globals[entered], 1, "his package took him in");
    }
}

const QUEST_SCRIPT: u32 = 0x130;

/// The room with the twins as spawners that ask who activates them, two
/// volumes that do it for somebody, and one that does it for the player.
fn spawners() -> Room {
    let (mut source, slice) = room();
    let quest_script = "scn TrQuestScript\nref rWhere\nbegin GameMode\nend\n";
    source.names.push(SourceName {
        form: key(QUEST_SCRIPT),
        sig: "SCPT".to_owned(),
        editor_id: "TrQuestScript".to_owned(),
    });
    source.names.sort();
    source.scripts.insert(
        key(QUEST_SCRIPT),
        SourceScript {
            editor_id: Some("TrQuestScript".to_owned()),
            script_type: 1,
            body: body(quest_script),
        },
    );
    source.quests.get_mut(&key(QUEST)).unwrap().script = Some(key(QUEST_SCRIPT));
    for (script, text) in [
        (
            TWIN_SCRIPT,
            "scn TrTwinScript\nref rWho\n\
             begin OnTriggerEnter player\n\
             set TrQuest.rWhere to GetSelf\n\
             end\n\
             begin OnActivate\n\
             set rWho to GetActionRef\n\
             set TrEntered to TrEntered + 1\n\
             if IsActionRef TrGuestRef == 1\n\
             set TrLeft to TrLeft + 1\n\
             endif\n\
             if IsActionRef player == 1\n\
             set TrLeft to TrLeft + 10\n\
             endif\n\
             if IsActionRef TrBellRef == 1\n\
             set TrLeft to TrLeft + 100\n\
             endif\n\
             if rWho == TrGuestRef\n\
             set TrLeft to TrLeft + 1000\n\
             endif\n\
             if GetSelf == TrTwinBRef\n\
             set TrLeft to TrLeft + 10000\n\
             endif\n\
             end\n",
        ),
        // For the guest, whichever stored itself.
        (
            DOORWAY_SCRIPT,
            "scn TrDoorwayScript\nref rSpawner\n\
             begin OnTriggerEnter player\n\
             if TrQuest.rWhere != 0\n\
             set rSpawner to TrQuest.rWhere\n\
             rSpawner.Activate TrGuestRef 1\n\
             endif\n\
             end\n",
        ),
        // In its own name.
        (
            BELL_SCRIPT,
            "scn TrBellScript\nref rMe\n\
             begin OnTriggerEnter player\n\
             set rMe to GetSelf\n\
             TrTwinARef.Activate rMe 1\n\
             end\n",
        ),
        (
            FUSE_SCRIPT,
            "scn TrFuseScript\n\
             begin OnTriggerEnter player\n\
             TrTwinARef.Activate player 1\n\
             end\n",
        ),
    ] {
        source.scripts.get_mut(&key(script)).unwrap().body = body(text);
    }
    lower_room(&source, &slice)
}

/// A volume runs its `OnActivate` blocks when a script activates it, also
/// out of a variable it stored itself in, and knows who did: a person, the
/// player or another volume (contracts 14.142).
#[test]
fn a_volume_is_activated_and_knows_by_whom() {
    let room = spawners();
    let programs = [R_TWIN_A, R_TWIN_B, R_DOORWAY, R_BELL, R_FUSE].map(|r| {
        let owner = key(r).to_string();
        let mut all = room.out.plan.programs.iter();
        all.find(|p| p.kind == "trigger" && p.owner == owner)
            .expect("a program")
    });
    let entered = global(&room, &SimId::of(SimKind::Global, &key(ENTERED)));
    let left = global(&room, &SimId::of(SimKind::Global, &key(LEFT)));
    let run = |steps: &[(usize, u32)]| {
        let mut world = World::new(room.module.globals.len() + 8, 0);
        for g in room.module.globals_in_allocation_order() {
            world.globals[global(&room, &g.id)] = g.initial;
        }
        // The guest's slot, as the map script exports it: the first.
        world.exports.insert(b"r1".to_vec(), 9);
        let mut locals = programs.map(|p| vec![0; p.local_vars as usize + 4]);
        let mut call = |world: &mut World, i: usize, event: &str| {
            let plan = programs[i];
            let bytes = &room.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
            world.locals = std::mem::take(&mut locals[i]);
            let mut own = Instance::load(&plan.stem, bytes, world);
            match event {
                "step" => step(&mut own, world, world.objects[&DUDE].hex),
                event => {
                    own.call(world, event);
                }
            }
            locals[i] = std::mem::take(&mut world.locals);
        };
        for (i, hex) in steps {
            let player = Obj {
                hex: *hex as i32,
                ..Obj::default()
            };
            world.objects.insert(DUDE, player);
            call(&mut world, *i, "step");
        }
        // The next update: each reads what waits for it, once.
        world.objects.get_mut(&DUDE).unwrap().hex = 100;
        for _ in 0..2 {
            for twin in [0, 1] {
                call(&mut world, twin, "map_update_p_proc");
            }
        }
        (world.globals[entered], world.globals[left])
    };
    let (twin_a, twin_b) = ((0, TWIN_A_HEX), (1, TWIN_B_HEX));
    let (doorway, bell, fuse) = ((2, DOORWAY_HEX), (3, BELL_HEX), (4, FUSE_HEX));
    assert_eq!(run(&[doorway]), (0, 0), "nobody stored itself yet");
    assert_eq!(
        run(&[twin_a, doorway]),
        (1, 1001),
        "the first, for the guest"
    );
    assert_eq!(run(&[twin_a, twin_b, doorway]), (1, 11001), "the newest");
    assert_eq!(run(&[bell]), (1, 100), "by another volume");
    assert_eq!(run(&[fuse]), (1, 10), "by the player");
    // One activation waits at a time: the last given.
    assert_eq!(run(&[fuse, bell]), (1, 100));
}

/// An object and a person as the ones activated: each program, its procedure
/// that reads what waits, and the object that runs.
#[test]
fn an_object_and_a_person_know_who_activates_them() {
    const LEVER_HEX: u32 = CODEBOX_HEX;
    let (mut source, mut slice) = room();
    let asks = |name: &str| {
        format!(
            "scn {name}\nbegin OnActivate\n\
             set TrEntered to TrEntered + 1\n\
             if IsActionRef player == 1\n\
             set TrLeft to TrLeft + 10\n\
             elseif IsActionRef TrBellRef == 1\n\
             set TrLeft to TrLeft + 100\n\
             elseif GetActionRef == TrGuestRef\n\
             set TrLeft to TrLeft + 1000\n\
             endif\n\
             end\n"
        )
    };
    // The code box as a lever; the guest with a script.
    for (script, text) in [
        (CODEBOX_SCRIPT, asks("TrCodeBoxScript")),
        (LATCH_SCRIPT, asks("TrLatchScript")),
        (
            BELL_SCRIPT,
            "scn TrBellScript\nref rMe\nbegin OnTriggerEnter player\n\
             set rMe to GetSelf\n\
             TrCodeBoxRef.Activate rMe 1\nTrGuestRef.Activate rMe 1\nend\n"
                .to_owned(),
        ),
        (
            FUSE_SCRIPT,
            "scn TrFuseScript\nbegin OnTriggerEnter player\n\
             TrCodeBoxRef.Activate player 1\nTrGuestRef.Activate player 1\nend\n"
                .to_owned(),
        ),
        (
            DOORWAY_SCRIPT,
            "scn TrDoorwayScript\nbegin OnTriggerEnter player\n\
             TrCodeBoxRef.Activate TrGuestRef 1\nend\n"
                .to_owned(),
        ),
    ] {
        source.scripts.get_mut(&key(script)).unwrap().body = body(&text);
    }
    source.actors.get_mut(&key(GUEST)).unwrap().script = Some(key(LATCH_SCRIPT));
    source.bases.get_mut(&key(GUEST)).unwrap().script = Some(key(LATCH_SCRIPT));
    source.base_scripts.insert(key(GUEST), key(LATCH_SCRIPT));
    for object in &mut slice.placement.objects {
        if object.reference == Some(key(R_CODEBOX)) {
            object.marker = false;
            object.trigger = None;
            object.object_id = Some(12);
            object.pid = Some(0x0200_0119);
        }
    }
    let mut facts_source = source.clone();
    facts_source
        .base_scripts
        .insert(key(CODEBOX), key(CODEBOX_SCRIPT));
    let room = lower_room(&source, &slice);
    let find = |kind: &str, owner: u32| {
        let owner = key(owner).to_string();
        let mut all = room.out.plan.programs.iter();
        all.find(|p| p.kind == kind && p.owner.starts_with(&owner))
            .unwrap_or_else(|| {
                let all = room.out.plan.programs.iter();
                let all: Vec<_> = all.map(|p| (&p.kind, &p.owner)).collect();
                panic!("no {kind} {owner}: {all:?}")
            })
    };
    let entered = global(&room, &SimId::of(SimKind::Global, &key(ENTERED)));
    let left = global(&room, &SimId::of(SimKind::Global, &key(LEFT)));
    let run = |volume: u32, hex: u32, kind: &str, owner: u32, event: &str| {
        let mut world = World::new(room.module.globals.len() + 8, 0);
        for g in room.module.globals_in_allocation_order() {
            world.globals[global(&room, &g.id)] = g.initial;
        }
        for (id, hex) in [(9, GUEST_HEX), (12, LEVER_HEX)] {
            let object = Obj {
                hex: hex as i32,
                ..Obj::default()
            };
            world.objects.insert(id, object);
        }
        for k in 1..=4 {
            // Every slot of the room is the guest's or the lever's.
            let name = format!("r{k}").into_bytes();
            world.exports.insert(name, if k == 1 { 9 } else { 12 });
        }
        let load = |world: &mut World, plan: &ProgramPlan| {
            let bytes = &room.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
            world.locals = vec![0; plan.local_vars as usize + 4];
            Instance::load(&plan.stem, bytes, world)
        };
        let plan = find("trigger", volume);
        let mut own = load(&mut world, plan);
        step(&mut own, &mut world, hex as i32);
        let plan = find(kind, owner);
        world.self_obj = if owner == GUEST { 9 } else { 12 };
        world.source_obj = 0;
        let mut own = load(&mut world, plan);
        own.call(&mut world, event);
        own.call(&mut world, event);
        (world.globals[entered], world.globals[left])
    };
    let lever = |volume, hex| run(volume, hex, "object", CODEBOX, "map_update_p_proc");
    assert_eq!(lever(R_FUSE, FUSE_HEX), (1, 10), "the player");
    assert_eq!(lever(R_BELL, BELL_HEX), (1, 100), "a volume");
    assert_eq!(lever(R_DOORWAY, DOORWAY_HEX), (1, 1000), "a person");
    let guest = |volume, hex| run(volume, hex, "critter", GUEST, "critter_p_proc");
    assert_eq!(guest(R_FUSE, FUSE_HEX), (1, 10), "the player");
    assert_eq!(guest(R_BELL, BELL_HEX), (1, 100), "a volume");
}

/// The fuse as a spawner: it makes a guest at the marker its link names, one
/// at that one's link and one at a third, and keeps the first and the one
/// before it. The guests have a script.
fn makers() -> Room {
    let (source, slice) = making_room();
    lower_room(&source, &slice)
}

fn making_room() -> (SimSource, SimSlice) {
    let (mut source, mut slice) = room();
    for (script, text) in [
        (
            FUSE_SCRIPT,
            "scn TrFuseScript\nref rPlace\nref rNext\nref rMade\nref rOld\n\
             begin OnTriggerEnter player\n\
             set rPlace to GetLinkedRef\n\
             set rNext to rPlace.GetLinkedRef\n\
             set rOld to rMade\n\
             set rMade to rPlace.PlaceAtMe TrGuest 1\n\
             rMade.StartCombat player\n\
             rNext.PlaceAtMe TrGuest 1\n\
             if rMade != 0\n\
             set TrEntered to TrEntered + 1\n\
             endif\n\
             if rOld == rMade\n\
             set TrEntered to TrEntered + 100\n\
             endif\n\
             end\n\
             begin OnTriggerLeave player\n\
             if rMade.GetDead == 1\n\
             set TrLeft to TrLeft + 1\n\
             else\n\
             rMade.Disable\n\
             endif\n\
             if rOld != 0 && rOld.GetDead == 1\n\
             set TrLeft to TrLeft + 10\n\
             endif\n\
             end\n",
        ),
        (
            BELL_SCRIPT,
            "scn TrBellScript\nshort nMany\nbegin OnTriggerEnter player\n\
             set nMany to 3\nTrLatchRef.PlaceAtMe TrGuest nMany\n\
             set nMany to 0\nTrLatchRef.PlaceAtMe TrGuest nMany\n\
             PlaceAtMe TrGuest 1\nend\n",
        ),
        (LATCH_SCRIPT, "scn TrLatchScript\nbegin OnLoad\nend\n"),
    ] {
        source.scripts.get_mut(&key(script)).unwrap().body = body(text);
    }
    source.actors.get_mut(&key(GUEST)).unwrap().script = Some(key(LATCH_SCRIPT));
    source.bases.get_mut(&key(GUEST)).unwrap().script = Some(key(LATCH_SCRIPT));
    source.base_scripts.insert(key(GUEST), key(LATCH_SCRIPT));
    for (from, to) in [(R_FUSE, R_LATCH), (R_LATCH, R_SEALED)] {
        source.refs.get_mut(&key(from)).unwrap().linked_ref = Some(key(to));
    }
    for object in &mut slice.placement.objects {
        if [R_LATCH, R_SEALED]
            .map(|r| Some(key(r)))
            .contains(&object.reference)
        {
            object.trigger = None;
        }
    }
    (source, slice)
}

struct Making<'r> {
    room: &'r Room,
    world: World,
    fuse_locals: Vec<i32>,
}

impl Making<'_> {
    fn new(room: &Room) -> Making<'_> {
        let mut world = World::new(room.module.globals.len() + 8, 0);
        for g in room.module.globals_in_allocation_order() {
            world.globals[global(room, &g.id)] = g.initial;
        }
        world.makes_from = Some(500);
        let mut making = Making {
            room,
            world,
            fuse_locals: Vec::new(),
        };
        making.load_map();
        making
    }

    /// Every exported variable is empty when a map comes up.
    fn load_map(&mut self) {
        for k in 1..60 {
            self.world.exports.insert(format!("r{k}").into_bytes(), 0);
        }
    }

    fn plan(&self, kind: &str, owner: u32) -> &ProgramPlan {
        let owner = key(owner).to_string();
        let mut all = self.room.out.plan.programs.iter();
        all.find(|p| p.kind == kind && p.owner == owner)
            .expect("a program")
    }

    fn run(&mut self, kind: &str, owner: u32, locals: &mut Vec<i32>, event: &str) {
        let plan = self.plan(kind, owner).clone();
        let bytes = &self.room.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
        locals.resize(plan.local_vars as usize + 4, 0);
        self.world.locals = std::mem::take(locals);
        let mut own = Instance::load(&plan.stem, bytes, &mut self.world);
        own.call(&mut self.world, event);
        *locals = std::mem::take(&mut self.world.locals);
    }

    /// The player onto a hex, and the volume's pass.
    fn step(&mut self, volume: u32, hex: u32) {
        let player = Obj {
            hex: hex as i32,
            ..Obj::default()
        };
        self.world.objects.insert(DUDE, player);
        self.world.source_obj = DUDE;
        let mut locals = std::mem::take(&mut self.fuse_locals);
        self.run("trigger", volume, &mut locals, "spatial_p_proc");
        self.fuse_locals = locals;
    }

    /// What waits for one of the made people, in its own program.
    fn told(&mut self, guest: u32, locals: &mut Vec<i32>) {
        let due = std::mem::take(&mut self.world.timers);
        let (own, others) = due.into_iter().partition(|t| t.0 == guest);
        self.world.timers = others;
        self.world.self_obj = guest;
        let own: Vec<(u32, i32, i32)> = own;
        for (_, _, parameter) in own {
            self.world.fixed = parameter;
            self.run("critter", GUEST, locals, "timed_event_p_proc");
        }
    }

    fn value(&self, form: u32) -> i32 {
        self.world.globals[global(self.room, &SimId::of(SimKind::Global, &key(form)))]
    }
}

/// `X.PlaceAtMe` at a marker or a volume makes the thing on its hex, or
/// beside it, on its map only (contracts 14.162).
#[test]
fn a_thing_is_made_at_a_place_that_is_no_object() {
    let room = makers();
    let mut making = Making::new(&room);
    making.step(R_FUSE, FUSE_HEX);
    // Its own program: the engine's word counts the scripts from 1.
    let own = making.plan("critter", GUEST).row as i32 + 1;
    assert!(making.world.made.iter().all(|(_, program)| *program == own));
    let hexes = |m: &Making| -> Vec<i32> {
        let made = m.world.made.iter();
        made.map(|(o, _)| m.world.objects[o].hex).collect()
    };
    // The test's engine puts a person beside the wanted hex.
    let (latch, sealed) = (LATCH_HEX as i32 + 1, SEALED_HEX as i32 + 1);
    assert_eq!(hexes(&making), [latch, sealed], "by variables");
    making.fuse_locals.clear();
    making.step(R_BELL, BELL_HEX);
    let bell = BELL_HEX as i32 + 1;
    let named = [latch, latch, latch, bell];
    assert_eq!(hexes(&making)[2..], named, "by name, as many as asked for");
    // The place and the ring about it taken: farther off.
    let mut making = Making::new(&room);
    making.world.refusals = 7;
    making.step(R_FUSE, FUSE_HEX);
    let farther = vault_formats::geometry::HexGrid::step(LATCH_HEX as i32, 0, 4);
    assert_eq!(hexes(&making), [farther.unwrap() + 1, sealed]);
    // No free hex at all: nobody, and nobody lost on hex 0.
    let mut making = Making::new(&room);
    making.world.crowded = true;
    making.step(R_FUSE, FUSE_HEX);
    assert!(
        [500, 501]
            .iter()
            .all(|o| !making.world.objects.contains_key(o))
    );
    assert_eq!(making.value(ENTERED), 100, "the variable names nobody");
    // On another map there is no such place.
    let mut making = Making::new(&room);
    making.world.map_index = 2;
    making.step(R_FUSE, FUSE_HEX);
    assert!(making.world.made.is_empty());
    assert_eq!(making.value(ENTERED), 100, "nobody, before and now");
}

/// A marker is no object: a variable that holds one is told from an empty one
/// by its number, whichever way the script asks (contracts 14.163).
#[test]
fn a_variable_that_holds_a_marker_is_not_empty() {
    let (mut source, slice) = making_room();
    source.scripts.get_mut(&key(FUSE_SCRIPT)).unwrap().body = body(
        "scn TrFuseScript\nref rPlace\nref rNone\nref rPast\n\
         begin OnTriggerEnter player\n\
         set rPlace to GetLinkedRef\n\
         set rNone to rPlace.GetLinkedRef\n\
         set rPast to rNone.GetLinkedRef\n\
         if rPlace == 0 || rNone == 0\nset TrEntered to TrEntered + 1\nendif\n\
         if rPlace != 0\nset TrEntered to TrEntered + 10\nendif\n\
         if 0 == rPlace\nset TrEntered to TrEntered + 100\nendif\n\
         if rPlace\nset TrEntered to TrEntered + 1000\nendif\n\
         if rPlace && rNone != 0\nset TrEntered to TrEntered + 10000\nendif\n\
         if rPast\nset TrLeft to TrLeft + 1\nendif\n\
         if rPast == 0\nset TrLeft to TrLeft + 10\nendif\nend\n",
    );
    let room = lower_room(&source, &slice);
    let mut making = Making::new(&room);
    making.step(R_FUSE, FUSE_HEX);
    assert_eq!(making.value(ENTERED), 11010);
    assert_eq!(making.value(LEFT), 10, "the last one is linked to nothing");
}

/// How far the player is from a marker a variable holds, and a move onto it:
/// the same as by the marker's name (contracts 14.169).
#[test]
fn a_marker_in_a_variable_has_a_place() {
    let run = |ask: &str, map: i32| {
        let (mut source, slice) = making_room();
        source.scripts.get_mut(&key(FUSE_SCRIPT)).unwrap().body = body(&format!(
            "scn TrFuseScript\nref rPlace\nref rNext\nref rNone\n\
             begin OnTriggerEnter player\n\
             set rPlace to GetLinkedRef\nset rNext to rPlace.GetLinkedRef\n{ask}\nend\n"
        ));
        let room = lower_room(&source, &slice);
        let mut making = Making::new(&room);
        making.world.map_index = map;
        making.step(R_FUSE, FUSE_HEX);
        let player = &making.world.objects[&DUDE];
        (making.value(ENTERED), player.hex, player.elevation)
    };
    let far = |ask: &str, map| run(&format!("set TrEntered to {ask}"), map).0;
    let named = far("player.GetDistance TrLatchRef", 1);
    assert!(named > 0 && named < 1_000_000, "{named}");
    assert_eq!(far("player.GetDistance rPlace", 1), named);
    assert_eq!(far("rPlace.GetDistance player", 1), named);
    let next = far("player.GetDistance TrSealedRef", 1);
    assert_eq!(far("player.GetDistance rNext", 1), next);
    assert_ne!(named, next, "each its own hex");
    assert_eq!(far("player.GetDistance rPlace", 2), 1_000_000);
    assert_eq!(far("player.GetDistance rNone", 1), 1_000_000);
    let by_name = run("player.MoveTo TrLatchRef", 1);
    assert_eq!(by_name.1, LATCH_HEX as i32);
    assert_eq!(run("player.MoveTo rPlace", 1), by_name);
    assert_eq!(run("player.MoveTo rNext", 1).1, SEALED_HEX as i32);
    assert_eq!(run("player.MoveTo rNone", 1).1, FUSE_HEX as i32);
}

/// A marker a script moves is where it was moved to: what is made there, who
/// is moved there and how far it is go by that (contracts 14.169).
#[test]
fn a_marker_a_script_moves_is_there() {
    let making = |lines: &str, map: i32| {
        let (mut source, slice) = making_room();
        source.scripts.get_mut(&key(FUSE_SCRIPT)).unwrap().body = body(&format!(
            "scn TrFuseScript\nref rNobody\nbegin OnTriggerEnter player\n{lines}\n\
             set TrEntered to player.GetDistance TrLatchRef\n\
             TrLatchRef.PlaceAtMe TrGuest 1\nend\n"
        ));
        let room = lower_room(&source, &slice);
        let mut making = Making::new(&room);
        making.world.map_index = map;
        making.step(R_FUSE, FUSE_HEX);
        let made = making.world.made.iter();
        let hexes: Vec<i32> = made.map(|(o, _)| making.world.objects[o].hex).collect();
        (making.value(ENTERED), hexes)
    };
    // The test's engine puts a person beside the wanted hex.
    let beside = |hex: i32| vec![hex + 1];
    let hex = FUSE_HEX as i32;
    let (far, own) = making("", 1);
    assert_eq!(own, beside(LATCH_HEX as i32));
    let onto = making("TrLatchRef.MoveTo player", 1);
    assert_eq!(onto, (0, beside(hex)));
    // One hex to the east; and from far away, eight at most.
    let step = making("TrLatchRef.MoveTo player 75 0", 1);
    assert_eq!(step.0, transpile::packages::UNITS_PER_HEX);
    assert_ne!(step.1, beside(hex));
    let aside = making("TrLatchRef.MoveTo player 5500 2500", 1);
    assert_eq!(aside.0, 8 * transpile::packages::UNITS_PER_HEX);
    // Onto another marker, by its name.
    let sealed = making("TrLatchRef.MoveTo TrSealedRef", 1);
    assert_eq!(sealed.1, beside(SEALED_HEX as i32));
    // On another map the player is where he is, the marker comes to him.
    assert_eq!(making("TrLatchRef.MoveTo player", 2), (0, beside(hex)));
    // Moved to one on a map he is not on: nothing is made here.
    let away = making("TrLatchRef.MoveTo TrSealedRef", 2);
    assert_eq!(away, (1_000_000, Vec::new()));
    // Nobody to move it to: it stays.
    let stays = making("TrLatchRef.MoveTo rNobody", 1);
    assert_eq!(stays, (far, own));
}

/// A rigged computer: the use of its front activates its back out of a
/// variable, and the back's blocks run, for nobody's hand (contracts 14.229).
#[test]
fn a_thing_in_a_variable_is_activated() {
    const BACK: u32 = 12;
    let (mut source, mut slice) = making_room();
    let front = source.refs.get_mut(&key(R_FUSE)).unwrap();
    front.linked_ref = Some(key(R_CODEBOX));
    source.scripts.get_mut(&key(FUSE_SCRIPT)).unwrap().body = body(
        "scn TrFuseScript\nref rBack\nbegin OnTriggerEnter player\n\
         set rBack to GetLinkedRef\nrBack.Activate rBack 1\nend\n",
    );
    source.scripts.get_mut(&key(CODEBOX_SCRIPT)).unwrap().body = body(
        "scn TrCodeBoxScript\nbegin OnActivate\nif IsActionRef player == 1\n\
         set TrLeft to TrLeft + 1\nelse\nset TrEntered to TrEntered + 1\nendif\nend\n",
    );
    for object in &mut slice.placement.objects {
        if object.reference == Some(key(R_CODEBOX)) {
            object.marker = false;
            object.trigger = None;
            object.object_id = Some(BACK);
            object.pid = Some(0x0200_0119);
        }
    }
    let room = lower_room(&source, &slice);
    assert_eq!(
        room.module.held_things.iter().collect::<Vec<_>>(),
        [&key(R_CODEBOX)]
    );
    let mut making = Making::new(&room);
    making.step(R_FUSE, FUSE_HEX);
    assert!(making.world.used.is_empty(), "a thing uses nothing by hand");
    let back = Obj {
        pid: 0x0200_0119,
        hex: CODEBOX_HEX as i32,
        ..Obj::default()
    };
    making.world.objects.insert(BACK, back);
    making.world.self_obj = BACK;
    for _ in 0..2 {
        making.run("object", CODEBOX, &mut Vec::new(), "map_update_p_proc");
    }
    let counted = (making.value(ENTERED), making.value(LEFT));
    assert_eq!(counted, (1, 0), "once, and not by the player");
}

/// `X.FireWeapon W` hurts the first living one to be seen on the gun's line,
/// whether the gun is named, held by a variable or the running object, and
/// nobody where no line is known (contracts 14.184).
#[test]
fn a_scripts_shot_hits_the_first_in_its_line() {
    use vault_formats::geometry::HexGrid;
    const SHOTGUN: u32 = 0x130;
    const LEVER: u32 = 12;
    // A line between two of the six directions, as most guns point: going by
    // the direction to its end would leave it. More steps than one number
    // of the program holds.
    let along = |from: u32, n: i32| {
        let side = |i: i32| if i % 3 == 0 { 1 } else { 2 };
        (0..n).fold(from as i32, |h, i| HexGrid::step(h, side(i), 1).unwrap())
    };
    let reach = 12;
    let shot = |kind: i32, sound: Option<u8>| transpile::lowered::Shot {
        damage: [18, 42],
        kind,
        range: 10,
        sound,
    };
    // `people`: object, steps from the gun, dead, hidden.
    let fire = |line: &str,
                own: bool,
                shot: transpile::lowered::Shot,
                people: &[(u32, i32, bool, bool)],
                map: i32| {
        let (mut source, mut slice) = making_room();
        source.names.push(SourceName {
            form: key(SHOTGUN),
            sig: "WEAP".to_owned(),
            editor_id: "TrShotgun".to_owned(),
        });
        source.names.sort();
        let fuse = if own {
            "TrCodeBoxRef.Activate TrBellRef 1"
        } else {
            line
        };
        source.scripts.get_mut(&key(FUSE_SCRIPT)).unwrap().body = body(&format!(
            "scn TrFuseScript\nref rPlace\nbegin OnTriggerEnter player\n\
             set rPlace to GetLinkedRef\n{fuse}\nend\n"
        ));
        let lever = if own { line } else { "" };
        source.scripts.get_mut(&key(CODEBOX_SCRIPT)).unwrap().body = body(&format!(
            "scn TrCodeBoxScript\nbegin OnActivate\n{lever}\nend\n"
        ));
        for object in &mut slice.placement.objects {
            if own && object.reference == Some(key(R_CODEBOX)) {
                object.marker = false;
                object.trigger = None;
                object.object_id = Some(LEVER);
                object.pid = Some(0x0200_0119);
            }
        }
        let guns = [(R_LATCH, LATCH_HEX), (R_CODEBOX, CODEBOX_HEX)];
        let facing = transpile::source::SourceFacing {
            turn: [0, 0],
            at: [0, 0, 0],
        };
        for (gun, _) in guns {
            source.facings.insert(key(gun), facing);
        }
        let room = lower_room_with(&source, &slice, |facts| {
            facts.shots.insert(key(SHOTGUN), shot.clone());
            for (gun, hex) in guns {
                let hexes = (0..=reach).map(|n| along(hex, n) as u32).collect();
                let line = transpile::lowered::GunLine {
                    elevation: 0,
                    hexes,
                };
                facts.gun_lines.insert((key(SHOTGUN), key(gun)), line);
            }
        });
        let found = &room.module.runtime.guns;
        let gun = if own { R_CODEBOX } else { R_LATCH };
        assert!(
            found
                .get(&key(SHOTGUN))
                .is_some_and(|g| g.contains_key(&key(gun))),
            "{line}: {found:?}"
        );
        let mut making = Making::new(&room);
        making.world.map_index = map;
        let from = if own { CODEBOX_HEX } else { LATCH_HEX };
        for (id, steps, dead, hidden) in people {
            let person = Obj {
                pid: GUEST_PID as i32,
                hex: along(from, *steps),
                dead: *dead,
                hidden: *hidden,
                ..Obj::default()
            };
            making.world.objects.insert(*id, person);
        }
        making.step(R_FUSE, FUSE_HEX);
        if own {
            let lever = Obj {
                pid: 0x0200_0119,
                hex: CODEBOX_HEX as i32,
                ..Obj::default()
            };
            making.world.objects.insert(LEVER, lever);
            making.world.self_obj = LEVER;
            making.run("object", CODEBOX, &mut Vec::new(), "map_update_p_proc");
        }
        making.world
    };
    let hit = |world: &World| world.hits.iter().map(|h| h.0).collect::<Vec<_>>();
    let plain = || shot(0, Some(b'R'));
    let two = [(21, 5, false, false), (20, 3, false, false)];
    for (line, own) in [
        ("TrLatchRef.FireWeapon TrShotgun", false),
        ("rPlace.FireWeapon TrShotgun", false),
        ("FireWeapon TrShotgun", true),
    ] {
        let world = fire(line, own, plain(), &two, 1);
        assert_eq!(hit(&world), [20], "{line}: the nearer one");
        let (_, damage, kind) = world.hits[0];
        assert!((18..=42).contains(&damage) && kind == 0, "{line}: {damage}");
        assert_eq!(world.sounds, ["WAR1XXX1"], "{line}");
        assert!(world.explosions.is_empty());
        // The dead and the hidden are passed over.
        let gone = [
            (20, 1, true, false),
            (22, 2, false, true),
            (21, 6, false, false),
        ];
        assert_eq!(hit(&fire(line, own, plain(), &gone, 1)), [21], "{line}");
        // At its end, behind it, and on another map.
        let end = [(20, reach, false, false)];
        assert_eq!(hit(&fire(line, own, plain(), &end, 1)), [20], "{line}");
        let behind = [(20, reach + 1, false, false)];
        let world = fire(line, own, plain(), &behind, 1);
        assert!(world.hits.is_empty() && world.sounds.len() == 1, "{line}");
        assert!(fire(line, own, plain(), &two, 2).hits.is_empty(), "{line}");
    }
    // A missile is seen to burst where it strikes.
    let line = "TrLatchRef.FireWeapon TrShotgun";
    let world = fire(line, false, shot(6, None), &two, 1);
    assert_eq!(world.explosions, [(along(LATCH_HEX, 3), 0, 0)]);
    assert!(world.sounds.is_empty());
    let world = fire(line, false, shot(6, None), &[], 1);
    assert_eq!(world.explosions, [(along(LATCH_HEX, reach), 0, 0)]);
}

/// Half a scene is worse than none: where one of the people a script makes
/// at its variables' places has no prototype, nobody comes (14.163).
#[test]
fn a_script_makes_all_its_people_or_none() {
    let (source, mut slice) = making_room();
    let guest = Some(key(GUEST));
    slice.placement.objects.retain(|o| o.base != guest);
    let room = lower_room(&source, &slice);
    let mut making = Making::new(&room);
    making.step(R_FUSE, FUSE_HEX);
    assert!(making.world.made.is_empty());
    assert_eq!(making.value(ENTERED), 100, "the variable names nobody");
}

/// Somebody nobody placed: its prototype and its goods are the map stage's
/// (contracts 14.163), and it has its own program all the same.
#[test]
fn a_made_person_that_stands_nowhere_comes_with_its_goods() {
    const GUEST_PID: u32 = 0x0100_0777;
    const RIFLE: u32 = 0x21;
    const ROUNDS: u32 = 0x22;
    let (source, mut slice) = making_room();
    let guest = Some(key(GUEST));
    slice.placement.objects.retain(|o| o.base != guest);
    let kit = vec![(RIFLE, 1, true), (ROUNDS, 3, false)];
    let room = lower_room_with(&source, &slice, |facts| {
        facts.pids.insert(key(GUEST), GUEST_PID);
        facts.made.insert(key(GUEST), kit.clone());
    });
    let mut making = Making::new(&room);
    making.step(R_FUSE, FUSE_HEX);
    let own = making.plan("critter", GUEST).row as i32 + 1;
    let people: Vec<u32> = making
        .world
        .made
        .iter()
        .filter(|(_, program)| *program == own)
        .map(|(o, _)| *o)
        .collect();
    assert_eq!(people.len(), 2, "{:?}", making.world.made);
    let each = |with: [(u32, i32); 2]| -> Vec<(u32, i32, i32)> {
        let people = people.iter();
        people
            .flat_map(|who| with.map(|(pid, n)| (*who, pid as i32, n)))
            .collect()
    };
    assert_eq!(making.world.given, each([(RIFLE, 1), (ROUNDS, 3)]));
    let held: Vec<(u32, i32)> = people.iter().map(|who| (*who, RIFLE as i32)).collect();
    assert_eq!(making.world.put_on, held, "the rifle, not the rounds");
    // Nobody made (no free hex): nothing lies about.
    let mut making = Making::new(&room);
    making.world.crowded = true;
    making.step(R_FUSE, FUSE_HEX);
    assert!(making.world.given.is_empty());
    assert_eq!(making.world.made.len(), 2, "the two who found no place");
}

/// A container nobody placed: with its contents, and its script answers the
/// hand (contracts 14.185).
#[test]
fn a_made_container_has_its_contents_and_its_script() {
    const CRATE_PID: u32 = 0x777;
    const STIMPAK: u32 = 0x28;
    let (mut source, mut slice) = making_room();
    let guest = Some(key(GUEST));
    slice.placement.objects.retain(|o| o.base != guest);
    source.actors.remove(&key(GUEST));
    source.bases.get_mut(&key(GUEST)).unwrap().sig = "CONT".to_owned();
    let hand = "scn TrLatchScript\nbegin OnActivate\nset TrLeft to 7\nend\n";
    source.scripts.get_mut(&key(LATCH_SCRIPT)).unwrap().body = body(hand);
    let room = lower_room_with(&source, &slice, |facts| {
        facts.pids.insert(key(GUEST), CRATE_PID);
        let script = SimId::of(SimKind::Script, &key(LATCH_SCRIPT));
        facts.base_scripts.insert(key(GUEST), script);
        facts.made.insert(key(GUEST), vec![(STIMPAK, 5, false)]);
    });
    let mut making = Making::new(&room);
    making.step(R_FUSE, FUSE_HEX);
    let own = making.plan("object", GUEST).row as i32 + 1;
    let made = making.world.made.iter();
    let crates: Vec<u32> = made
        .filter(|(_, sid)| *sid == own)
        .map(|(o, _)| *o)
        .collect();
    assert_eq!(crates.len(), 2, "{:?}", making.world.made);
    let full = crates.iter().map(|c| (*c, STIMPAK as i32, 5));
    assert_eq!(making.world.given, full.collect::<Vec<_>>());
    assert!(making.world.put_on.is_empty());
    making.world.self_obj = crates[0];
    making.world.source_obj = DUDE;
    making.run("object", GUEST, &mut Vec::new(), "use_p_proc");
    assert_eq!(making.value(LEFT), 7);
}

/// The variable names the thing made: it fights, it is hidden, its death is
/// seen; a second one is another one, and the first keeps its name in the
/// variable that took it (contracts 14.162).
#[test]
fn a_variable_keeps_what_was_made_for_it() {
    let room = makers();
    let mut making = Making::new(&room);
    making.step(R_FUSE, FUSE_HEX);
    assert_eq!(making.world.attacks, [(500, DUDE)]);
    assert_eq!(making.value(ENTERED), 1);
    making.step(R_FUSE, 100);
    assert!(making.world.objects[&500].hidden, "the made one");
    assert!(!making.world.objects[&501].hidden, "not the other");
    // Two more rounds: each time a new one, and the one before.
    for (round, newest) in [(2, 502), (3, 504)] {
        making.step(R_FUSE, FUSE_HEX);
        assert_eq!(making.world.attacks.last(), Some(&(newest, DUDE)));
        assert_eq!(making.value(ENTERED), round, "another one");
        making.world.objects.get_mut(&(newest - 2)).unwrap().dead = true;
        let before = making.value(LEFT);
        making.step(R_FUSE, 100);
        assert_eq!(making.value(LEFT) - before, 10, "the one before is dead");
    }
}

/// A save in the middle: after the load the variable still names the person,
/// whose own program knows the number (contracts 14.162).
#[test]
fn a_made_person_is_found_again_after_a_load() {
    let room = makers();
    let mut making = Making::new(&room);
    making.step(R_FUSE, FUSE_HEX);
    let mut first = Vec::new();
    making.told(500, &mut first);
    // The load: other references, empty variables, the program's locals.
    let load = |making: &mut Making, locals: &mut Vec<i32>, old: u32, new: u32| {
        let person = making.world.objects.remove(&old).unwrap();
        making.world.objects.insert(new, person);
        making.world.self_obj = new;
        making.run("critter", GUEST, locals, "map_enter_p_proc");
    };
    making.load_map();
    load(&mut making, &mut first, 500, 700);
    making.world.objects.get_mut(&700).unwrap().dead = true;
    making.step(R_FUSE, 100);
    assert_eq!(making.value(LEFT), 1, "its death is seen");
    // Two more: the first one's number goes to the third, and it is told.
    let (mut second, mut third) = (Vec::new(), Vec::new());
    making.step(R_FUSE, FUSE_HEX);
    making.told(502, &mut second);
    making.step(R_FUSE, 100);
    making.step(R_FUSE, FUSE_HEX);
    making.told(700, &mut first);
    making.told(504, &mut third);
    making.load_map();
    load(&mut making, &mut third, 504, 804);
    load(&mut making, &mut second, 502, 802);
    // Last, so that it would take the name if it still had it.
    load(&mut making, &mut first, 700, 800);
    making.world.objects.get_mut(&802).unwrap().dead = true;
    let before = making.value(LEFT);
    making.step(R_FUSE, 100);
    assert!(making.world.objects[&804].hidden, "the newest, alive");
    assert_eq!(making.value(LEFT) - before, 10, "the one before, dead");
}

/// A volume's `OnLoad` runs at each map entry, before anybody is looked for;
/// a hidden one's waits until a script switches it on, and runs then, once
/// for each time (contracts 14.149).
#[test]
fn a_volume_loads_with_its_map() {
    let (mut source, slice) = room();
    let mut write = |script: u32, text: &str| {
        let script = source.scripts.get_mut(&key(script)).expect("a script");
        script.body = body(text);
    };
    write(
        CODEBOX_SCRIPT,
        "scn TrCodeBoxScript\n\
         begin OnTriggerEnter player\nset TrEntered to TrEntered * 10\nend\n\
         begin OnLoad\nset TrEntered to TrEntered + 1\nend\n",
    );
    // Nothing but an `OnLoad`, and nothing that switches it.
    write(
        FUSE_SCRIPT,
        "scn TrFuseScript\nbegin OnLoad\nset TrLeft to TrLeft + 1\nend\n",
    );
    let room = lower_room(&source, &slice);
    let entered = global(&room, &SimId::of(SimKind::Global, &key(ENTERED)));
    let left = global(&room, &SimId::of(SimKind::Global, &key(LEFT)));
    let group = global(&room, &SimId::of(SimKind::Group, &key(R_CODEBOX)));
    let load = |reference: u32, hex: u32| {
        let programs = &room.out.plan.programs;
        let owner = key(reference).to_string();
        let plan = programs
            .iter()
            .find(|p| p.kind == "trigger" && p.owner == owner)
            .expect("the volume's program");
        let mut world = World::new(room.module.globals.len() + 8, plan.local_vars as usize + 4);
        for g in room.module.globals_in_allocation_order() {
            world.globals[global(&room, &g.id)] = g.initial;
        }
        let player = Obj {
            hex: hex as i32,
            ..Obj::default()
        };
        world.objects.insert(DUDE, player);
        let bytes = &room.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
        (Instance::load(&plan.stem, bytes, &mut world), world)
    };

    let (mut fuse, mut world) = load(R_FUSE, 1);
    for (procedure, times) in [
        ("map_enter_p_proc", 1),
        ("map_update_p_proc", 1),
        ("map_enter_p_proc", 2),
    ] {
        fuse.call(&mut world, procedure);
        assert_eq!(world.globals[left], times, "{procedure}");
    }

    // The player stands in it at his arrival: first its load, then his entry.
    let (mut volume, mut world) = load(R_CODEBOX, CODEBOX_HEX);
    volume.call(&mut world, "map_enter_p_proc");
    assert_eq!(world.globals[entered], 10);

    let (mut volume, mut world) = load(R_CODEBOX, 1);
    let mut run = |shown: i32, procedure: &str| {
        world.globals[group] = shown;
        volume.call(&mut world, procedure);
        world.globals[entered]
    };
    assert_eq!(run(0, "map_enter_p_proc"), 0, "hidden");
    assert_eq!(run(0, "map_update_p_proc"), 0);
    assert_eq!(run(1, "map_update_p_proc"), 1, "switched on");
    assert_eq!(run(1, "map_update_p_proc"), 1, "once");
    assert_eq!(run(0, "map_update_p_proc"), 1);
    assert_eq!(run(1, "map_update_p_proc"), 2, "and again");
    assert_eq!(run(1, "map_enter_p_proc"), 3, "each arrival");
    assert_eq!(run(1, "map_update_p_proc"), 3);
}

/// A volume that makes a thing when somebody comes in looks, on a return,
/// only at the update its entry asked for (contracts 14.212): the engine
/// makes nothing while a saved map loads.
#[test]
fn a_volume_that_makes_a_thing_waits_on_a_return() {
    let (mut source, slice) = making_room();
    let script = source.scripts.get_mut(&key(CODEBOX_SCRIPT)).expect("one");
    script.body = body(
        "scn TrCodeBoxScript\nbegin OnTriggerEnter player\n\
         TrLatchRef.PlaceAtMe TrGuest 1\nset TrEntered to TrEntered + 1\nend\n",
    );
    let room = lower_room(&source, &slice);
    let entered = global(&room, &SimId::of(SimKind::Global, &key(ENTERED)));
    let owner = key(R_CODEBOX).to_string();
    let plan = room
        .out
        .plan
        .programs
        .iter()
        .find(|p| p.kind == "trigger" && p.owner == owner)
        .expect("the volume's program");
    let mut world = World::new(room.module.globals.len() + 8, plan.local_vars as usize + 4);
    for g in room.module.globals_in_allocation_order() {
        world.globals[global(&room, &g.id)] = g.initial;
    }
    let player = Obj {
        hex: 1,
        ..Obj::default()
    };
    world.objects.insert(DUDE, player);
    let bytes = &room.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
    let mut volume = Instance::load(&plan.stem, bytes, &mut world);
    let mut run = |hex: i32, procedure: &str| {
        world.objects.get_mut(&DUDE).expect("the player").hex = hex;
        volume.call(&mut world, procedure);
        world.globals[entered]
    };
    let inside = CODEBOX_HEX as i32;
    assert_eq!(run(inside, "map_enter_p_proc"), 1, "the first visit");
    assert_eq!(run(1, "map_update_p_proc"), 1, "he goes");
    assert_eq!(run(inside, "map_enter_p_proc"), 1, "a saved map loads");
    assert_eq!(run(inside, "map_update_p_proc"), 1, "the load's update");
    assert_eq!(run(inside, "map_update_p_proc"), 2, "the entry's own");
    assert_eq!(run(inside, "map_update_p_proc"), 2, "once");
}

/// A placed thing with a trigger block (contracts 14.187): a step on it sets
/// it off once, whoever steps, and one disarmed or taken away stays silent.
#[test]
fn a_placed_thing_notices_who_steps_on_it() {
    use transpile::lowered::Tread;
    const WIRE: u32 = 12;
    const WIRE_PID: i32 = 0x0200_0119;
    const HEX: i32 = CODEBOX_HEX as i32;
    let (mut source, mut slice) = room();
    source.scripts.get_mut(&key(CODEBOX_SCRIPT)).unwrap().body = body(
        "scn TrCodeBoxScript\nshort tripped\nref who\n\
         begin OnTriggerEnter\nset who to GetActionRef\n\
         if tripped == 0\nset tripped to 1\nset TrEntered to TrEntered + 1\n\
         if who == player\nset TrEntered to TrEntered + 10\nendif\nendif\nend\n\
         begin OnTriggerLeave player\nset TrLeft to TrLeft + 1\nend\n\
         begin OnActivate\nset tripped to 1\nend\n\
         begin GameMode\nset TrLeft to TrLeft + 100\nend\n",
    );
    for object in &mut slice.placement.objects {
        if object.reference == Some(key(R_CODEBOX)) {
            object.marker = false;
            object.trigger = None;
            object.object_id = Some(WIRE);
            object.pid = Some(WIRE_PID as u32);
        }
    }
    let on = Tread {
        radius: 1,
        sides: None,
        low: true,
    };
    let without = lower_room(&source, &slice);
    assert!(without.out.plan.programs.iter().all(|p| p.kind != "tread"));
    let room = lower_room_with(&source, &slice, |facts| {
        facts.treads.insert(key(R_CODEBOX), on.clone());
    });
    let low = |room: &Room| -> Vec<u32> {
        let maps = room.out.plan.maps.iter();
        maps.flat_map(|m| m.low.iter().copied()).collect()
    };
    assert_eq!((low(&without), low(&room)), (vec![], vec![WIRE]));
    let find = |kind: &str, owner: u32| {
        let owner = key(owner).to_string();
        let mut all = room.out.plan.programs.iter();
        all.find(|p| p.kind == kind && p.owner.starts_with(&owner))
            .unwrap_or_else(|| panic!("no {kind} {owner}"))
    };
    let (around, thing) = (find("tread", R_CODEBOX), find("object", CODEBOX));
    // One hex wider than the thing, so that the step off it is seen.
    let mut sites = spatial_sites(&room).into_iter();
    let site = sites.find(|(_, _, row)| *row == around.row);
    assert_eq!(site, Some((HEX, 2, around.row)));

    struct Trap<'a> {
        world: World,
        programs: [(&'a ProgramPlan, &'a [u8], Vec<i32>); 2],
    }
    impl Trap<'_> {
        /// Runs a procedure of the spatial script (0) or the thing (1).
        fn run(&mut self, which: usize, event: &str) {
            let (plan, bytes, locals) = &mut self.programs[which];
            self.world.locals = std::mem::take(locals);
            self.world.self_obj = [0, WIRE][which];
            let mut own = Instance::load(&plan.stem, bytes, &mut self.world);
            own.call(&mut self.world, event);
            *locals = std::mem::take(&mut self.world.locals);
        }
        /// Somebody steps on a hex; how many events the thing got for it.
        fn step(&mut self, who: u32, steps: i32) -> usize {
            let to = vault_formats::geometry::HexGrid::step(HEX, 1, steps).unwrap();
            self.world.objects.get_mut(&who).unwrap().hex = to;
            self.world.source_obj = who;
            self.world.timers.clear();
            self.run(0, "spatial_p_proc");
            let told = std::mem::take(&mut self.world.timers);
            for (object, _, param) in &told {
                assert_eq!(*object, WIRE);
                self.world.fixed = *param;
                self.run(1, "timed_event_p_proc");
            }
            told.len()
        }
    }
    let entered = global(&room, &SimId::of(SimKind::Global, &key(ENTERED)));
    let left = global(&room, &SimId::of(SimKind::Global, &key(LEFT)));
    let trap = || {
        let mut world = World::new(room.module.globals.len() + 8, 0);
        for g in room.module.globals_in_allocation_order() {
            world.globals[global(&room, &g.id)] = g.initial;
        }
        for (id, pid, hex) in [
            (DUDE, 1 << 24, 0),
            (9, (1 << 24) + 7, 0),
            (8, (1 << 24) + 7, HEX),
            (WIRE, WIRE_PID, HEX),
        ] {
            let object = Obj {
                pid,
                hex,
                dead: id == 8,
                ..Obj::default()
            };
            world.objects.insert(id, object);
        }
        Trap {
            world,
            programs: [around, thing].map(|plan| {
                let bytes = &room.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
                (plan, bytes.as_slice(), vec![0; plan.local_vars as usize])
            }),
        }
    };
    let values = |t: &Trap<'_>| (t.world.globals[entered], t.world.globals[left]);

    // Beside it nothing; on it once; along it nothing more; off it.
    let mut one = trap();
    assert_eq!(one.step(DUDE, 2), 0);
    assert_eq!(one.step(DUDE, 1), 1);
    assert_eq!(values(&one), (11, 0));
    assert_eq!(one.step(DUDE, 0), 0);
    assert_eq!(one.step(DUDE, 2), 1);
    assert_eq!(values(&one), (11, 1));
    // Sprung is sprung: the thing itself remembers.
    assert_eq!(one.step(DUDE, 1), 1);
    assert_eq!(values(&one), (11, 1));

    // Somebody else, told from the body of his like that lies nearer; his
    // step off it is no block's.
    let mut other = trap();
    assert_eq!(other.step(9, 1), 1);
    assert_eq!(values(&other), (1, 0));
    assert_eq!(other.step(9, 2), 0);
    // He is gone when the thing hears of it: nobody stepped.
    let mut gone = trap();
    gone.world.objects.get_mut(&9).unwrap().hidden = true;
    gone.world.fixed = (1 << 24) + 7;
    gone.run(1, "timed_event_p_proc");
    assert_eq!(values(&gone), (0, 0));

    // Disarmed by hand.
    let mut disarmed = trap();
    disarmed.world.source_obj = DUDE;
    disarmed.run(1, "use_p_proc");
    disarmed.step(DUDE, 1);
    assert_eq!(values(&disarmed), (0, 0));

    // Taken away by its script.
    let mut away = trap();
    away.world.objects.get_mut(&WIRE).unwrap().hidden = true;
    assert_eq!(away.step(DUDE, 1), 0);

    // Left by a door while on it: coming back is a new step.
    let mut back = trap();
    back.step(DUDE, 1);
    back.run(0, "map_enter_p_proc");
    assert_eq!(back.step(DUDE, 1), 1);

    // Its own tick still runs.
    let mut ticking = trap();
    ticking.run(1, "map_enter_p_proc");
    let (_, _, tick) = ticking.world.timers[0];
    ticking.world.fixed = tick;
    ticking.run(1, "timed_event_p_proc");
    assert_eq!(values(&ticking), (0, 100));
}

/// A shot with a weapon that lights gas goes through a cloud between the one
/// who shoots and the one shot at, and the cloud's own block hears it; a
/// weapon its list does not name, a shot past it, on another storey or long
/// ago does nothing (contracts 14.229).
#[test]
fn a_shot_through_a_cloud_is_heard_by_it() {
    use transpile::lowered::Tread;
    use vault_formats::geometry::HexGrid;
    const CLOUD: u32 = 12;
    const CLOUD_PID: i32 = 0x0200_0119;
    const HEX: i32 = CODEBOX_HEX as i32;
    const LIST: u32 = 0x131;
    const FLAME: u32 = 0x130;
    const PISTOL: u32 = 0x132;
    let (mut source, mut slice) = room();
    for (form, sig, name) in [
        (LIST, "FLST", "TrSparks"),
        (FLAME, "WEAP", "TrFlame"),
        (PISTOL, "WEAP", "TrPistol"),
    ] {
        source.names.push(SourceName {
            form: key(form),
            sig: sig.to_owned(),
            editor_id: name.to_owned(),
        });
    }
    source.names.sort();
    source.form_lists.insert(key(LIST), vec![key(FLAME)]);
    source.scripts.get_mut(&key(CODEBOX_SCRIPT)).unwrap().body = body(
        "scn TrCodeBoxScript\n\
         begin OnHitWith TrSparks\nset TrEntered to TrEntered + 1\nend\n\
         begin OnTriggerEnter\nset TrLeft to TrLeft + 1\nend\n",
    );
    for object in &mut slice.placement.objects {
        if object.reference == Some(key(R_CODEBOX)) {
            object.marker = false;
            object.trigger = None;
            object.object_id = Some(CLOUD);
            object.pid = Some(CLOUD_PID as u32);
        }
    }
    let lowered = |source: &SimSource| {
        lower_room_with(source, &slice, |facts| {
            let on = Tread {
                radius: 1,
                sides: None,
                low: false,
            };
            facts.treads.insert(key(R_CODEBOX), on);
            facts.pids.insert(key(FLAME), 130);
            facts.pids.insert(key(PISTOL), 132);
        })
    };
    let hooked = |room: &Room| {
        let mut hooks = room.out.plan.hooks.iter();
        hooks.any(|h| h.procedure == "shot")
    };
    // Without a cloud nobody listens to shots.
    assert!(!hooked(&lowered(&source)));
    let thing = transpile::source::SourceTrodden {
        turn: 0,
        scale: 1000,
        bounds: [[-60, 60], [-60, 60]],
        top: 100,
    };
    source.trodden.insert(key(R_CODEBOX), thing);
    let room = lowered(&source);
    assert!(hooked(&room));
    let find = |kind: &str| {
        let mut all = room.out.plan.programs.iter();
        let of = |p: &&ProgramPlan| p.kind == kind;
        let own = key(CODEBOX).to_string();
        let mine = |p: &&ProgramPlan| kind != "object" || p.owner.starts_with(&own);
        all.find(|p| of(p) && mine(p)).expect("a program")
    };
    let (shots, around, cloud) = (find("shots"), find("tread"), find("object"));
    let entered = global(&room, &SimId::of(SimKind::Global, &key(ENTERED)));
    let left = global(&room, &SimId::of(SimKind::Global, &key(LEFT)));
    let from = |side: u8, steps: i32| HexGrid::step(HEX, side, steps).unwrap();
    // Who shoots from where at whom, with what; how much later it is looked.
    let fire = |shooter: (i32, i32), target: i32, weapon: i32, later: i32| {
        let mut world = World::new(room.module.globals.len() + 8, 0);
        for g in room.module.globals_in_allocation_order() {
            world.globals[global(&room, &g.id)] = g.initial;
        }
        world.game_time = 1000;
        for (id, pid, (hex, elevation)) in [
            (DUDE, 1 << 24, shooter),
            (9, (1 << 24) + 7, (target, shooter.1)),
            (CLOUD, CLOUD_PID, (HEX, 0)),
            (50, weapon, (0, 0)),
        ] {
            let object = Obj {
                pid,
                hex,
                elevation,
                ..Obj::default()
            };
            world.objects.insert(id, object);
        }
        world.hands = [50, 0];
        world.hook_args = vec![1, DUDE as i32, 9, 8, 50];
        let run = |world: &mut World, plan: &ProgramPlan, event: &str| {
            let bytes = &room.out.lowered.files[&format!("scripts/{}.int", plan.stem)];
            world.locals = vec![0; plan.local_vars as usize];
            Instance::load(&plan.stem, bytes, world).call(world, event);
        };
        run(&mut world, shots, "shot");
        world.game_time += later;
        if world.map_update_requests > 0 {
            run(&mut world, around, "map_update_p_proc");
        }
        world.self_obj = CLOUD;
        for (object, _, param) in std::mem::take(&mut world.timers) {
            assert_eq!(object, CLOUD);
            world.fixed = param;
            run(&mut world, cloud, "timed_event_p_proc");
        }
        (world.globals[entered], world.globals[left])
    };
    let through = (from(4, 5), from(1, 5));
    assert_eq!(fire((through.0, 0), through.1, 130, 1), (1, 0));
    // From within it, and at somebody within it.
    assert_eq!(fire((HEX, 0), through.1, 130, 0), (1, 0));
    assert_eq!(fire((through.0, 0), HEX, 130, 0), (1, 0));
    // Askew: the line passes one hex from its middle, or three.
    let near = (from(3, 6), HexGrid::step(from(0, 7), 1, 1).unwrap());
    assert_eq!(fire((near.0, 0), near.1, 130, 1), (1, 0));
    let aside = |hex: i32| HexGrid::step(hex, 5, 3).unwrap();
    let past = (aside(through.0), aside(through.1));
    assert_eq!(fire((past.0, 0), past.1, 130, 1), (0, 0));
    // Not so: a pistol, away from it, another storey, an old shot.
    assert_eq!(fire((through.0, 0), through.1, 132, 1), (0, 0));
    assert_eq!(fire((from(1, 3), 0), from(1, 9), 130, 1), (0, 0));
    assert_eq!(fire((through.0, 1), through.1, 130, 1), (0, 0));
    assert_eq!(fire((through.0, 0), through.1, 130, 600), (0, 0));
}
