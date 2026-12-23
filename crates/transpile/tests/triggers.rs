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
    SimSource, SourceActor, SourceBase, SourceBody, SourceGlobal, SourceLogEntry, SourceName,
    SourceQuest, SourceRef, SourceScript, SourceStage,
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
                 elseif GetSelf == TrTwinBRef\n\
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
        let module =
            transpile::build_module(&source, &slice, &SimConfig::default()).expect("builds");
        let mut facts = LowerFacts::of_slice(&slice);
        // As the `sim` stage gives them: the volumes' scripts, and their
        // source's initially disabled flag.
        for object in &mut facts.placement.objects {
            if object.trigger.is_none() {
                continue;
            }
            let reference = object.reference.clone().expect("a reference");
            object.hidden = source.refs[&reference].initially_disabled;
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
    })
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
